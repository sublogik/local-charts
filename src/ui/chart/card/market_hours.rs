//! Wall-clock schedule in the chart header. Neither hovering nor repainting
//! subscribes to quotes, and a last print never determines a market's phase.
use crate::i18n::{datetime, tr, tr_c};
use crate::model::{chart::moment_format, labels};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align2, Color32, FontId, Galley, Rect, Sense, Stroke, Ui, pos2, vec2};
use local_charts_market_core::market::{
    quote::ExtendedSession,
    session::SessionMode,
    session::clock::{Hours, Phase, Timeline},
};
use local_charts_market_core::{DataSource, calendar::civil_from_days};
use std::sync::Arc;
use std::time::Duration;

const MINUTE: i64 = 60_000;
const DAY: i64 = 1_440 * MINUTE;

pub(super) struct Badge {
    hours: Hours,
    phase: Phase,
    now: i64,
    source: DataSource,
    session: SessionMode,
    continuous: bool,
    text: Option<Arc<Galley>>,
    ink: Color32,
}

fn title(phase: Phase, long: bool) -> &'static str {
    match (phase, long) {
        (Phase::Closed, true) => tr!("Market closed"),
        (Phase::Closed, false) => tr!("Closed"),
        (Phase::Open, true) => tr!("Market open"),
        (Phase::Open, false) => tr_c!("market session", "Open"),
        (Phase::Extended(session), true) => labels::extended_session(session),
        (Phase::Extended(session), false) => labels::extended_tag(session),
    }
}

fn tint(phase: Phase, ink: Color32) -> Color32 {
    match phase {
        Phase::Closed => ink.gamma_multiply(0.56),
        Phase::Open => kit::Tone::Good.color(),
        Phase::Extended(ExtendedSession::Pre) => theme::PRE_MARKET,
        Phase::Extended(ExtendedSession::Post) => Color32::from_rgb(224, 116, 81),
        Phase::Extended(ExtendedSession::Overnight) => Color32::from_rgb(177, 116, 212),
    }
}

impl Badge {
    pub(super) fn new(
        ui: &Ui,
        source: DataSource,
        symbol: &str,
        session: SessionMode,
        now: i64,
        ink: Color32,
        room: f32,
    ) -> Option<Self> {
        if room < 16.0 {
            return None;
        }
        let hours = Hours::for_market(source, symbol)?;
        let phase = hours.phase(now);
        let name = kit::galley(
            ui,
            title(phase, false),
            11.0,
            kit::MEDIUM,
            ink,
            f32::INFINITY,
        );
        let text = (name.size().x + 23.0 <= room).then_some(name);
        Some(Self {
            hours,
            phase,
            now,
            source,
            session,
            continuous: source.is_continuous_future(symbol),
            text,
            ink,
        })
    }

    pub(super) fn width(&self) -> f32 {
        self.text.as_ref().map_or(16.0, |g| g.size().x + 23.0)
    }

    pub(super) fn paint(
        self,
        ui: &mut Ui,
        id: egui::Id,
        action: &mut super::ChartCardAction,
    ) -> Rect {
        let (_, rect) = ui.allocate_space(vec2(self.width(), 18.0));
        let response = crate::ui::accessibility::label(
            ui.interact(rect, id, Sense::click()),
            title(self.phase, true),
        )
        .on_hover_cursor(egui::CursorIcon::PointingHand);
        let pinned = egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(&response));
        if self.hours != Hours::Continuous {
            ui.ctx().request_repaint_after(Duration::from_millis(
                (MINUTE - self.now.rem_euclid(MINUTE)) as u64,
            ));
        }
        let color = tint(self.phase, self.ink);
        let painter = ui.painter();
        painter.rect_filled(
            rect,
            4.0,
            color.gamma_multiply(if pinned || response.hovered() {
                0.23
            } else {
                0.13
            }),
        );
        let center = pos2(rect.left() + 8.0, rect.center().y);
        if self.phase == Phase::Closed {
            painter.line_segment(
                [center - vec2(3., 0.), center + vec2(3., 0.)],
                Stroke::new(2., color),
            );
        } else {
            painter.circle_filled(center, 3.0, color);
        }
        if let Some(text) = self.text {
            painter.galley(
                pos2(rect.left() + 16., rect.center().y - text.size().y * 0.5),
                text,
                self.ink,
            );
        }
        let popup = egui::Popup::from_toggle_button_response(&response)
            .frame(kit::menu_frame().inner_margin(egui::Margin::same(12)))
            .gap(5.)
            .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
        let details = |ui: &mut Ui| {
            popover(
                ui,
                self.hours,
                self.source,
                self.session,
                self.now,
                self.continuous,
            )
        };
        let shown = kit::show_popup(&response, popup, |ui| {
            details(ui);
            if self.continuous && kit::push_button(ui, None, tr!("Show contracts"), true).clicked()
            {
                action.contracts_requested = true;
                ui.close();
            }
        });
        // A second click or Escape should actually dismiss the panel, even if the
        // pointer stays put long enough to trigger the hover preview again.
        let hover_block = id.with("suppress-preview");
        if shown.is_some() {
            ui.data_mut(|data| data.insert_temp(hover_block, true));
        } else if !response.contains_pointer() {
            ui.data_mut(|data| data.remove::<bool>(hover_block));
        } else if !egui::Popup::is_any_open(ui.ctx())
            && !ui.data(|data| data.get_temp::<bool>(hover_block).unwrap_or_default())
        {
            response.on_hover_ui(details);
        }
        rect
    }
}

fn clock(local: i64) -> String {
    let m = local.rem_euclid(DAY) / MINUTE;
    moment_format::active().time_text((m / 60) as u32, (m % 60) as u32, None)
}

fn moment(local: i64) -> String {
    let (y, m, d) = civil_from_days(local.div_euclid(DAY));
    let weekday = datetime::weekday_short_of(y, m, d).unwrap_or_default();
    format!("{weekday}  {}", clock(local))
}

fn offset(ms: i64) -> String {
    let m = ms / MINUTE;
    if m == 0 {
        return "UTC".to_string();
    }
    let sign = if m < 0 { "−" } else { "+" };
    format!("UTC{sign}{:02}:{:02}", m.abs() / 60, m.abs() % 60)
}

fn pair(ui: &mut Ui, first: &str, second: &str, strong: bool) {
    let size = if strong { 14. } else { 12. };
    let first = kit::galley(
        ui,
        first,
        size,
        kit::MEDIUM,
        theme::text_primary(),
        f32::INFINITY,
    );
    let second = kit::galley(
        ui,
        second,
        12.0,
        kit::MEDIUM,
        theme::text_secondary(),
        f32::INFINITY,
    );
    let stacked = first.size().x + second.size().x + 10. > ui.available_width();
    let height = if stacked {
        first.size().y + second.size().y + 2.
    } else {
        first.size().y.max(second.size().y)
    };
    let (r, _) = ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover());
    let a = if stacked {
        r.left_top()
    } else {
        pos2(r.left(), r.center().y - first.size().y / 2.)
    };
    let b = if stacked {
        r.left_bottom() - vec2(0., second.size().y)
    } else {
        pos2(
            r.right() - second.size().x,
            r.center().y - second.size().y / 2.,
        )
    };
    ui.painter().galley(a, first, theme::text_primary());
    ui.painter().galley(b, second, theme::text_secondary());
}

fn popover(
    ui: &mut Ui,
    hours: Hours,
    source: DataSource,
    session: SessionMode,
    now: i64,
    continuous: bool,
) {
    ui.set_width(284.0_f32.min((ui.ctx().content_rect().width() - 40.).max(140.)));
    ui.spacing_mut().item_spacing.y = 6.;
    let phase = hours.phase(now);
    let local = hours.local_ms(now);
    pair(ui, title(phase, true), &moment(local), true);
    let timeline = hours.timeline(now);
    if let Some((at, next)) = timeline.next {
        let duration =
            crate::ui::drawing::render::duration(((at - now + MINUTE - 1) / MINUTE) * 60);
        let change = tr!(
            "{phase} in {duration}",
            phase = title(next, false),
            duration = duration
        );
        pair(ui, &change, &moment(hours.local_ms(at)), false);
    }
    timeline_strip(ui, hours, &timeline, now);
    let zone = hours.zone().replace('_', " ");
    pair(ui, &zone, &offset(local - now), false);
    ui.add_space(1.);
    ui.separator();
    if hours == Hours::UsStock {
        pair(
            ui,
            tr!("Chart session"),
            labels::session_name(session),
            false,
        );
    }
    pair(
        ui,
        source.display_name(),
        if continuous {
            tr!("Periodic updates")
        } else {
            tr!("Trading hours")
        },
        false,
    );
    let hint = if continuous {
        tr!("Follows the front contract through each roll")
    } else if hours == Hours::Continuous {
        tr!("Trades around the clock. Feed availability may vary.")
    } else if hours == Hours::UsStock && phase != Phase::Closed && !session.grid().is_trading(now) {
        tr!("The market is active outside this chart’s selected hours.")
    } else {
        tr!("Scheduled hours. Holidays and your feed can affect availability.")
    };
    ui.add(
        egui::Label::new(
            egui::RichText::new(hint)
                .size(11.5)
                .color(theme::text_secondary()),
        )
        .wrap(),
    );
}

/// A compact exchange day. The exact ranges are available over the strip,
/// even when the exchange has two separate overnight intervals.
pub(in crate::ui::chart) fn summary(ui: &mut Ui, hours: Hours, now: i64) {
    let state = hours.phase(now);
    let timeline = hours.timeline(now);
    let local = hours.local_ms(now);
    ui.spacing_mut().item_spacing.y = 5.;
    pair(ui, title(state, true), &moment(local), false);
    timeline_strip(ui, hours, &timeline, now);
    if timeline.spans.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 11.;
            let mut seen = Vec::new();
            for span in &timeline.spans {
                let phase = span.phase;
                if phase == Phase::Closed || seen.contains(&phase) {
                    continue;
                }
                seen.push(phase);
                let label = kit::galley(
                    ui,
                    title(phase, false),
                    11.5,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                );
                let (rect, _) =
                    ui.allocate_exact_size(vec2(11. + label.size().x, 17.), Sense::hover());
                ui.painter().circle_filled(
                    rect.left_center() + vec2(3., 0.),
                    2.5,
                    tint(phase, theme::text_primary()),
                );
                ui.painter().galley(
                    rect.left_center() + vec2(11., -label.size().y / 2.),
                    label,
                    theme::text_secondary(),
                );
            }
        });
    }
    ui.add_space(3.);
    pair(
        ui,
        &hours.zone().replace('_', " "),
        &offset(local - now),
        false,
    );
    ui.ctx().request_repaint_after(Duration::from_millis(
        (MINUTE - now.rem_euclid(MINUTE)) as u64,
    ));
}

fn timeline_strip(ui: &mut Ui, hours: Hours, timeline: &Timeline, now: i64) {
    if let (Some(first), Some(last)) = (timeline.spans.first(), timeline.spans.last()) {
        let (r, response) = ui.allocate_exact_size(vec2(ui.available_width(), 36.), Sense::hover());
        let x = |at: i64| {
            r.left()
                + ((at - first.start_ms) as f64 / (last.end_ms - first.start_ms) as f64) as f32
                    * r.width()
        };
        let p = ui.painter();
        let top = r.top() + 5.;
        for span in &timeline.spans {
            let color = if span.phase == Phase::Closed {
                kit::primary(0.14)
            } else {
                tint(span.phase, theme::text_primary())
            };
            let band =
                Rect::from_min_max(pos2(x(span.start_ms), top), pos2(x(span.end_ms), top + 6.));
            p.rect_filled(band.shrink2(vec2(0.55, 0.)), 2., color);
        }
        let marker = x(now);
        p.vline(
            marker,
            (top - 4.)..=(top + 10.),
            Stroke::new(2., theme::text_primary()),
        );
        for (at, anchor) in [
            (first.start_ms, Align2::LEFT_BOTTOM),
            (timeline.noon_ms, Align2::CENTER_BOTTOM),
            (last.end_ms, Align2::RIGHT_BOTTOM),
        ] {
            p.text(
                pos2(x(at), r.bottom()),
                anchor,
                clock(hours.local_ms(at)),
                FontId::proportional(10.5),
                theme::text_secondary(),
            );
        }
        response.on_hover_ui(|ui| {
            ui.set_width(252.0_f32.min((ui.ctx().content_rect().width() - 36.).max(142.)));
            ui.spacing_mut().item_spacing.y = 5.;
            for span in &timeline.spans {
                let start = hours.local_ms(span.start_ms);
                let end = hours.local_ms(span.end_ms);
                let finish = if end.div_euclid(DAY) == start.div_euclid(DAY) {
                    clock(end)
                } else {
                    moment(end)
                };
                pair(
                    ui,
                    title(span.phase, false),
                    &format!("{} – {finish}", clock(start)),
                    false,
                );
            }
            ui.add(
                egui::Label::new(kit::text(
                    tr!("Scheduled hours. Holidays and your feed can affect availability."),
                    11.5,
                    kit::REGULAR,
                    theme::text_secondary(),
                ))
                .wrap(),
            );
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Screen;
    use local_charts_market_core::calendar::days_from_civil;

    #[test]
    fn the_session_pins_until_dismissed_even_in_a_compact_header() {
        use crate::ui::render_tests::Clicker;
        let monday = days_from_civil(2026, 12, 28) * DAY;
        for room in [180., 16.] {
            let mut rig = Clicker::new(vec2(480., 320.));
            let mut body = |ui: &mut Ui| {
                let mut action = Default::default();
                Badge::new(
                    ui,
                    DataSource::Ibkr,
                    "NVDA",
                    SessionMode::Hours23,
                    monday + 100 * MINUTE,
                    theme::text_primary(),
                    room,
                )
                .unwrap()
                .paint(ui, ui.make_persistent_id("session"), &mut action);
                assert!(!action.contracts_requested);
            };
            rig.frame(vec![], &mut body);
            let at = rig.rect_of("Overnight").center();
            let away = pos2(450., 300.);
            rig.click_at(at, &mut body);
            rig.frame(vec![egui::Event::PointerMoved(away)], &mut body);
            assert!(rig.popup_open());
            assert!(rig.words().iter().any(|s| s == "Trading hours"));
            assert!(rig.words().iter().any(|s| s == "23 hours"));
            assert!(rig.words().iter().any(|s| s.contains("outside this chart")));
            rig.click_at(at, &mut body);
            for _ in 0..12 {
                rig.frame(vec![], &mut body);
            }
            assert!(!rig.popup_open());
            assert!(rig.rects_of("Trading hours").is_empty());
            rig.click_at(at, &mut body);
            assert!(rig.popup_open());
            rig.click_at(away, &mut body);
            assert!(!rig.popup_open());
            rig.frame(vec![egui::Event::PointerMoved(at)], &mut body);
            for _ in 0..12 {
                rig.frame(vec![], &mut body);
            }
            assert!(!rig.popup_open());
            assert!(
                !rig.rects_of("Trading hours").is_empty(),
                "hover returns after leaving"
            );
        }
    }

    #[test]
    #[ignore = "render the native session panel with an offline clock"]
    fn gallery_of_market_sessions() {
        let _restore = theme::RestoreDefaultTheme;
        let monday = days_from_civil(2026, 12, 28) * DAY;
        for (name, minutes, symbol, light) in [
            ("closed", 36, "NVDA", false),
            ("overnight", 100, "NVDA", false),
            ("pre", 622, "NVDA", false),
            ("open", 935, "NVDA", false),
            ("post", 1320, "NVDA", false),
            ("future", 110, "MES@CME.USD.CONTFUT.711280073", false),
            ("light", 935, "NVDA", true),
            ("seoul", 100, "000660@KRX.KRW.135790", false),
        ] {
            let mut screen = Screen::new(vec2(480., 315.));
            if light {
                theme::apply(&screen.ctx, theme::AppTheme::Light);
            }

            let center = std::cell::Cell::new(egui::Pos2::ZERO);
            let frame = |screen: &mut Screen, events| {
                screen.run(events, |ui| {
                    egui::Frame::new()
                        .fill(theme::background())
                        .inner_margin(12)
                        .show(ui, |ui| {
                            ui.set_min_size(vec2(456., 291.));
                            ui.horizontal(|ui| {
                                ui.label(
                                    egui::RichText::new(DataSource::Ibkr.display_symbol(symbol))
                                        .size(13.0)
                                        .strong(),
                                );
                                ui.label(
                                    egui::RichText::new("·  15m")
                                        .size(12.0)
                                        .color(theme::text_secondary()),
                                );
                                if DataSource::Ibkr.is_continuous_future(symbol) {
                                    super::super::header::contract_button(
                                        ui,
                                        tr!("Continuous").to_owned(),
                                        theme::text_primary().gamma_multiply(0.86),
                                        tr!("Follows the front contract through each roll"),
                                    );
                                }
                                let r = Badge::new(
                                    ui,
                                    DataSource::Ibkr,
                                    symbol,
                                    SessionMode::Hours24,
                                    monday + minutes * MINUTE,
                                    theme::text_primary(),
                                    180.,
                                )
                                .unwrap()
                                .paint(
                                    ui,
                                    egui::Id::unique("session"),
                                    &mut Default::default(),
                                );
                                center.set(r.center());
                            });
                        });
                })
            };
            frame(&mut screen, vec![]);
            let at = center.get();
            frame(&mut screen, vec![egui::Event::PointerMoved(at)]);
            for pressed in [true, false] {
                frame(
                    &mut screen,
                    vec![egui::Event::PointerButton {
                        pos: at,
                        button: egui::PointerButton::Primary,
                        pressed,
                        modifiers: egui::Modifiers::NONE,
                    }],
                );
            }
            let mut output = frame(&mut screen, vec![egui::Event::PointerGone]);
            for _ in 0..12 {
                output = frame(&mut screen, vec![]);
            }
            assert!(egui::Popup::is_any_open(&screen.ctx));
            screen.save(&format!("market-session-{name}"), output);
        }
    }
}
