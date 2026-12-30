//! Extra checks stay with the saved definition. In particular the price
//! and volume checks below all apply to the same observation.
use super::{Direction, Measure, PriceAlertDraft, PriceUnit, SharedStore, hint, kit, theme, tr};
use crate::model::alert::{
    AlertFrequency,
    watch::{Cadence, Filter},
};
use crate::model::watchlist::Watchlist;
use crate::ui::alert::pine_editor::{choice, expiry_choice};
use eframe::egui::{self, Ui};
use local_charts_market_core::Timeframe;

#[derive(Clone, Debug, Default)]
pub(super) struct Options {
    lists: Option<Vec<(u64, String)>>,
    levels: Vec<crate::ui::alert::drawing::Level>,
    selected: usize,
    open: Option<bool>,
}

impl Options {
    pub(super) fn set_levels(
        &mut self,
        levels: Vec<crate::ui::alert::drawing::Level>,
        draft: &mut PriceAlertDraft,
    ) {
        self.levels = levels;
        draft.direction = Direction::Crossing;
        self.select(0, draft);
    }

    fn select(&mut self, index: usize, draft: &mut PriceAlertDraft) {
        let Some(row) = self.levels.get(index) else {
            return;
        };
        draft.watch.axis = row.axis;
        draft.watch.measure = row.measure;
        draft.target = row.reference.to_string();
        self.selected = index;
    }

    pub(super) fn subject(
        &mut self,
        ui: &mut Ui,
        store: &SharedStore,
        draft: &mut PriceAlertDraft,
        now_ms: i64,
    ) {
        let drawing = match draft.watch.measure {
            Measure::Trend(_) => Some(tr!("Trend line")),
            Measure::Channel(_) => Some(tr!("Channel")),
            Measure::Fibonacci { .. } => Some(tr!("Fibonacci level")),
            Measure::Price | Measure::Volume => None,
        };
        if let Some(label) = drawing {
            if self.levels.len() > 1 {
                let labels: Vec<_> = self
                    .levels
                    .iter()
                    .map(|row| {
                        let mut watch = draft.watch.clone();
                        watch.measure = row.measure;
                        watch.axis = row.axis;
                        let price = watch
                            .drawing_level(draft.asset(), now_ms)
                            .map_or_else(|| "—".to_owned(), |value| draft.format_price(value));
                        let ratio =
                            crate::model::fib::level_label(row.ratio.unwrap_or_default(), true);
                        format!("{ratio} · {price}")
                    })
                    .collect();
                if let Some(index) = choice(ui, label, &labels, self.selected) {
                    self.select(index, draft);
                }
            } else {
                let price = draft
                    .watch
                    .drawing_level(draft.asset(), now_ms)
                    .map_or_else(|| "—".to_owned(), |v| draft.format_price(v));
                super::section_title(ui, &format!("{label} · {price}"));
            }
            hint(
                ui,
                tr!("Uses the drawing as it was when you created the alert."),
                theme::text_secondary(),
            );
            return;
        }
        if self.lists.is_none()
            && let Ok(db) = store.try_lock()
            && let Ok(lists) = db.documents_strict::<Watchlist>("watchlist")
        {
            self.lists = Some(lists.into_iter().map(|list| (list.id, list.name)).collect());
        }
        let lists = self.lists.as_deref().unwrap_or_default();
        if !lists.is_empty() || draft.watch.list.is_some() {
            let mut labels = vec![draft.asset().symbol.clone()];
            labels.extend(
                lists
                    .iter()
                    .map(|(_, name)| tr!("Watchlist · {name}", name = name)),
            );
            let selected = draft.watch.list.map_or(0, |id| {
                lists.iter().position(|row| row.0 == id).map_or_else(
                    || {
                        labels.push(tr!("Watchlist unavailable").to_owned());
                        labels.len() - 1
                    },
                    |i| i + 1,
                )
            });
            if let Some(index) = choice(ui, tr!("Watch"), &labels, selected)
                && index != selected
            {
                draft.set_group(
                    index
                        .checked_sub(1)
                        .and_then(|i| lists.get(i))
                        .map(|row| row.0),
                );
            }
            ui.add_space(10.);
        }
        let mut volume = draft.watch.measure == Measure::Volume;
        kit::segmented(
            ui,
            ui.scope_id().with("measure"),
            &[(false, tr!("Price")), (true, tr!("Volume"))],
            &mut volume,
        );
        if volume != (draft.watch.measure == Measure::Volume) {
            draft.set_unit(PriceUnit::Quote);
            draft.target.clear();
            draft.direction = Direction::Above;
            draft.watch.measure = if volume {
                Measure::Volume
            } else {
                Measure::Price
            };
            self.open = Some(true);
        }
    }

    pub(super) fn rules(&mut self, ui: &mut Ui, draft: &mut PriceAlertDraft) {
        let open = self.open.get_or_insert_with(|| !draft.watch.is_default());
        let id = ui.scope_id().with("watch-settings");
        kit::card_frame(false).inner_margin(0).show(ui, |ui| {
            ui.set_width(ui.available_width());
            if kit::disclosure::row(ui, id, *open, tr!("Conditions and timing"), "", &[], false)
                .clicked()
            {
                *open = !*open;
            }
            if *open {
                egui::Frame::new().inner_margin(12).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.spacing_mut().item_spacing = egui::vec2(8., 6.);
                    rules(ui, draft);
                });
            }
        });
    }
}

fn rules(ui: &mut Ui, draft: &mut PriceAlertDraft) {
    let source = draft.asset().source();
    let sessions = source.sessions(&draft.asset().instrument.symbol);
    let watch = &mut draft.watch;
    let needs_volume = watch.measure == Measure::Volume
        || watch
            .filters
            .iter()
            .any(|f| matches!(f, Filter::VolumeAtLeast(_)));
    if needs_volume {
        hint(
            ui,
            tr!("Volume is checked at bar close."),
            theme::text_secondary(),
        );
    } else {
        let mut cadences = vec![(Cadence::Trade, tr!("Every update"))];
        if draft.frequency == AlertFrequency::EveryTime || watch.cadence == Cadence::PerBar {
            cadences.push((Cadence::PerBar, tr!("Once per bar")));
        }
        cadences.push((Cadence::Close, tr!("Once per bar close")));
        let selected = cadences
            .iter()
            .position(|(value, _)| *value == watch.cadence)
            .unwrap_or(0);
        let labels = cadences
            .iter()
            .map(|(_, text)| text.to_string())
            .collect::<Vec<_>>();
        if let Some(i) = choice(ui, tr!("Check"), &labels, selected) {
            watch.cadence = cadences[i].0;
        }
    }
    let mut frames = vec![
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_5,
        Timeframe::MINUTE_15,
        Timeframe::MINUTE_30,
        Timeframe::HOUR_1,
        Timeframe::HOUR_4,
        Timeframe::DAY_1,
    ];
    if !frames.contains(&watch.timeframe) {
        frames.push(watch.timeframe);
    }
    let selected = frames
        .iter()
        .position(|f| *f == watch.timeframe)
        .unwrap_or(0);
    let labels = frames.iter().map(|tf| tf.label()).collect::<Vec<_>>();
    if let Some(i) = choice(ui, tr!("Interval"), &labels, selected) {
        watch.timeframe = frames[i];
    }
    if !sessions.is_empty() || watch.session.is_some() || watch.list.is_some() {
        let mut values = vec![None];
        values.extend(sessions.iter().copied().map(Some));
        if sessions.is_empty() {
            values.push(Some(
                local_charts_market_core::market::session::SessionMode::Regular,
            ));
        }
        if !values.contains(&watch.session) {
            values.push(watch.session);
        }
        let selected = values.iter().position(|v| *v == watch.session).unwrap_or(0);
        let labels = values
            .iter()
            .map(|v| {
                v.map_or(tr!("Any time"), crate::model::labels::session_name)
                    .to_owned()
            })
            .collect::<Vec<_>>();
        if let Some(i) = choice(ui, tr!("Session"), &labels, selected) {
            watch.session = values[i];
        }
    }
    if draft.frequency == AlertFrequency::EveryTime {
        ui.horizontal_wrapped(|ui| {
            hint(
                ui,
                tr!("Pause after a match (seconds)"),
                theme::text_secondary(),
            );
            ui.add(egui::DragValue::new(&mut watch.pause_seconds).range(0..=u32::MAX));
        });
    }
    expiry_choice(ui, &mut watch.expires_at_ms, &mut draft.expires_in_days);
    ui.add_space(6.);
    let mut remove = None;
    for (i, filter) in watch.filters.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            ui.horizontal_wrapped(|ui| {
                let labels = [
                    tr!("Price above"),
                    tr!("Price below"),
                    tr!("Minimum volume"),
                ]
                .map(str::to_owned);
                let (kind, mut level) = match *filter {
                    Filter::Above(x) => (0, x),
                    Filter::Below(x) => (1, x),
                    Filter::VolumeAtLeast(x) => (2, x),
                };
                let width = kit::fitted_picker_width(ui, 0., &labels).min(ui.available_width());
                let next = kit::menu_picker_field(ui, width, &labels, kind, true).unwrap_or(kind);
                ui.add(
                    egui::DragValue::new(&mut level)
                        .speed(0.01)
                        .max_decimals(12),
                );
                *filter = match next {
                    0 => Filter::Above(level),
                    1 => Filter::Below(level),
                    _ => Filter::VolumeAtLeast(level),
                };
                if kit::push_button(ui, None, tr!("Remove"), true).clicked() {
                    remove = Some(i);
                }
            });
        });
    }
    if let Some(i) = remove {
        watch.filters.remove(i);
    }
    if kit::push_button(ui, None, tr!("Add condition"), true).clicked() {
        let price = draft.current_price().unwrap_or_default();
        draft.watch.filters.push(Filter::Above(price));
    }
    if !draft.watch.filters.is_empty() {
        hint(
            ui,
            tr!("All conditions must match at the same time."),
            theme::text_secondary(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertAsset, watch::Cadence};
    use crate::ui::render_tests::Clicker;
    use local_charts_market_core::{DataSource, InstrumentId};
    #[test]
    fn choosing_bar_close_and_an_extra_condition_reaches_the_saved_definition() {
        let asset = AlertAsset::new(
            InstrumentId::new(DataSource::Binance, "BTCUSDT"),
            "BTC",
            "Bitcoin",
        );
        let mut draft = PriceAlertDraft::new(asset, None);
        draft.frequency = AlertFrequency::EveryTime;
        draft.target = "100".into();
        draft.set_current_price(Some(90.));
        let mut screen = Clicker::new(egui::vec2(480., 540.));
        let mut body = |ui: &mut Ui| {
            egui::CentralPanel::default().show(ui, |ui| rules(ui, &mut draft));
        };
        screen.frame(vec![], &mut body);
        screen.frame(vec![], &mut body);
        screen.click_text("Every update", &mut body);
        screen.save("alerts-frequency", &mut body);
        screen.click_top_text("Once per bar close", &mut body);
        screen.click_text("Add condition", &mut body);
        screen.click_text("Price above", &mut body);
        screen.save("alerts-filters", &mut body);
        screen.click_top_text("Price below", &mut body);
        screen.save("alerts-timing", &mut body);
        let saved = draft.result(10).unwrap();
        assert_eq!(saved.watch.cadence, Cadence::Close);
        assert_eq!(saved.watch.filters, [Filter::Below(90.)]);
    }
}
