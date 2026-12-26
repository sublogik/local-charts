//! Stock start page. No market request until a source is chosen. All brokerage
//! setup goes through the same forms used by an existing chart.
use crate::i18n::tr;
use crate::model::chart::ib_desk::CandlePreset;
use crate::model::screener::SOURCES;
use crate::ui::{kit, theme};
use degenview_market_core::DataSource;
use eframe::egui::{self, Align, Layout, Rect, Sense, Ui, vec2};

#[derive(Default)]
pub struct Start {
    pub ticker: String,
    pub single: bool,
    pub classic: bool,
    pub candle_error: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Open(DataSource, String),
    Configure(DataSource),
    Candles(CandlePreset),
    Templates,
    Privacy,
    Help,
}

fn symbol(query: &str) -> Option<String> {
    let s = query.trim().to_ascii_uppercase();
    if s.is_empty() {
        return Some("SPY".into());
    }
    (s.len() <= 12
        && s.as_bytes()[0].is_ascii_alphabetic()
        && s.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        && !s.contains("..")
        && !s.ends_with(['.', '-']))
    .then_some(s)
}

impl Start {
    pub fn show(
        &mut self,
        ui: &mut Ui,
        template: &str,
        candles: Option<CandlePreset>,
        configured: impl Fn(DataSource) -> Option<bool>,
    ) -> Option<Action> {
        let room = ui.available_size();
        let width = (room.x - 24.0).clamp(200.0, 540.0);
        let mut action = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("stock-start")
            .show(ui, |ui| {
                ui.add_space(((room.y - 580.0) * 0.4).max(4.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(((ui.available_width() - width) * 0.5).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(8.0, 10.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.label(kit::text(
                                tr!("Open a stock chart"),
                                if width < 365.0 { 19.0 } else { 24.0 },
                                kit::SEMIBOLD,
                                theme::text_primary(),
                            ));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if kit::sheet_button(ui, tr!("Help & FAQ"), false, true).clicked() {
                                    action = Some(Action::Help)
                                }
                            });
                        });
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            let w = if width < 380.0 { width } else { width - 204.0 };
                            kit::search_field(
                                ui,
                                ui.scope_id().with("stock"),
                                &mut self.ticker,
                                "SPY",
                                w,
                            );
                            kit::segmented_filling(
                                ui,
                                ui.scope_id().with("style"),
                                &[(true, "1D"), (false, "1m · 15m · 1W")],
                                &mut self.single,
                                if width < 380.0 { width } else { 196.0 },
                            );
                        });
                        let ticker = symbol(&self.ticker);
                        if ticker.is_none() {
                            ui.label(kit::text(
                                tr!("Enter one stock symbol, such as SPY or BRK.B."),
                                13.0,
                                kit::MEDIUM,
                                kit::ORANGE,
                            ));
                        }
                        if let Some(preset) = candles {
                            ui.horizontal_wrapped(|ui| {
                                ui.label(kit::text(
                                    tr!("Candles"),
                                    14.0,
                                    kit::REGULAR,
                                    theme::text_secondary(),
                                ));
                                let mut chosen = preset;
                                kit::segmented(
                                    ui,
                                    ui.scope_id().with("candles"),
                                    &CandlePreset::choices(),
                                    &mut chosen,
                                );
                                if chosen != preset {
                                    action = Some(Action::Candles(chosen));
                                }
                            });
                            if let Some(error) = &self.candle_error {
                                ui.label(kit::text(error, 13.0, kit::REGULAR, kit::ORANGE));
                            }
                        }
                        ui.horizontal_wrapped(|ui| {
                            ui.label(kit::text(
                                tr!("Indicators"),
                                14.0,
                                kit::REGULAR,
                                theme::text_secondary(),
                            ));
                            ui.add(
                                egui::Label::new(kit::text(
                                    template,
                                    14.0,
                                    kit::SEMIBOLD,
                                    theme::text_primary(),
                                ))
                                .truncate(),
                            )
                            .on_hover_text(template);
                            if kit::sheet_button(ui, tr!("Customize"), false, true).clicked() {
                                action = Some(Action::Templates);
                            }
                        });
                        ui.add_space(4.0);
                        ui.label(kit::text(
                            tr!("Choose a stock feed"),
                            14.0,
                            kit::SEMIBOLD,
                            theme::text_secondary(),
                        ));
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for &feed in SOURCES {
                            let needs_setup = matches!(
                                feed,
                                DataSource::Schwab | DataSource::Alpaca | DataSource::Massive
                            ) && configured(feed) != Some(true);
                            let active = needs_setup || ticker.is_some();
                            if row(ui, feed, needs_setup, active) && active {
                                if needs_setup {
                                    action = Some(Action::Configure(feed));
                                } else if let Some(ticker) = &ticker {
                                    action = Some(Action::Open(feed, ticker.clone()));
                                }
                            }
                        }
                        ui.add_space(12.0);
                        ui.horizontal_wrapped(|ui| {
                            if kit::sheet_button(ui, tr!("All markets"), false, true).clicked() {
                                self.classic = true
                            }
                            if kit::sheet_button(ui, tr!("Market Data"), false, true).clicked() {
                                action = Some(Action::Configure(DataSource::Ibkr))
                            }
                            if kit::sheet_button(ui, tr!("Privacy"), false, true).clicked() {
                                action = Some(Action::Privacy)
                            }
                        });
                        ui.add_space(4.0);
                        crate::ui::settings::equity_access::privacy_notice(ui);
                        ui.add_space(14.0);
                    });
                });
            });
        action
    }
}

fn row(ui: &mut Ui, feed: DataSource, setup: bool, active: bool) -> bool {
    let label = feed.display_name();
    let call = if setup { tr!("Set up") } else { tr!("Open") };
    let info = match feed {
        DataSource::Ibkr => "IB Gateway / TWS",
        DataSource::Yahoo => tr!("No API key"),
        _ if !setup => tr!("Saved"),
        DataSource::Schwab => tr!("App key + secret + sign-in"),
        DataSource::Alpaca => tr!("Key ID + secret"),
        DataSource::Massive => tr!("API key"),
        _ => tr!("Sign in"),
    };
    let size = vec2(ui.available_width(), 51.0);
    let (rect, click) = ui.allocate_exact_size(
        size,
        if active {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let click = crate::ui::accessibility::label(click, label);
    let hover = active && (click.hovered() || click.has_focus());
    if hover {
        ui.painter()
            .rect_filled(rect, 8.0, theme::selected_tint(true));
    }
    let cy = rect.center().y;
    let logo = Rect::from_center_size(egui::pos2(rect.left() + 23.0, cy), vec2(26.0, 26.0));
    ui.painter()
        .add(kit::source_logo::ring(feed, logo, theme::separator()));
    kit::source_logo::paint(ui, feed, logo);
    let fg = if active {
        theme::text_primary()
    } else {
        theme::text_tertiary()
    };
    let action = kit::galley(
        ui,
        call,
        14.0,
        kit::SEMIBOLD,
        if active { theme::accent() } else { fg },
        size.x * 0.32,
    );
    let right = rect.right() - 13.0 - action.size().x;
    let left = rect.left() + 50.0;
    let available = (right - left - 10.0).max(1.0);
    let name = kit::galley(ui, label, 15.0, kit::SEMIBOLD, fg, available);
    let desc = kit::galley(
        ui,
        info,
        12.0,
        kit::REGULAR,
        theme::text_secondary(),
        available,
    );
    let draw = |x, y, g: std::sync::Arc<egui::Galley>| {
        ui.painter()
            .galley(egui::pos2(x, y - g.size().y * 0.5), g, fg)
    };
    draw(left, cy - 8.0, name);
    draw(left, cy + 9.0, desc);
    draw(right, cy, action);
    if active {
        click
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .clicked()
    } else {
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::render_tests::Clicker;
    #[test]
    fn a_new_install_can_open_without_setup_or_choose_a_provider() {
        for width in [398.0, 1140.0] {
            let mut screen = Clicker::new(vec2(width, 630.0));
            let mut state = Start {
                ticker: "amd".into(),
                ..Default::default()
            };
            let mut actions = Vec::new();
            let loaders = std::sync::Once::new();
            let mut body = |ui: &mut Ui| {
                loaders.call_once(|| egui_extras::install_image_loaders(ui.ctx()));
                if let Some(a) = state.show(ui, "Price only", Some(CandlePreset::Classic), |_| {
                    Some(false)
                }) {
                    actions.push(a)
                }
            };
            for _ in 0..4 {
                screen.frame(vec![], &mut body);
            }
            screen.save(&format!("start-{width}"), &mut body);
            screen.click_text("Hollow gray", &mut body);
            screen.click_text("Customize", &mut body);
            screen.click_text(DataSource::Schwab.display_name(), &mut body);
            screen.click_text(DataSource::Yahoo.display_name(), &mut body);
            assert_eq!(
                actions,
                [
                    Action::Candles(CandlePreset::Gray),
                    Action::Templates,
                    Action::Configure(DataSource::Schwab),
                    Action::Open(DataSource::Yahoo, "AMD".into())
                ]
            );
        }
        assert_eq!(symbol(""), Some("SPY".into()));
        assert!(symbol("AMD TSLA").is_none());
        assert!(symbol("https://example.com").is_none());
    }
}
