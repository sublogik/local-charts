//! What Autosave writes when the stored layout is no longer the one the tab last saved or opened:
//! another tab has it open too, or iCloud Sync changed it. The tab's own edits are put on the stored
//! layout, so nothing saved elsewhere is taken back. Where both changed the same thing the tab wins,
//! and what was edited on one side stays although the other removed it.
//!
//! The tab's edits are the differences between its layout now and `base`, the layout as the tab last
//! saved or opened it. Drawings are merged by the workspace, before.

use super::layout::{ChartConfig, LayoutSnapshot};
use super::persisted::PersistedChart;
use super::saved_view::SavedView;
use crate::model::overlay::{ChartOverlay, OverlayId, OverlayList, OverlayScale};
use crate::model::pine::instance::PineInstance;
use local_charts_chart_core::grid;
use local_charts_market_core::InstrumentId;
use serde::Serialize;
use serde::de::DeserializeOwned;
use serde_json::Value;

/// `local`, the tab's layout ready to be stored, with everything `stored` has that the tab did not
/// change. `now` is `local` as a fingerprint; `redrawn` says whether a chart has unsaved drawings.
pub fn merged(
    base: &LayoutSnapshot,
    now: &LayoutSnapshot,
    local: SavedView,
    stored: &SavedView,
    redrawn: impl Fn(u64) -> bool,
) -> SavedView {
    let timeframe = take(&base.timeframe, &local.timeframe, &stored.timeframe);
    let same_length = timeframe == local.timeframe;
    let mut charts = merged_items(
        &keyed(&base.configs, |chart| chart.id),
        &keyed(&local.charts, |chart| chart.id),
        &keyed(&stored.charts, |chart| chart.id),
        |was, chart| now.configs.contains(was) && !redrawn(chart.id),
        // One added here and one added elsewhere are two charts, whatever they are numbered.
        |was, ours, theirs| was.map(|was| merged_chart(was, ours, theirs, same_length)),
    );
    renumber(&mut charts, |chart| &mut chart.id);
    let charts: Vec<PersistedChart> = charts.into_iter().map(|(_, chart)| chart).collect();
    let arranged = base.columns != now.columns || base.sizes != now.sizes;
    let columns = if arranged {
        &local.columns
    } else {
        &stored.columns
    };
    let ids: Vec<u64> = charts.iter().map(|chart| chart.id).collect();
    let mut next_id = ids.iter().max().map_or(1, |id| id.saturating_add(1));
    SavedView {
        timeframe,
        columns: Some(grid::resolved(columns.as_deref(), &ids, &mut next_id)),
        sync: patched(&base.sync, &local.sync, &stored.sync),
        charts,
        ..local
    }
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
        None => (ours.indicators, ours.pine_instances.clone()),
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
            let Some(was) = was else {
                return Some(ours.clone());
            };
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
                // Removed here, or added there.
                None if find(was, key).is_some() => {}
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
    let mut next = 1 + items
        .iter_mut()
        .map(|(_, item)| *id(item))
        .max()
        .unwrap_or(0);
    let mut taken: Vec<u64> = items
        .iter_mut()
        .filter(|(elsewhere, _)| !elsewhere)
        .map(|(_, item)| *id(item))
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
                let value = patched_value(was.remove(&name), ours.remove(&name), Some(theirs));
                result.extend(value.map(|value| (name, value)));
            }
            for (name, ours) in ours {
                let value = patched_value(was.remove(&name), Some(ours), None);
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
