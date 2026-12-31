//! What Autosave writes when the stored layout is no longer the one the tab last saved or opened:
//! another tab has it open too, or iCloud Sync changed it. The tab's own edits are put on the stored
//! layout, so nothing saved elsewhere is taken back. Where both changed the same thing the tab wins,
//! and what was edited on one side stays although the other removed it.
//!
//! The tab's edits are the differences between its layout now and `base`, the layout as the tab last
//! saved or opened it. Drawings are merged by the workspace, before.

use super::layout::{ChartConfig, ChartStudies, LayoutSnapshot};
use super::persisted::PersistedChart;
use super::saved_view::SavedView;
use crate::model::drawings::market::MarketDrawings;
use crate::model::overlay::{ChartOverlay, OverlayId, OverlayList, OverlayScale};
use crate::model::panel::slot::{Arrangement, Content, Slot};
use crate::model::pine::instance::PineInstance;
use local_charts_chart_core::grid;
use local_charts_market_core::InstrumentId;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// `local`, the tab's layout ready to be stored, with everything `stored` has that the tab did not
/// change. Compare the surviving side with the original chart and drawings
/// when one of the tabs removed it.
pub fn merged(
    base: &LayoutSnapshot,
    now: &LayoutSnapshot,
    mut local: SavedView,
    stored: &SavedView,
    drawings: &std::collections::HashMap<u64, MarketDrawings>,
) -> SavedView {
    let timeframe = take(&base.timeframe, &local.timeframe, &stored.timeframe);
    let same_length = timeframe == local.timeframe;
    let mut charts = merged_items(
        &keyed(&base.configs, |chart| chart.id),
        &keyed(&local.charts, |chart| chart.id),
        &keyed(&stored.charts, |chart| chart.id),
        |was, chart| {
            let unchanged = match now.configs.iter().find(|c| c.id == chart.id) {
                Some(here) => here == was,
                None => same_chart(was, chart),
            };
            unchanged
                && drawings.get(&chart.id).map_or_else(
                    || chart.drawings.count() == 0,
                    |saved| *saved == chart.drawings,
                )
        },
        // One added here and one added elsewhere are two charts, whatever they are numbered.
        |was, ours, theirs| was.map(|was| merged_chart(was, ours, theirs, same_length)),
    );
    let arranged = base.columns != now.columns || base.sizes != now.sizes;
    let mut columns = if arranged {
        local.columns.take()
    } else {
        stored.columns.clone()
    };
    // A slot stands in the grid for all its contents. Keep stored stacks unless
    // this tab changed them, including stacks of charts only the other tab has.
    let edited_slots = base.panels != now.panels;
    let reserved = local.panels.iter().flat_map(|slots| slots.ids()).collect();
    let mut panels = stored.panels.clone();
    let original: Vec<_> = charts.iter().map(|(_, chart)| chart.id).collect();
    renumber_around(&mut charts, |chart| &mut chart.id, reserved);
    for ((_, chart), old) in charts.iter().zip(original) {
        if old == chart.id {
            continue;
        }
        // Only the other tab's chart was renumbered. Its place follows it.
        if !arranged {
            for column in columns.iter_mut().flatten() {
                column.rename(old, chart.id);
            }
        }
        if let Some(slots) = &mut panels {
            for slot in &mut slots.slots {
                for content in &mut slot.tabs {
                    if *content == Content::Chart(old) {
                        *content = Content::Chart(chart.id);
                        if slot.active == old {
                            slot.active = chart.id;
                        }
                    }
                }
            }
        }
    }
    let charts: Vec<PersistedChart> = charts.into_iter().map(|(_, chart)| chart).collect();
    let ids: Vec<u64> = charts.iter().map(|chart| chart.id).collect();
    if edited_slots {
        panels = Some(merge_slots(
            base.panels.as_ref(),
            local.panels.take().unwrap_or_default(),
            panels.unwrap_or_default(),
            &ids,
        ));
    }
    let mut next_id = ids
        .iter()
        .copied()
        .chain(panels.iter().flat_map(|slots| slots.ids()))
        .max()
        .map_or(1, |id| id.saturating_add(1));
    let places = match &mut panels {
        Some(slots) => slots.repair(&ids),
        None => ids,
    };
    let mut columns = grid::resolved(columns.as_deref(), &places, &mut next_id);
    if let Some(slots) = &mut panels {
        slots.settle(&mut columns);
    }
    SavedView {
        timeframe,
        panels,
        columns: Some(columns),
        sync: patched(&base.sync, &local.sync, &stored.sync),
        charts,
        ..local
    }
}

/// Slots and the panels in them share a per-tab counter with charts. Two tabs
/// can allocate the same number after opening the same layout. Give independent
/// additions distinct ids before merging the edits within each shared stack.
fn merge_slots(
    base: Option<&Arrangement>,
    ours: Arrangement,
    mut theirs: Arrangement,
    charts: &[u64],
) -> Arrangement {
    let empty = Arrangement::default();
    let base = base.unwrap_or(&empty);
    let mut used: std::collections::HashSet<_> = ours.ids().chain(charts.iter().copied()).collect();
    let mut next = used.iter().copied().chain(theirs.ids()).max().unwrap_or(0);
    let mut distinct = |id: &mut u64| {
        if !used.insert(*id) {
            loop {
                next = next.wrapping_add(1);
                if next != 0 && used.insert(next) {
                    *id = next;
                    break;
                }
            }
        }
    };
    for slot in &mut theirs.slots {
        if base.slot(slot.id).is_none() {
            distinct(&mut slot.id);
        }
        for tab in &mut slot.tabs {
            if let Content::Panel(panel) = tab
                && base.slot_of(panel.id).is_none()
            {
                let old = panel.id;
                distinct(&mut panel.id);
                if slot.active == old {
                    slot.active = panel.id;
                }
            }
        }
    }
    let mut slots: Vec<_> = merged_items(
        &keyed(&base.slots, |s| s.id),
        &keyed(&ours.slots, |s| s.id),
        &keyed(&theirs.slots, |s| s.id),
        |before, slot| {
            before.tabs == slot.tabs
                && before.link == slot.link
                && before.span == slot.span
                && before.rest == slot.rest
        },
        |before, a, b| {
            let before = before?;
            let tabs = merged_items(
                &keyed(&before.tabs, Content::id),
                &keyed(&a.tabs, Content::id),
                &keyed(&b.tabs, Content::id),
                |was, now| was == now,
                |was, ours, theirs| {
                    Some(was.map_or_else(|| ours.clone(), |was| patched(was, ours, theirs)))
                },
            );
            Some(Slot {
                id: a.id,
                tabs: tabs.into_iter().map(|(_, item)| item).collect(),
                active: a.active,
                link: take(&before.link, &a.link, &b.link),
                span: take(&before.span, &a.span, &b.span),
                rest: patched(&before.rest, &a.rest, &b.rest),
            })
        },
    )
    .into_iter()
    .map(|(_, slot)| slot)
    .collect();
    // Concurrent moves can put a single content in two different stacks.
    // Keep its local destination when both moved it.
    for slot in &mut slots {
        slot.tabs.retain(|tab| {
            let old = base.slot_of(tab.id()).map(|s| s.id);
            let local = ours.slot_of(tab.id()).map(|s| s.id);
            local == old || local == Some(slot.id) || old.is_none()
        });
    }
    Arrangement {
        slots,
        groups: patched(&base.groups, &ours.groups, &theirs.groups),
        rest: patched(&base.rest, &ours.rest, &theirs.rest),
    }
}

/// A locally closed chart has no live fingerprint to compare. Use the same
/// fields it had when opened, excluding view-only changes such as zoom.
fn same_chart(was: &ChartConfig, chart: &PersistedChart) -> bool {
    was.symbol == chart.symbol
        && was.source == chart.source
        && was.card == chart.card
        && was.timeframe == chart.timeframe
        && was.scale_mode == chart.price_scale_mode()
        && was.scale_inverted == chart.scale_inverted
        && was.price_bar_ratio == chart.viewport.price_bar_ratio
        && was.session == chart.session
        && was.dividend_adjusted == chart.dividend_adjusted
        && was.extended_days == chart.extended_days
        && was.continuous_adjustment == chart.continuous_adjustment
        && was.close_basis == chart.close_basis
        && was.appearance == chart.appearance
        && was.overlays == chart.overlays
        && was.studies.as_ref().is_none_or(|old| {
            let (indicators, scripts) = chart.opened_studies();
            *old == ChartStudies::new(indicators, &scripts)
        })
}

/// `theirs` with what changed from `was` to `ours`. How the tab looks at the chart (zoom, scrolling,
/// pane heights) is no edit and stays the tab's, unless the market or the timeframe is another now.
fn merged_chart(
    was: &ChartConfig,
    ours: &PersistedChart,
    theirs: &PersistedChart,
    same_length: bool,
) -> PersistedChart {
    let moved = (&was.symbol, was.source, was.card) != (&ours.symbol, ours.source, ours.card);
    let same_market =
        (&ours.symbol, ours.source, ours.card) == (&theirs.symbol, theirs.source, theirs.card);
    let market = if moved || same_market { ours } else { theirs };
    let timeframe = take(&was.timeframe, &ours.timeframe, &theirs.timeframe);
    let seen_as_here = (moved || same_market)
        && timeframe == ours.timeframe
        && (same_length || timeframe.is_some());
    let view = if seen_as_here { ours } else { theirs };
    let scale_mode = take(
        &was.scale_mode,
        &ours.price_scale_mode(),
        &theirs.price_scale_mode(),
    );
    let mut viewport = view.viewport;
    viewport.price_bar_ratio = take(
        &was.price_bar_ratio,
        &ours.viewport.price_bar_ratio,
        &theirs.viewport.price_bar_ratio,
    );
    let (their_indicators, their_scripts) = theirs.opened_studies();
    let (indicators, pine_instances) = match &was.studies {
        Some(was) => (
            patched(&was.indicators, &ours.indicators, &their_indicators),
            merged_scripts(&was.scripts, &ours.pine_instances, &their_scripts),
        ),
        None => (ours.indicators.clone(), ours.pine_instances.clone()),
    };
    PersistedChart {
        id: ours.id,
        symbol: market.symbol.clone(),
        source: market.source,
        card: market.card,
        title: market.title.clone(),
        pm_series: market.pm_series.clone(),
        image_url: market.image_url.clone(),
        timeframe,
        log_scale: scale_mode.is_logarithmic(),
        scale_mode: Some(scale_mode),
        scale_inverted: take(
            &was.scale_inverted,
            &ours.scale_inverted,
            &theirs.scale_inverted,
        ),
        session: take(&was.session, &ours.session, &theirs.session),
        dividend_adjusted: take(
            &was.dividend_adjusted,
            &ours.dividend_adjusted,
            &theirs.dividend_adjusted,
        ),
        extended_days: take(
            &was.extended_days,
            &ours.extended_days,
            &theirs.extended_days,
        ),
        continuous_adjustment: take(
            &was.continuous_adjustment,
            &ours.continuous_adjustment,
            &theirs.continuous_adjustment,
        ),
        close_basis: take(&was.close_basis, &ours.close_basis, &theirs.close_basis),
        appearance: patched(&was.appearance, &ours.appearance, &theirs.appearance),
        overlays: merged_overlays(&was.overlays, &ours.overlays, &theirs.overlays),
        indicators,
        pine_instances,
        y_zoom: view.y_zoom,
        candle_count: view.candle_count,
        viewport,
        legend_collapsed: ours.legend_collapsed,
        drawings: ours.drawings.clone(),
    }
}

/// `was` has no pane layouts, which are the tab's own.
fn merged_scripts(
    was: &[PineInstance],
    ours: &[PineInstance],
    theirs: &[PineInstance],
) -> Vec<PineInstance> {
    // Two tabs that each add a script give it the same number.
    let key = |script: &PineInstance| {
        let name = script.script_id.is_none().then(|| script.name.clone());
        (script.id, script.script_id.clone(), name)
    };
    // A saved script's text and name are the library's, and no edit of the layout.
    let edits = |script: &PineInstance, like: &PineInstance| {
        let mut script = script.without_pane_layout();
        if script.saved_script_id().is_some() {
            script.source = like.source.clone();
            script.name.clone_from(&like.name);
        }
        script
    };
    let mut scripts = merged_items(
        &keyed(was, key),
        &keyed(ours, key),
        &keyed(theirs, key),
        |was, script| *was == edits(script, was),
        |was, ours, theirs| {
            // A common library ID or name does not make two independently
            // added instances one. Only an instance in the base can be edited.
            let was = was?;
            let mut script = patched(was, &edits(ours, was), &edits(theirs, was));
            script.source = ours.source.clone();
            script.name.clone_from(&ours.name);
            script.pane = ours.pane;
            Some(script)
        },
    );
    renumber(&mut scripts, |script| &mut script.id);
    scripts.into_iter().map(|(_, script)| script).collect()
}

fn merged_overlays(was: &OverlayList, ours: &OverlayList, theirs: &OverlayList) -> OverlayList {
    let key = |overlay: &ChartOverlay| -> (OverlayId, InstrumentId) {
        (overlay.id, overlay.instrument.clone())
    };
    let mut overlays = merged_items(
        &keyed(was.as_slice(), key),
        &keyed(ours.as_slice(), key),
        &keyed(theirs.as_slice(), key),
        |was, overlay| was == overlay,
        |was, ours, theirs| {
            Some(was.map_or_else(|| ours.clone(), |was| patched(was, ours, theirs)))
        },
    );
    // A market is compared once: added here and elsewhere, the tab's own stays.
    let own: Vec<InstrumentId> = ours.iter().map(|o| o.instrument.clone()).collect();
    overlays.retain(|(elsewhere, overlay)| !elsewhere || !own.contains(&overlay.instrument));
    let before: Vec<OverlayId> = overlays.iter().map(|(_, overlay)| overlay.id).collect();
    renumber(&mut overlays, |overlay| &mut overlay.id.0);
    for ((_, overlay), before) in overlays.iter_mut().zip(before) {
        if overlay.id != before && overlay.scale == OverlayScale::Own(before) {
            overlay.scale = OverlayScale::Own(overlay.id);
        }
    }
    overlays.into_iter().map(|(_, overlay)| overlay).collect()
}

fn keyed<T, K>(items: &[T], key: impl Fn(&T) -> K) -> Vec<(K, &T)> {
    items.iter().map(|item| (key(item), item)).collect()
}

/// The items of a list both sides may have changed, each with whether it comes from `theirs` alone.
/// `unchanged` says whether one is still what it was; `join` makes one of the two sides' versions,
/// or says that they are two different things. The order is the one the tab changed, else theirs.
fn merged_items<K: PartialEq, B, T: Clone>(
    was: &[(K, &B)],
    ours: &[(K, &T)],
    theirs: &[(K, &T)],
    unchanged: impl Fn(&B, &T) -> bool,
    join: impl Fn(Option<&B>, &T, &T) -> Option<T>,
) -> Vec<(bool, T)> {
    fn find<'a, K: PartialEq, T>(list: &[(K, &'a T)], key: &K) -> Option<&'a T> {
        list.iter()
            .find(|(other, _)| other == key)
            .map(|(_, item)| *item)
    }
    let joined = |key: &K, ours: &T, theirs: &T| join(find(was, key), ours, theirs);
    let of_theirs = |out: &mut Vec<(bool, T)>, with_joined: bool| {
        for (key, theirs) in theirs {
            match find(ours, key) {
                Some(ours) => match joined(key, ours, theirs) {
                    Some(item) if with_joined => out.push((false, item)),
                    Some(_) => {}
                    None => out.push((true, (*theirs).clone())),
                },
                // Removed here: gone, unless it was edited there since.
                None if find(was, key).is_some_and(|was| unchanged(was, theirs)) => {}
                None => out.push((true, (*theirs).clone())),
            }
        }
    };
    let of_ours = |out: &mut Vec<(bool, T)>, with_joined: bool| {
        for (key, ours) in ours {
            let item = match find(theirs, key).map(|theirs| joined(key, ours, theirs)) {
                Some(Some(item)) => with_joined.then_some(item),
                Some(None) => Some((*ours).clone()),
                // Removed there: gone, unless it was edited here since.
                None if find(was, key).is_some_and(|was| unchanged(was, ours)) => None,
                None => Some((*ours).clone()),
            };
            out.extend(item.map(|item| (false, item)));
        }
    };
    let kept_order = {
        let in_both = |list: &[&K], other: &[&K]| -> Vec<usize> {
            list.iter()
                .filter_map(|key| other.iter().position(|other| other == key))
                .collect()
        };
        let was: Vec<&K> = was.iter().map(|(key, _)| key).collect();
        let ours: Vec<&K> = ours.iter().map(|(key, _)| key).collect();
        in_both(&ours, &was).is_sorted()
    };
    let mut out = Vec::new();
    if kept_order {
        of_theirs(&mut out, true);
        of_ours(&mut out, false);
    } else {
        of_ours(&mut out, true);
        of_theirs(&mut out, false);
    }
    out
}

/// Gives those from elsewhere another number where the tab's own have it: what refers to a number
/// in the tab goes on meaning the same.
fn renumber<T>(items: &mut [(bool, T)], id: impl Fn(&mut T) -> &mut u64) {
    renumber_around(items, id, Vec::new());
}

fn renumber_around<T>(
    items: &mut [(bool, T)],
    id: impl Fn(&mut T) -> &mut u64,
    reserved: Vec<u64>,
) {
    let mut next = 1 + items
        .iter_mut()
        .map(|(_, item)| *id(item))
        .chain(reserved.iter().copied())
        .max()
        .unwrap_or(0);
    let mut taken: Vec<u64> = items
        .iter_mut()
        .filter(|(elsewhere, _)| !elsewhere)
        .map(|(_, item)| *id(item))
        .chain(reserved)
        .collect();
    for (_, item) in items.iter_mut().filter(|(elsewhere, _)| *elsewhere) {
        let id = id(item);
        if taken.contains(id) {
            *id = next;
            next += 1;
        }
        taken.push(*id);
    }
}

fn take<T: Clone + PartialEq>(was: &T, ours: &T, theirs: &T) -> T {
    if ours == was { theirs } else { ours }.clone()
}

/// [`take`] for each setting in a group of them, by the names they are stored under.
fn patched<T>(was: &T, ours: &T, theirs: &T) -> T
where
    T: Clone + PartialEq + Serialize + DeserializeOwned,
{
    if ours == was || theirs == ours {
        return theirs.clone();
    }
    if theirs == was {
        return ours.clone();
    }
    let value = |settings: &T| serde_json::to_value(settings).ok();
    patched_value(value(was), value(ours), value(theirs))
        .and_then(|value| serde_json::from_value(value).ok())
        // The two choices do not go together.
        .unwrap_or_else(|| ours.clone())
}

fn patched_field(
    name: &str,
    was: Option<Value>,
    ours: Option<Value>,
    theirs: Option<Value>,
) -> Option<Value> {
    // Native study rules are keyed by indicator and omitted when empty. A first
    // filter (or removal of a last one) edits a key, not the whole collection.
    // Keep future non-map representations opaque, just like other settings.
    if name == "study_rules"
        && [&was, &ours, &theirs]
            .into_iter()
            .all(|value| value.as_ref().is_none_or(Value::is_object))
    {
        let map =
            |value: Option<Value>| Some(value.unwrap_or_else(|| Value::Object(Default::default())));
        return patched_value(map(was), map(ours), map(theirs))
            .filter(|value| value.as_object().is_some_and(|map| !map.is_empty()));
    }
    patched_value(was, ours, theirs)
}

fn patched_value(was: Option<Value>, ours: Option<Value>, theirs: Option<Value>) -> Option<Value> {
    if ours == was {
        return theirs;
    }
    match (was, ours, theirs) {
        (
            Some(Value::Object(mut was)),
            Some(Value::Object(mut ours)),
            Some(Value::Object(theirs)),
        ) => {
            let mut result = serde_json::Map::new();
            for (name, theirs) in theirs {
                let value =
                    patched_field(&name, was.remove(&name), ours.remove(&name), Some(theirs));
                result.extend(value.map(|value| (name, value)));
            }
            for (name, ours) in ours {
                let value = patched_field(&name, was.remove(&name), Some(ours), None);
                result.extend(value.map(|value| (name, value)));
            }
            Some(Value::Object(result))
        }
        (_, ours, _) => ours,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::ChartAppearance;
    use crate::model::overlay::AddOutcome;
    use local_charts_market_core::DataSource;

    fn script(id: u64, name: &str) -> PineInstance {
        PineInstance::new(id, None, name, "plot(close)")
    }

    fn names(scripts: &[PineInstance]) -> Vec<(u64, &str)> {
        scripts.iter().map(|s| (s.id, s.name.as_str())).collect()
    }

    #[test]
    fn independent_first_indicator_filters_both_survive_autosave() {
        use crate::model::indicators::intervals::{Intervals, Rule};
        use crate::model::{BuiltIn, IndicatorConfig};
        use local_charts_market_core::Timeframe;

        let was = IndicatorConfig::default();
        let enable = |kind: BuiltIn, timeframe| {
            let mut config = was.clone();
            kind.set_applied(&mut config, true);
            kind.set_rule(
                &mut config,
                Rule {
                    intervals: Intervals::Only([timeframe].into()),
                    link: None,
                },
            );
            config
        };
        let ema = enable(BuiltIn::Ema, Timeframe::MINUTE_15);
        let bands = enable(BuiltIn::Bollinger, Timeframe::DAY_1);
        for (ours, theirs) in [(&ema, &bands), (&bands, &ema)] {
            let result = patched(&was, ours, theirs);
            assert!(result.show_ema && result.show_bollinger);
            assert_eq!(BuiltIn::Ema.rule(&result), BuiltIn::Ema.rule(&ema));
            assert_eq!(
                BuiltIn::Bollinger.rule(&result),
                BuiltIn::Bollinger.rule(&bands)
            );
        }

        // One tab removes the last rule while the other adds a different one.
        let both = patched(&was, &ema, &bands);
        assert_eq!(patched(&ema, &was, &both), bands);
        assert_eq!(patched(&ema, &both, &was), bands);
    }

    #[test]
    fn each_side_keeps_the_settings_it_changed_in_one_group() {
        let was = ChartAppearance::default();
        let (mut ours, mut theirs) = (was, was);
        ours.bullish = Some([1, 2, 3]);
        ours.axis_decimals = Some(2);
        theirs.bearish = Some([4, 5, 6]);
        theirs.axis_decimals = Some(4);
        let merged = patched(&was, &ours, &theirs);
        assert_eq!(merged.bullish, Some([1, 2, 3]));
        assert_eq!(merged.bearish, Some([4, 5, 6]));
        assert_eq!(merged.axis_decimals, Some(2), "the tab's own wins");
        // Taken back here, kept there.
        assert_eq!(patched(&ours, &was, &merged), theirs_only(&merged));
    }

    fn theirs_only(merged: &ChartAppearance) -> ChartAppearance {
        ChartAppearance {
            bullish: None,
            axis_decimals: None,
            ..*merged
        }
    }

    #[test]
    fn scripts_added_removed_and_changed_on_both_sides_are_told_apart() {
        let was = [script(1, "A"), script(2, "B"), script(3, "C")];
        // Here: A hidden, B removed, D added, and C's pane folded.
        let mut ours = vec![was[0].clone(), was[2].clone(), script(4, "D")];
        ours[0].visible = false;
        ours[1].pane.collapsed = true;
        // There: A's tables moved, C removed, E added under D's number.
        let mut theirs = vec![was[0].clone(), was[1].clone(), script(4, "E")];
        theirs[0].tables_below = true;
        let merged = merged_scripts(&was, &ours, &theirs);
        assert_eq!(names(&merged), [(1, "A"), (5, "E"), (4, "D")]);
        assert!(!merged[0].visible && merged[0].tables_below);
        // Nothing done elsewhere: exactly what the tab has, in its order.
        ours.reverse();
        assert_eq!(merged_scripts(&was, &ours, &was), ours);
        assert_eq!(merged_scripts(&was, &was, &theirs), theirs);
    }

    #[test]
    fn same_script_added_with_distinct_filters_keeps_both_instances() {
        use crate::model::indicators::intervals::{Intervals, Rule};
        use local_charts_market_core::Timeframe;

        for library in [None, Some("same".to_owned())] {
            let copies = [Timeframe::MINUTE_15, Timeframe::DAY_1].map(|timeframe| {
                let mut copy = PineInstance::new(1, library.clone(), "Same", "plot(close)");
                copy.set_rule(Rule {
                    intervals: Intervals::Only([timeframe].into()),
                    link: None,
                });
                copy
            });
            let merged = merged_scripts(&[], &copies[..1], &copies[1..]);
            assert_eq!(merged.len(), 2, "library id {library:?}");
            assert_ne!(merged[0].id, merged[1].id);
            for original in &copies {
                assert!(merged.iter().any(|copy| copy.rule() == original.rule()));
            }
        }
    }

    #[test]
    fn compared_markets_of_both_sides_are_kept_once() {
        let add = |list: &mut OverlayList, symbol: &str| {
            let market = InstrumentId::new(DataSource::Binance, symbol);
            let own = InstrumentId::new(DataSource::Binance, "BTCUSDT");
            let added = list.add(&own, market, None);
            assert!(matches!(added, AddOutcome::Added(_)));
        };
        let was = OverlayList::new();
        let (mut ours, mut theirs) = (was.clone(), was.clone());
        add(&mut ours, "ETHUSDT");
        add(&mut theirs, "SOLUSDT");
        add(&mut theirs, "ETHUSDT");
        let merged = merged_overlays(&was, &ours, &theirs);
        let mut symbols: Vec<&str> = merged.iter().map(|o| &*o.instrument.symbol).collect();
        symbols.sort_unstable();
        assert_eq!(symbols, ["ETHUSDT", "SOLUSDT"]);
        let ids: Vec<OverlayId> = merged.iter().map(|overlay| overlay.id).collect();
        assert_ne!(ids[0], ids[1]);
        assert!(
            ids.contains(&ours.as_slice()[0].id),
            "the tab's own keeps its number"
        );
    }
}
