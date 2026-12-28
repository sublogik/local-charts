//! Stock start page. The user can search with saved feed preferences or choose
//! a specific provider. An untouched page never makes a market request.
use crate::i18n::{tr, tr_c};
use crate::model::chart::ib_desk::CandlePreset;
use crate::ui::chart::symbol_picker::search::Scope;
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align, Layout, Rect, Sense, Ui, vec2};
use local_charts_market_core::DataSource;

const KEYED_FEEDS: [DataSource; 4] = [
    DataSource::Ibkr,
    DataSource::Alpaca,
    DataSource::Schwab,
    DataSource::Massive,
];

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
    Submit(String),
    Configure(DataSource),
    SecEdgar,
    Calendar,
    OpenScope(Scope),
    Candles(CandlePreset),
    Templates,
    Privacy,
    Help,
}

/// Keep provider prefixes and futures aliases intact until the picker resolves
/// them to an actual listing. Never reinterpret a URL as an instrument.
fn query(raw: &str) -> Option<&str> {
    let text = raw.trim();
    if text.is_empty() {
        return Some("SPY");
    }
    let symbol = match text.split_once(':') {
        Some((prefix, rest)) if !prefix.trim().is_empty() => rest.trim(),
        Some(_) => return None,
        None => text,
    };
    (!symbol.is_empty()
        && !symbol.contains(':')
        && !symbol.starts_with("//")
        && !symbol.contains(char::is_whitespace)
        && symbol.chars().any(char::is_alphanumeric))
    .then_some(text)
}

/// Explicit row clicks remain direct for ordinary stocks. A broker contract
/// needs its canonical ID from search even when its ticker looks like a stock.
fn launch(raw: &str, feed: DataSource) -> Option<Action> {
    let text = query(raw)?;
    if text.contains(':') {
        return accepts(text, feed).then(|| Action::Submit(text.to_owned()));
    }
    if let Some(ticker) = symbol(text)
        && (feed != DataSource::Ibkr
            || local_charts_market_core::market::ibkr_listing::future_query(&ticker).is_none())
    {
        return Some(Action::Open(feed, ticker));
    }
    Some(Action::Submit(format!("{}:{text}", feed.watchlist_slug())))
}

/// Check whether a row can take this input without constructing a new query
/// for each provider on every frame.
fn accepts(text: &str, feed: DataSource) -> bool {
    text.split_once(':')
        .is_none_or(|(prefix, _)| DataSource::from_watchlist_slug(prefix.trim()) == Some(feed))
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
        let label = tr!("Search");
        let button = kit::sheet_button_width(ui, label, false);
        let stacked = width < button + 355.0;
        let page_height = if stacked { 704.0 } else { 620.0 };
        let mut action = None;
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .id_salt("stock-start")
            .show(ui, |ui| {
                ui.add_space(((room.y - page_height) * 0.4).max(8.0));
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(((ui.available_width() - width) * 0.5).max(0.0));
                    ui.vertical(|ui| {
                        ui.set_width(width);
                        ui.spacing_mut().item_spacing = vec2(8.0, if stacked { 7.0 } else { 10.0 });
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
                            let w = width - button - 8.0 - if stacked { 0.0 } else { 204.0 };
                            let id = ui.scope_id().with("stock");
                            let enter = ui.memory(|m| m.has_focus(id))
                                && ui.input_mut(|i| {
                                    i.consume_key(egui::Modifiers::NONE, egui::Key::Enter)
                                });
                            let field =
                                kit::search_field(ui, id, &mut self.ticker, "SPY", w.max(80.0));
                            let ticker = query(&self.ticker);
                            let search = kit::sheet_button(ui, label, false, ticker.is_some());
                            if (enter || search.clicked())
                                && let Some(ticker) = ticker
                            {
                                field.surrender_focus();
                                action = Some(Action::Submit(ticker.to_owned()));
                            }
                            kit::segmented_filling(
                                ui,
                                ui.scope_id().with("style"),
                                &[(true, "1D"), (false, "1m · 15m · 1W")],
                                &mut self.single,
                                if stacked { width } else { 196.0 },
                            );
                        });
                        let ticker = query(&self.ticker);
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
                        // Free zero-setup source first.
                        let can_open = |feed| ticker.is_some_and(|text| accepts(text, feed));
                        if row(ui, DataSource::Yahoo, false, can_open(DataSource::Yahoo)) {
                            action = launch(&self.ticker, DataSource::Yahoo);
                        }
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            ui.spacing_mut().item_spacing = vec2(6.0, 6.0);
                            if kit::sheet_button(ui, tr!("All markets"), false, true).clicked() {
                                self.classic = true;
                            }
                            if kit::sheet_button(ui, tr!("Economic calendar"), false, true)
                                .clicked()
                            {
                                action = Some(Action::Calendar);
                            }
                            if kit::sheet_button(ui, tr!("Crypto"), false, true).clicked() {
                                action = Some(Action::OpenScope(Scope::Crypto));
                            }
                            if kit::sheet_button(ui, tr!("Predictions"), false, true).clicked() {
                                action = Some(Action::OpenScope(Scope::Predictions));
                            }
                        });
                        ui.add_space(6.0);
                        if sec_edgar_row(ui) {
                            action = Some(Action::SecEdgar);
                        }
                        ui.add_space(8.0);
                        ui.label(kit::text(
                            tr!("Broker or API key"),
                            14.0,
                            kit::SEMIBOLD,
                            theme::text_secondary(),
                        ));
                        for feed in KEYED_FEEDS {
                            let needs_setup = matches!(
                                feed,
                                DataSource::Schwab | DataSource::Alpaca | DataSource::Massive
                            ) && configured(feed) != Some(true);
                            if row(ui, feed, needs_setup, needs_setup || can_open(feed)) {
                                action = if needs_setup {
                                    Some(Action::Configure(feed))
                                } else {
                                    launch(&self.ticker, feed)
                                };
                            }
                        }
                        ui.add_space(12.0);
                        ui.horizontal_wrapped(|ui| {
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

fn sec_edgar_row(ui: &mut Ui) -> bool {
    let label = "SEC EDGAR";
    let call = tr!("Set up");
    let info = format!("{} · {}", tr_c!("price", "Free"), tr!("Email only"));
    let size = vec2(ui.available_width(), 51.0);
    let (rect, click) = ui.allocate_exact_size(size, Sense::click());
    let click = crate::ui::accessibility::label(click, label);
    if click.hovered() || click.has_focus() {
        ui.painter()
            .rect_filled(rect, 8.0, theme::selected_tint(true));
    }
    let cy = rect.center().y;
    let icon_rect = Rect::from_center_size(egui::pos2(rect.left() + 23.0, cy), vec2(20.0, 20.0));
    icons::paint(
        ui.painter(),
        icon_rect,
        Icon::SecEdgarMark,
        theme::text_secondary(),
    );
    let fg = theme::text_primary();
    let action = kit::galley(ui, call, 14.0, kit::SEMIBOLD, fg, size.x * 0.32);
    let right = rect.right() - 13.0 - action.size().x;
    let left = rect.left() + 50.0;
    let available = (right - left - 10.0).max(1.0);
    let name = kit::galley(ui, label, 15.0, kit::SEMIBOLD, fg, available);
    let desc = kit::galley(
        ui,
        &info,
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
    click
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
}

fn row(ui: &mut Ui, feed: DataSource, setup: bool, active: bool) -> bool {
    let label = feed.display_name();
    let call = if setup { tr!("Set up") } else { tr!("Open") };
    let info = match feed {
        DataSource::Ibkr => "IB Gateway / TWS".to_owned(),
        DataSource::Yahoo => format!("{} · {}", tr_c!("price", "Free"), tr!("No API key")),
        _ if !setup => tr!("Saved").to_owned(),
        DataSource::Schwab => tr!("App key + secret + sign-in").to_owned(),
        DataSource::Alpaca => tr!("Key ID + secret").to_owned(),
        DataSource::Massive => tr!("API key").to_owned(),
        _ => tr!("Sign in").to_owned(),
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
    let action = kit::galley(ui, call, 14.0, kit::SEMIBOLD, fg, size.x * 0.32);
    let right = rect.right() - 13.0 - action.size().x;
    let left = rect.left() + 50.0;
    let available = (right - left - 10.0).max(1.0);
    let name = kit::galley(ui, label, 15.0, kit::SEMIBOLD, fg, available);
    let desc = kit::galley(
        ui,
        &info,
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
    fn a_start_field_submit_uses_the_picker_and_never_drops_a_prefix() {
        for text in ["NVDA", "IBKR:MESH7", "000660", "BINANCE:BTCUSDT"] {
            let mut screen = Clicker::new(vec2(940., 810.));
            let mut state = Start::default();
            let mut actions = vec![];
            let loaders = std::sync::Once::new();
            let mut body = |ui: &mut Ui| {
                loaders.call_once(|| egui_extras::install_image_loaders(ui.ctx()));
                actions.extend(state.show(ui, "Price only", None, |_| None));
            };
            for _ in 0..3 {
                screen.frame(vec![], &mut body);
            }
            screen.click_text("SPY", &mut body);
            screen.frame(
                vec![
                    egui::Event::Paste(text.into()),
                    egui::Event::Key {
                        key: egui::Key::Enter,
                        physical_key: None,
                        pressed: true,
                        repeat: false,
                        modifiers: egui::Modifiers::NONE,
                    },
                ],
                &mut body,
            );
            screen.click_text("Search", &mut body);
            assert_eq!(
                actions,
                vec![Action::Submit(text.into()), Action::Submit(text.into())]
            );
        }
        assert!(query("https://example.com").is_none());
        assert!(query("AMD TSLA").is_none());
        assert!(launch("IBKR:MESH7", DataSource::Yahoo).is_none());
        assert_eq!(
            launch("IBKR:MESH7", DataSource::Ibkr),
            Some(Action::Submit("IBKR:MESH7".into()))
        );
        assert_eq!(
            launch("MESH7", DataSource::Ibkr),
            Some(Action::Submit(format!(
                "{}:MESH7",
                DataSource::Ibkr.watchlist_slug()
            )))
        );
        assert_eq!(
            launch("AMD", DataSource::Schwab),
            Some(Action::Open(DataSource::Schwab, "AMD".into()))
        );
    }

    #[test]
    fn a_new_install_can_open_without_setup_or_choose_a_provider() {
        for width in [398.0, 1140.0] {
            let mut screen = Clicker::new(vec2(width, 720.0));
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
            // Yahoo Finance appears above broker/key feeds.
            assert!(
                screen.rect_of(DataSource::Yahoo.display_name()).top()
                    < screen.rect_of(DataSource::Ibkr.display_name()).top()
            );
            screen.click_text("Hollow gray", &mut body);
            screen.click_text("Customize", &mut body);
            screen.click_text("Economic calendar", &mut body);
            screen.click_text("Crypto", &mut body);
            screen.click_text("Predictions", &mut body);
            screen.click_text("SEC EDGAR", &mut body);
            screen.click_text(DataSource::Schwab.display_name(), &mut body);
            screen.click_text(DataSource::Yahoo.display_name(), &mut body);
            assert_eq!(
                actions,
                [
                    Action::Candles(CandlePreset::Gray),
                    Action::Templates,
                    Action::Calendar,
                    Action::OpenScope(Scope::Crypto),
                    Action::OpenScope(Scope::Predictions),
                    Action::SecEdgar,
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
