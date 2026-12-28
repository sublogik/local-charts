//! A watchlist and its stock details can be folded independently. Opening
//! the details follows the current chart even if the list has no such row.
use super::*;
use crate::service::ma_alerts::{Edit, Thresholds};
use crate::service::screener::levels::Snapshot;
use crate::ui::{kit, workspace::screener::ma};
use egui::{Color32, Ui, pos2, vec2};
use local_charts_market_core::market::session;
use local_charts_market_core::screener::ALL_MAS;

pub(super) fn supported(id: &InstrumentId) -> bool {
    crate::model::screener::SOURCES.contains(&id.source) && id.source.is_us_stock(&id.symbol)
}

#[derive(Default)]
pub(crate) struct Detail {
    pub list_folded: bool,
    market: Option<InstrumentId>,
    folded: bool,
    pub request: Option<InstrumentId>,
    pub data: Option<Result<Snapshot, String>>,
    pub selected: Option<u16>,
    pub dollars: bool,
    pub retry: bool,
    pub alerts: Alerts,
}

#[derive(Default)]
pub(crate) struct Alerts {
    pub active: Thresholds,
    pub edit: Option<Edit>,
    pub has_regular_trade: bool,
}

fn fold(ui: &Ui, r: Rect, key: &str, name: &str, open: bool) -> bool {
    let response = ui
        .interact(r, ui.scope_id().with(key), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let response = crate::ui::accessibility::label(response, name);
    let fg = if open || response.hovered() {
        theme::text_primary()
    } else {
        theme::text_secondary()
    };
    if response.hovered() || response.has_focus() {
        ui.painter().rect_filled(r, 3.0, theme::ink(13));
    }
    let icon = if open {
        Icon::ChevronDown
    } else {
        Icon::ChevronRight
    };
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(r.left() + 12.0, r.center().y), Vec2::splat(12.0)),
        icon,
        fg,
    );
    let text = kit::galley(
        ui,
        name,
        12.5,
        kit::SEMIBOLD,
        fg,
        (r.width() - 27.0).max(4.0),
    );
    ui.painter().galley(
        pos2(r.left() + 23.0, r.center().y - text.size().y / 2.0),
        text,
        fg,
    );
    response.clicked()
}

pub(super) fn sections(ui: &mut Ui, state: &mut Detail, details: &mut bool) {
    let (row, _) = ui.allocate_exact_size(vec2(ui.available_width(), 30.0), Sense::hover());
    let inner = row.shrink2(vec2(5.0, 1.0));
    if fold(
        ui,
        inner.with_max_x(row.center().x - 2.0),
        "watch-fold",
        tr!("Watchlist"),
        !state.list_folded,
    ) {
        state.list_folded = !state.list_folded;
        if state.list_folded {
            *details = true;
        }
    }
    if fold(
        ui,
        inner.with_min_x(row.center().x + 2.0),
        "detail-fold",
        tr!("Details"),
        *details,
    ) {
        *details = !*details;
        if !*details {
            state.list_folded = false;
        }
    }
}
impl Detail {
    pub(super) fn select(&mut self, id: &InstrumentId) {
        if self.market.as_ref() != Some(id) {
            self.market = Some(id.clone());
            self.data = None;
            self.retry = false;
            self.alerts = Alerts::default();
        }
    }
    pub(super) fn show(&mut self, ui: &mut Ui, id: &InstrumentId) {
        let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), 35.0), Sense::hover());
        ui.painter()
            .hline(r.x_range(), r.top(), Stroke::new(1.0, theme::ink(26)));
        let name = tr!("MA distance");
        if fold(
            ui,
            r.shrink2(vec2(4.0, 2.0)).with_max_x(r.right() - 44.0),
            "ma-fold",
            name,
            !self.folded,
        ) {
            self.folded = !self.folded;
        }
        if self.folded {
            return;
        }
        self.request = Some(id.clone());
        let refresh = r.with_min_x(r.right() - 34.0).shrink(4.0);
        let button = crate::ui::accessibility::label(
            ui.interact(refresh, ui.scope_id().with("ma-refresh"), Sense::click()),
            tr!("Refresh"),
        )
        .on_hover_text(tr!("Refresh"))
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        icons::paint(
            ui.painter(),
            refresh.shrink(6.0),
            Icon::Cycle,
            if button.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            },
        );
        if button.clicked() {
            self.retry = true;
            self.data = None;
        }
        match &self.data {
            None => {
                ui.label(kit::text(
                    tr!("Loading…"),
                    12.0,
                    kit::REGULAR,
                    theme::text_secondary(),
                ));
            }
            Some(Err(reason)) => {
                ui.add(egui::Label::new(kit::text(reason, 12.0, kit::REGULAR, kit::ORANGE)).wrap());
            }
            Some(Ok(snapshot)) => {
                let snapshot = *snapshot;
                let selected = self.selected.unwrap_or(ALL_MAS);
                render(ui, snapshot, selected, &mut self.dollars, &mut self.alerts);
            }
        }
        ui.add_space(8.0);
    }
}

fn render(ui: &mut Ui, snapshot: Snapshot, selected: u16, dollars: &mut bool, alerts: &mut Alerts) {
    let levels = &snapshot.levels;
    let fg = theme::text_primary();
    let gray = theme::text_secondary();
    let closest = levels.closest(selected, *dollars);
    let (year, month, day) = local_charts_market_core::calendar::civil_from_days(levels.day);
    let mins = (snapshot.fetched_ms + session::eastern_offset_ms(snapshot.fetched_ms))
        .div_euclid(60_000)
        .rem_euclid(1440);
    let line = |ui: &mut Ui, h: f32| {
        ui.allocate_exact_size(vec2(ui.available_width(), h), Sense::hover())
            .0
            .shrink2(vec2(10.0, 0.0))
    };
    let r = line(ui, 22.0);
    let toggle_w = 44.0;
    let stamp_rect = r.with_max_x((r.right() - toggle_w - 6.0).max(r.left() + 40.0));
    let stamp = format!(
        "{year}-{month:02}-{day:02}  {:02}:{:02} ET  ·  ${}",
        mins / 60,
        mins % 60,
        ma::money(levels.close)
    );
    let stamp_galley = kit::galley_fitted(ui, &stamp, 11.0, kit::MEDIUM, gray, stamp_rect.width());
    ui.painter().with_clip_rect(stamp_rect).galley(
        pos2(
            stamp_rect.left(),
            stamp_rect.center().y - stamp_galley.size().y / 2.0,
        ),
        stamp_galley,
        Color32::WHITE,
    );
    let toggle = Rect::from_min_max(
        pos2(r.right() - toggle_w, r.center().y - 9.0),
        pos2(r.right(), r.center().y + 9.0),
    );
    ui.painter().rect_stroke(
        toggle,
        4.0,
        Stroke::new(1.0, theme::ink(26)),
        egui::StrokeKind::Inside,
    );
    let half = toggle.width() / 2.0;
    for (idx, (label, is_dollars, key, a11y)) in [
        ("%", false, "ma-basis-pct", "Δ %"),
        ("$", true, "ma-basis-usd", "Δ USD"),
    ]
    .into_iter()
    .enumerate()
    {
        let seg = Rect::from_min_size(
            pos2(toggle.left() + idx as f32 * half, toggle.top()),
            vec2(half, toggle.height()),
        );
        let resp = crate::ui::accessibility::label(
            ui.interact(seg, ui.scope_id().with(key), Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand)
                .on_hover_text(a11y),
            a11y,
        );
        let active = *dollars == is_dollars;
        if active {
            ui.painter()
                .rect_filled(seg.shrink(1.0), 3.0, theme::ink(24));
        } else if resp.hovered() {
            ui.painter()
                .rect_filled(seg.shrink(1.0), 3.0, theme::ink(12));
        }
        let color = if active || resp.hovered() { fg } else { gray };
        let g = kit::galley(ui, label, 11.0, kit::SEMIBOLD, color, f32::INFINITY);
        ui.painter().galley(
            pos2(
                seg.center().x - g.size().x / 2.0,
                seg.center().y - g.size().y / 2.0,
            ),
            g,
            color,
        );
        if resp.clicked() {
            *dollars = is_dollars;
        }
    }
    if let Some(d) = closest {
        let r = line(ui, 28.0);
        let right = format!("{}   {}", ma::name(d.index), ma::gap(d, *dollars));
        let width = kit::galley(ui, &right, 12.0, kit::SEMIBOLD, fg, f32::INFINITY)
            .size()
            .x;
        ma::label(
            ui,
            r.with_max_x(r.right() - width - 6.0),
            tr!("Closest MA"),
            false,
            fg,
            12.0,
            kit::MEDIUM,
        );
        ma::label(ui, r, &right, true, ma::ink(d.dollars), 12.0, kit::SEMIBOLD);
    }
    let headings = line(ui, 22.0);
    let span = (headings.width() - 44.0) / 3.0;
    let cell = |r: Rect, i: usize| -> Rect {
        if i == 0 {
            return r.with_max_x(r.left() + 44.0);
        }
        let left = r.left() + 44.0 + span * (i - 1) as f32;
        r.with_min_x(left)
            .with_max_x(left + span)
            .shrink2(vec2(2.0, 0.0))
    };
    for (i, text) in ["SMA", tr!("Price"), "Δ USD", "Δ %"]
        .into_iter()
        .enumerate()
    {
        let r = cell(headings, i);
        let basis = match i {
            2 => Some((true, "ma-head-usd")),
            3 => Some((false, "ma-head-pct")),
            _ => None,
        };
        let mut color = gray;
        if let Some((is_dollars, key)) = basis {
            let resp = crate::ui::accessibility::label(
                ui.interact(r, ui.scope_id().with(key), Sense::click())
                    .on_hover_cursor(egui::CursorIcon::PointingHand),
                text,
            );
            if *dollars == is_dollars || resp.hovered() {
                color = fg;
            }
            if resp.clicked() {
                *dollars = is_dollars;
            }
        }
        ma::label(ui, r, text, i != 0, color, 11.0, kit::MEDIUM);
    }
    for i in 0..12 {
        let row = line(ui, 22.0);
        let best = closest.is_some_and(|d| d.index == i);
        if best {
            ui.painter()
                .rect_filled(row.expand2(vec2(4.0, 0.0)), 3.0, theme::ink(16));
        }
        if i % 4 == 0 {
            ui.painter()
                .hline(row.x_range(), row.top(), Stroke::new(1.0, theme::ink(25)));
        }
        let label_rect = cell(row, 0);
        let d = levels.distance(i);
        let active = alerts.active[i];
        let armed = active.is_some();
        let enabled = armed || d.is_some();
        let ma_resp = crate::ui::accessibility::label(
            ui.interact(
                label_rect,
                ui.scope_id().with(("ma-alert", i)),
                if enabled {
                    Sense::click()
                } else {
                    Sense::hover()
                },
            ),
            &ma::name(i),
        );
        if enabled {
            let button = ma_resp
                .clone()
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            button.clone().on_hover_ui(|ui| {
                if let Some(value) = active {
                    ui.strong(threshold_label(value));
                    ui.label(tr!("Click to remove. Right-click to change the alert."));
                } else {
                    ui.strong(tr!("Toggle MA alert (0.25%)"));
                    ui.label(tr!("Right-click to choose a distance or crossing only."));
                }
                ui.label(tr!("Uses live regular-session quotes and today’s averages while Local Charts is open. No extra data requests."));
            });
            if button.clicked() {
                alerts.edit = Some(Edit {
                    ma_index: i as u8,
                    within_pct: (!armed).then_some(0.25),
                });
            }
            if d.is_some() {
                alert_menu(ui, &button, i as u8, alerts);
            }
        } else {
            ma_resp.clone().on_hover_text(tr!(
                "A dash means there is not enough history for that average."
            ));
        }
        if enabled && ma_resp.hovered() {
            ui.painter()
                .rect_filled(label_rect.expand2(vec2(2.0, 0.0)), 3.0, theme::ink(14));
        }
        let text_rect = if armed {
            label_rect.with_max_x((label_rect.right() - 11.0).max(label_rect.left() + 8.0))
        } else {
            label_rect
        };
        ma::label(
            ui,
            text_rect,
            &ma::name(i),
            false,
            ma::color(i),
            11.5,
            kit::SEMIBOLD,
        );
        if armed {
            icons::paint(
                ui.painter(),
                Rect::from_center_size(
                    pos2(label_rect.right() - 5.0, label_rect.center().y),
                    Vec2::splat(10.0),
                ),
                Icon::Bell,
                theme::text_primary(),
            );
        }
        for j in 1..4 {
            let (text, color) = match d {
                Some(v) if j == 1 => (ma::money(v.level), fg),
                Some(v) => (ma::gap(v, j == 2), ma::ink(v.dollars)),
                None => ("—".to_owned(), gray),
            };
            let r = cell(row, j);
            let galley = kit::galley_fitted(
                ui,
                &text,
                12.0,
                if best { kit::SEMIBOLD } else { kit::REGULAR },
                color,
                r.width(),
            );
            ui.painter().with_clip_rect(r).galley(
                pos2(
                    r.right() - galley.size().x,
                    r.center().y - galley.size().y / 2.0,
                ),
                galley,
                Color32::WHITE,
            );
        }
    }
    if alerts.active.iter().enumerate().any(|(i, rule)| {
        rule.is_some()
            && (!alerts.has_regular_trade
                || levels.distance(i).is_none()
                || levels.day != session::local_day(crate::clock::now_ms()))
    }) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(kit::text(
                        tr!(
                            "MA alerts wait for a live regular-session quote and today’s averages."
                        ),
                        11.5,
                        kit::REGULAR,
                        gray,
                    ))
                    .wrap(),
                );
            });
    }
    if levels.levels.iter().any(Option::is_none) {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.add(
                    egui::Label::new(kit::text(
                        tr!("A dash means there is not enough history for that average."),
                        11.5,
                        kit::REGULAR,
                        gray,
                    ))
                    .wrap(),
                );
            });
    }
}

fn threshold_label(value: f64) -> String {
    if value == 0.0 {
        tr!("Crossing only").to_owned()
    } else {
        tr!("Within {gap}%", gap = format!("{value:.2}"))
    }
}

fn alert_menu(ui: &Ui, button: &egui::Response, ma_index: u8, alerts: &mut Alerts) {
    if !button.secondary_clicked()
        && !egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(button))
    {
        return;
    }
    let thresholds = [0.0, 0.10, 0.25, 0.50, 1.0];
    let labels = thresholds.map(threshold_label);
    let mut rows: Vec<_> = labels.iter().map(|label| (label.as_str(), None)).collect();
    rows.push((tr!("Off"), None));
    let current = alerts.active[usize::from(ma_index)];
    kit::fitted_context_menu(ui, button, &rows, |ui| {
        for (value, label) in thresholds.iter().zip(&labels) {
            let within_pct = Some(*value);
            if kit::menu_item_marked(ui, Icon::Check, label, current == within_pct) {
                if current != within_pct {
                    alerts.edit = Some(Edit {
                        ma_index,
                        within_pct,
                    });
                }
                ui.close();
            }
        }
        kit::menu_separator(ui);
        if kit::menu_item_marked(ui, Icon::Check, tr!("Off"), current.is_none()) {
            if current.is_some() {
                alerts.edit = Some(Edit {
                    ma_index,
                    within_pct: None,
                });
            }
            ui.close();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::DataSource;
    use local_charts_market_core::calendar::days_from_civil;
    use local_charts_market_core::screener::MovingAverages;

    fn painted_words(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn ma_alert_menu_sets_crossing_only_and_clicks_toggle_available_levels() {
        use crate::ui::render_tests::Clicker;
        let id = InstrumentId::new(DataSource::Yahoo, "AAPL");
        let day = days_from_civil(2026, 6, 17);
        let mut averages = [Some(102.0); 12];
        averages[11] = None;
        let mut detail = Detail {
            data: Some(Ok(Snapshot {
                fetched_ms: session::open_ms(day) + 60_000,
                levels: MovingAverages {
                    day,
                    close: 100.0,
                    levels: averages,
                },
            })),
            ..Default::default()
        };
        let mut ui = Clicker::new(vec2(330.0, 545.0));
        let mut render = |ui: &mut Ui| detail.show(ui, &id);
        ui.frame(Vec::new(), &mut render);
        ui.click_text("200M", &mut render);
        assert!(detail.alerts.edit.is_none());
        ui.click_text("20D", &mut |ui| detail.show(ui, &id));
        assert_eq!(
            detail.alerts.edit.take(),
            Some(Edit {
                ma_index: 0,
                within_pct: Some(0.25)
            })
        );
        detail.alerts.active[0] = Some(0.25);
        let mut render = |ui: &mut Ui| detail.show(ui, &id);
        ui.frame(Vec::new(), &mut render);
        let pos = ui.rects_of("20D")[0].center();
        let secondary = |pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Secondary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        ui.frame(vec![egui::Event::PointerMoved(pos)], &mut render);
        ui.frame(vec![secondary(true)], &mut render);
        ui.frame(vec![secondary(false)], &mut render);
        ui.frame(Vec::new(), &mut render);
        assert!(ui.popup_open());
        if crate::ui::render_tests::gallery_dir().is_some() {
            ui.save("ma-alert-menu", &mut render);
        }
        ui.click_text("Crossing only", &mut render);
        assert_eq!(
            detail.alerts.edit.take(),
            Some(Edit {
                ma_index: 0,
                within_pct: Some(0.0)
            })
        );
        detail.alerts.active[0] = Some(0.0);
        ui.click_text("20D", &mut |ui| detail.show(ui, &id));
        assert_eq!(
            detail.alerts.edit.take(),
            Some(Edit {
                ma_index: 0,
                within_pct: None
            })
        );
    }

    #[test]
    fn sidebar_agrees_on_closest_ma_in_percent_and_dollar_modes_and_shows_time() {
        let day = days_from_civil(2026, 6, 17);
        let fetched_ms = session::open_ms(day) + 3_600_000; // 10:30 ET
        let mut levels = [None; 12];
        levels[0] = Some(99.0); // 20D: +$1.00 (+1.01%)
        levels[1] = Some(101.01); // 50D: -$1.01 (-1.00%)
        let snapshot = Snapshot {
            fetched_ms,
            levels: MovingAverages {
                day,
                close: 100.0,
                levels,
            },
        };
        let id = InstrumentId::new(DataSource::Yahoo, "AAPL");
        let ctx = egui::Context::default();
        crate::ui::theme::install_offscreen(&ctx);

        let mut detail = Detail {
            data: Some(Ok(snapshot)),
            selected: Some(0b11),
            dollars: false,
            ..Detail::default()
        };
        let run = |detail: &mut Detail| {
            let mut output = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(egui::Pos2::ZERO, vec2(280.0, 500.0))),
                    ..Default::default()
                },
                |ui| detail.show(ui, &id),
            );
            output.textures_delta.clear();
            painted_words(&output)
        };

        let pct_words = run(&mut detail);
        assert!(
            pct_words.iter().any(|w| w.contains("2026-06-17")
                && w.contains("10:30 ET")
                && w.contains("$100.00")),
            "{pct_words:?}"
        );
        assert!(
            pct_words.iter().any(|w| w == "50D   -1.00%"),
            "{pct_words:?}"
        );

        detail.dollars = true;
        let usd_words = run(&mut detail);
        assert!(
            usd_words.iter().any(|w| w == "20D   +1.00"),
            "{usd_words:?}"
        );
    }
}
