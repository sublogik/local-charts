//! The in-app alert card: at the bottom left of the window when an alert fires, gone after six
//! seconds without hover or keyboard focus, or on ✕. A price alert's card names the market,
//! what it crossed and the price now, and leads to its chart and to the alert. A burst queues
//! unseen cards and leaves the one being acted on in place.
//!
//! The state is shared (`SharedAlertBanner`) and every workspace window paints it: egui keeps an
//! area in the viewport that drew it, and the app's own root viewport is never on screen.

use crate::i18n::tr;
use crate::model::alert::notification::{banners_enabled, crossing};
use crate::model::alert::{
    AlertAsset, AlertId, AlertNotificationSettings, AlertTriggerEvent, PriceUnit,
};
use crate::ui::icons::{self, Icon};
use crate::ui::{kit, theme};
use eframe::egui::{self, Align2, Color32, Id, Sense, Stroke, Vec2};
use local_charts_market_core::lock::lock;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// How long a banner stays up on its own.
pub const AUTO_DISMISS_MS: i64 = 6_000;

/// How wide the card is drawn.
const WIDTH: f32 = 348.0;
/// From the window's left and bottom edges.
const MARGIN: f32 = 16.0;
const LOGO: f32 = 28.0;
const TRAIL: Vec2 = Vec2::new(104.0, 40.0);
/// Fewer prices than this draw no line worth showing.
const TRAIL_MIN: usize = 4;

/// What the app knows of a market beside the trigger itself.
#[derive(Clone, Debug, Default)]
pub struct MarketContext {
    /// The day's move, in percent.
    pub change_percent: Option<f64>,
    /// The market's latest prices, oldest first, in its own currency.
    pub trail: Vec<f64>,
}

/// What a click on the card asks for.
#[derive(Clone, Debug, PartialEq)]
pub enum BannerAction {
    OpenChart(AlertAsset),
    EditAlert(AlertId),
    FromCard { event_id: u64, snooze: bool },
}

#[derive(Clone, Debug, PartialEq)]
struct PriceCard {
    event_id: u64,
    detail: String,
    alert_id: AlertId,
    asset: AlertAsset,
    crossing: String,
    price: String,
    change_percent: Option<f64>,
    target: f64,
    trail: Vec<f64>,
}

#[derive(Clone, Debug, PartialEq)]
enum Content {
    Price(Box<PriceCard>),
    /// A script alert, a calendar reminder or a moving average: what it is and what it says.
    Note {
        title: String,
        detail: String,
    },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Banner {
    pub id: u64,
    content: Content,
    /// When the alert fired, which the card shows.
    fired_at_ms: i64,
    /// When the six seconds began: shown, or last hovered or focused.
    shown_at_ms: i64,
}

impl Banner {
    fn expired(&self, now_ms: i64) -> bool {
        !(0..AUTO_DISMISS_MS).contains(&now_ms.saturating_sub(self.shown_at_ms))
    }
}

#[derive(Default)]
pub struct AlertBannerState {
    price: Option<Banner>,
    waiting: std::collections::VecDeque<Banner>,
    painted: bool,
    /// A repaint in another window must not release the card under the user's pointer or focus.
    held_by: Option<egui::ViewportId>,
}

/// The one banner slot, shared by the app and every window that paints it.
#[derive(Clone, Default)]
pub struct SharedAlertBanner(Arc<Mutex<AlertBannerState>>);

impl SharedAlertBanner {
    /// Shows a price alert unless banners are switched off. Returns whether it was shown.
    pub fn show_price(
        &self,
        event: &AlertTriggerEvent,
        market: MarketContext,
        settings: &AlertNotificationSettings,
        now_ms: i64,
    ) -> bool {
        lock(&self.0).show_price(event, market, settings, now_ms)
    }

    /// Shows a script alert's name and first message line.
    pub fn show_script(&self, id: u64, name: &str, message: &str, at: i64) {
        lock(&self.0).show_script(id, name, message, at);
    }

    pub fn is_empty(&self) -> bool {
        lock(&self.0).is_empty()
    }

    /// Paints the banner into the window `ctx` belongs to, if one is up.
    pub fn show(&self, ctx: &egui::Context, now_ms: i64) -> Option<BannerAction> {
        show(ctx, &mut lock(&self.0), now_ms)
    }
}

impl AlertBannerState {
    #[cfg(test)]
    pub fn price(&self) -> Option<&Banner> {
        self.price.as_ref()
    }

    pub fn is_empty(&self) -> bool {
        self.price.is_none()
    }

    /// Shows a price alert unless banners are switched off. Returns whether it was shown.
    pub fn show_price(
        &mut self,
        event: &AlertTriggerEvent,
        market: MarketContext,
        settings: &AlertNotificationSettings,
        now_ms: i64,
    ) -> bool {
        if !banners_enabled(settings) || !event.may_notify(now_ms) {
            return false;
        }
        if event.delivery.test {
            self.show_script(
                event.id,
                tr!("Test alert"),
                tr!("The alert was saved and delivered."),
                now_ms,
            );
            return true;
        }
        let detail = [
            (!event.delivery.note.is_empty())
                .then(|| event.delivery.note.chars().take(160).collect::<String>()),
            crate::model::alert::notification::timing(event),
        ]
        .into_iter()
        .flatten()
        .collect::<Vec<_>>()
        .join("\n");
        self.push(Banner {
            id: event.id,
            content: Content::Price(Box::new(PriceCard {
                event_id: event.id,
                detail,
                alert_id: event.alert_id,
                asset: event.asset.clone(),
                crossing: crossing(event),
                price: event.format_price(event.observed_value),
                change_percent: market
                    .change_percent
                    .filter(|value| !event.delivery.volume && value.is_finite()),
                target: event.target,
                // The level of a converted alert is in another currency than the prices.
                trail: if !event.delivery.volume && event.unit == PriceUnit::Quote {
                    market.trail
                } else {
                    Vec::new()
                },
            })),
            fired_at_ms: event.timestamp_ms,
            shown_at_ms: now_ms,
        });
        true
    }

    pub fn show_script(&mut self, id: u64, name: &str, message: &str, at: i64) {
        let cut = |text: &str| text.chars().take(120).collect::<String>();
        self.push(Banner {
            id,
            content: Content::Note {
                title: cut(name),
                detail: cut(message.lines().next().unwrap_or_default()),
            },
            fired_at_ms: at,
            shown_at_ms: at,
        });
    }

    fn push(&mut self, banner: Banner) {
        if self.held_by.is_some() {
            self.waiting.push_back(banner);
            return;
        }
        if let Some(old) = self.price.replace(banner)
            && !self.painted
        {
            self.waiting.push_back(old);
        }
        self.painted = false;
    }

    fn dismiss_price(&mut self, now: i64) {
        self.held_by = None;
        self.price = self.waiting.pop_front();
        if let Some(card) = &mut self.price {
            card.shown_at_ms = now;
        }
        self.painted = false;
    }

    /// Drops banners that have been up long enough.
    pub fn expire(&mut self, now_ms: i64) {
        if self
            .price
            .as_ref()
            .is_some_and(|banner| banner.expired(now_ms))
        {
            self.dismiss_price(now_ms);
        }
    }

    /// Milliseconds until the banner expires, for scheduling a repaint.
    pub fn next_expiry_in(&self, now_ms: i64) -> Option<i64> {
        self.price.as_ref().map(|banner| {
            banner
                .shown_at_ms
                .saturating_add(AUTO_DISMISS_MS)
                .saturating_sub(now_ms)
                .max(0)
        })
    }
}

/// Paints the banner at the bottom left. Pointer hover or keyboard focus keeps it up.
pub fn show(
    ctx: &egui::Context,
    state: &mut AlertBannerState,
    now_ms: i64,
) -> Option<BannerAction> {
    state.expire(now_ms);
    let banner = state.price.as_mut()?;
    state.painted = true;
    let mut dismissed = false;
    let mut action = None;
    let area = egui::Area::new(Id::unique("alert-banners"))
        .order(egui::Order::Foreground)
        .anchor(Align2::LEFT_BOTTOM, Vec2::new(MARGIN, -MARGIN))
        .show(ctx, |ui| {
            egui::Frame::new()
                .fill(theme::popover())
                .stroke(Stroke::new(1.0, kit::primary(0.12)))
                .corner_radius(12.0)
                .shadow(egui::Shadow {
                    offset: [0, 3],
                    blur: 12,
                    spread: 0,
                    color: Color32::from_black_alpha(100),
                })
                .inner_margin(egui::Margin::symmetric(16, 14))
                .show(ui, |ui| {
                    ui.set_width(WIDTH - 32.0);
                    ui.spacing_mut().item_spacing = Vec2::new(10.0, 2.0);
                    (dismissed, action) = match &banner.content {
                        Content::Price(card) => price_card(ui, card, banner.fired_at_ms),
                        Content::Note { title, detail } => {
                            (note(ui, title, detail, banner.fired_at_ms), None)
                        }
                    };
                });
        });
    // The card stands on its bottom edge by the height it had last: drawn again at once where that
    // was another, so it never jumps into place.
    if (area.response.rect.bottom() - (ctx.content_rect().bottom() - MARGIN)).abs() > 0.5 {
        ctx.request_discard("the alert card's height changed");
    }
    let focused = ctx
        .memory(|m| m.focused())
        .and_then(|id| ctx.read_response(id))
        .filter(|r| r.layer_id == area.response.layer_id && r.has_focus());
    let window = ctx.viewport_id();
    if area.response.contains_pointer() || focused.is_some() {
        state.held_by = Some(window);
        banner.shown_at_ms = now_ms;
    } else if state.held_by == Some(window) {
        state.held_by = None;
    }
    if dismissed || action.is_some() {
        // The next card uses the same controls. Enter must not follow the old focus onto it.
        if let Some(control) = focused {
            control.surrender_focus();
        }
        state.dismiss_price(now_ms);
        ctx.request_repaint();
    }
    if let Some(ms) = state.next_expiry_in(now_ms) {
        ctx.request_repaint_after(Duration::from_millis(ms.max(50) as u64));
    }
    action
}

/// The time and ✕ at the right end of the card's first line; returns whether ✕ was clicked.
fn corner(ui: &mut egui::Ui, fired_at_ms: i64) -> bool {
    let close = icons::button(
        ui,
        Icon::Xmark,
        18.0,
        theme::text_secondary(),
        tr!("Dismiss"),
    )
    .clicked();
    ui.label(kit::text(
        kit::time_text::clock_time_seconds(Some(fired_at_ms)),
        kit::size::SUBHEADLINE,
        kit::REGULAR,
        theme::text_secondary(),
    ));
    close
}

fn price_card(
    ui: &mut egui::Ui,
    card: &PriceCard,
    fired_at_ms: i64,
) -> (bool, Option<BannerAction>) {
    let AlertAsset {
        instrument,
        symbol,
        name,
    } = &card.asset;
    let mut dismissed = false;
    let mut action = None;
    ui.horizontal(|ui| {
        let (logo, _) = ui.allocate_exact_size(Vec2::splat(LOGO), Sense::hover());
        kit::chart_icon(ui, logo, &instrument.symbol, instrument.source, false);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            dismissed = corner(ui, fired_at_ms);
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                line(ui, symbol, 14.0, kit::SEMIBOLD, theme::text_primary());
                if !name.is_empty() && name != symbol {
                    line(
                        ui,
                        name,
                        kit::size::SUBHEADLINE,
                        kit::REGULAR,
                        theme::text_secondary(),
                    );
                }
            });
        });
    });
    ui.add_space(8.0);
    let rising = card.change_percent.is_none_or(|percent| percent >= 0.0);
    let ink = if rising { theme::up() } else { theme::down() };
    ui.horizontal(|ui| {
        let trail = card.trail.len() >= TRAIL_MIN;
        let words = ui.available_width()
            - if trail {
                TRAIL.x + ui.spacing().item_spacing.x
            } else {
                0.0
            };
        ui.allocate_ui_with_layout(
            Vec2::new(words, TRAIL.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_width(words);
                line(
                    ui,
                    &card.crossing,
                    14.0,
                    kit::REGULAR,
                    theme::text_primary(),
                );
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;
                    ui.label(kit::text(
                        &card.price,
                        kit::size::BODY,
                        kit::REGULAR,
                        theme::text_primary(),
                    ));
                    if let Some(percent) = card.change_percent {
                        ui.label(kit::text(
                            format!("{percent:+.2}%"),
                            kit::size::BODY,
                            kit::REGULAR,
                            ink,
                        ));
                    }
                });
            },
        );
        if trail {
            let (rect, _) = ui.allocate_exact_size(TRAIL, Sense::hover());
            paint_trail(ui.painter(), rect, &card.trail, card.target, ink);
        }
    });
    if !card.detail.is_empty() {
        ui.add_space(4.);
        ui.add(
            egui::Label::new(kit::text(
                &card.detail,
                kit::size::SUBHEADLINE,
                kit::REGULAR,
                theme::text_secondary(),
            ))
            .wrap(),
        );
    }
    ui.add_space(8.0);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing.x = 14.0;
        if link(ui, tr!("Open Chart")) {
            action = Some(BannerAction::OpenChart(card.asset.clone()));
        }
        if link(ui, tr!("Edit alert…")) {
            action = Some(BannerAction::EditAlert(card.alert_id));
        }
        for (title, snooze) in [(tr!("Snooze 15 min"), true), (tr!("Turn off"), false)] {
            if link(ui, title) {
                action = Some(BannerAction::FromCard {
                    event_id: card.event_id,
                    snooze,
                });
            }
        }
    });
    (dismissed, action)
}

/// A card that says something without a market to lead to; returns whether ✕ was clicked.
fn note(ui: &mut egui::Ui, title: &str, detail: &str, fired_at_ms: i64) -> bool {
    let mut dismissed = false;
    ui.horizontal(|ui| {
        icons::inline(ui, Icon::BellFill, 14.0, kit::ORANGE);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            dismissed = corner(ui, fired_at_ms);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                line(ui, title, 14.0, kit::SEMIBOLD, theme::text_primary());
            });
        });
    });
    if !detail.is_empty() {
        ui.add_space(4.0);
        ui.label(kit::text(
            detail,
            kit::size::BODY,
            kit::REGULAR,
            theme::text_primary(),
        ));
    }
    dismissed
}

fn line(ui: &mut egui::Ui, words: &str, size: f32, weight: f32, color: Color32) {
    ui.add(egui::Label::new(kit::text(words, size, weight, color)).truncate());
}

fn link(ui: &mut egui::Ui, words: &str) -> bool {
    ui.add(
        egui::Label::new(
            kit::text(
                words,
                kit::size::CALLOUT,
                kit::REGULAR,
                theme::text_secondary(),
            )
            .underline(),
        )
        .selectable(false)
        .sense(Sense::click()),
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand)
    .clicked()
}

/// The market's latest prices against the alert's level, a dashed line.
fn paint_trail(painter: &egui::Painter, rect: egui::Rect, trail: &[f64], level: f64, ink: Color32) {
    let (low, high) = trail.iter().fold((level, level), |(low, high), price| {
        (low.min(*price), high.max(*price))
    });
    let span = high - low;
    if span <= 0.0 || !span.is_finite() {
        return;
    }
    let area = rect.shrink(3.0);
    let y = |price: f64| area.bottom() - ((price - low) / span) as f32 * area.height();
    let step = area.width() / (trail.len() - 1) as f32;
    let points: Vec<egui::Pos2> = trail
        .iter()
        .enumerate()
        .map(|(index, price)| egui::pos2(area.left() + step * index as f32, y(*price)))
        .collect();
    painter.extend(egui::Shape::dashed_line(
        &[
            egui::pos2(area.left(), y(level)),
            egui::pos2(area.right(), y(level)),
        ],
        Stroke::new(1.0, kit::ORANGE),
        3.0,
        3.0,
    ));
    let last = points[points.len() - 1];
    painter.add(egui::Shape::line(points, Stroke::new(1.5, ink)));
    painter.circle_filled(last, 2.5, ink);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertDeliveryRecord, AlertEventOrigin};
    use crate::ui::render_tests::{Clicker, Screen};
    use local_charts_market_core::{DataSource, InstrumentId};

    fn event(id: u64) -> AlertTriggerEvent {
        AlertTriggerEvent {
            id,
            alert_id: 1,
            asset: AlertAsset::new(
                InstrumentId::new(DataSource::Binance, "BTCUSDT"),
                "BTC",
                "Bitcoin",
            ),
            observed_value: 70_050.0,
            target: 70_000.0,
            unit: PriceUnit::Quote,
            timestamp_ms: 0,
            quote_fingerprint: "f".into(),
            origin: AlertEventOrigin::Live,
            delivery: AlertDeliveryRecord::default(),
            sound: None,
        }
    }

    #[test]
    fn a_price_card_says_what_was_crossed_and_leads_to_the_chart_and_the_alert() {
        let _restore = theme::RestoreDefaultTheme;
        for (link, expected) in [
            ("Open Chart", BannerAction::OpenChart(event(1).asset)),
            ("Edit alert…", BannerAction::EditAlert(1)),
            (
                "Snooze 15 min",
                BannerAction::FromCard {
                    event_id: 1,
                    snooze: true,
                },
            ),
            (
                "Turn off",
                BannerAction::FromCard {
                    event_id: 1,
                    snooze: false,
                },
            ),
        ] {
            let mut state = AlertBannerState::default();
            let market = MarketContext {
                change_percent: Some(-1.2),
                trail: Vec::new(),
            };
            assert!(state.show_price(
                &event(1),
                market,
                &AlertNotificationSettings::default(),
                100
            ));
            let mut asked = None;
            let mut rig = Clicker::new(Vec2::new(500.0, 300.0));
            let mut body = |ui: &mut egui::Ui| {
                if let Some(action) = show(ui.ctx(), &mut state, 200) {
                    asked = Some(action);
                }
            };
            rig.frame(vec![], &mut body);
            rig.frame(vec![], &mut body);
            let words = rig.words();
            for said in [
                "BTC",
                "Bitcoin",
                "Crossed above $70,000.00",
                "$70,050.00",
                "-1.20%",
            ] {
                assert!(words.iter().any(|word| word == said), "{said} in {words:?}");
            }
            rig.click_text(link, &mut body);
            assert_eq!(asked, Some(expected));
            assert!(state.is_empty(), "the card leaves with the click");
        }
    }

    #[test]
    fn the_pointer_on_the_card_keeps_it_up() {
        let mut state = AlertBannerState::default();
        let settings = AlertNotificationSettings::default();
        state.show_price(&event(1), MarketContext::default(), &settings, 0);
        let mut rig = Clicker::new(Vec2::new(500.0, 300.0));
        rig.frame(vec![], &mut |ui| _ = show(ui.ctx(), &mut state, 1_000));
        let over = vec![egui::Event::PointerMoved(egui::pos2(60.0, 240.0))];
        rig.frame(over, &mut |ui| _ = show(ui.ctx(), &mut state, 5_000));
        rig.frame(vec![], &mut |ui| _ = show(ui.ctx(), &mut state, 5_500));
        rig.frame(vec![], &mut |ui| _ = show(ui.ctx(), &mut state, 9_000));
        assert!(!state.is_empty());
        rig.frame(vec![egui::Event::PointerGone], &mut |ui| {
            _ = show(ui.ctx(), &mut state, 9_100);
        });
        rig.frame(vec![], &mut |ui| _ = show(ui.ctx(), &mut state, 15_200));
        assert!(state.is_empty());
    }

    #[test]
    #[ignore = "writes images for a person to look at"]
    fn gallery_of_the_alert_cards() {
        let _restore = theme::RestoreDefaultTheme;
        let settings = AlertNotificationSettings::default();
        for light in [false, true] {
            let theme = if light { "light" } else { "dark" };
            for name in ["rising", "falling", "no-trail", "note"] {
                let mut screen = Screen::new(Vec2::new(420.0, 300.0));
                let mut state = AlertBannerState::default();
                let mut fired = event(1);
                fired.timestamp_ms = 1_798_468_200_000;
                let now = fired.timestamp_ms;
                fired.delivery.crossed_at_ms = Some(now - 180_000);
                if name == "falling" {
                    fired.delivery.note = "Review the overnight low".into();
                    fired.delivery.crossed_by_ms = Some(now - 120_001);
                }
                let sign = if name == "falling" { -1.0 } else { 1.0 };
                fired.observed_value = 70_000.0 + sign * 50.0;
                let trail = [
                    -300.0, -240.0, -280.0, -160.0, -200.0, -90.0, -110.0, 20.0, 50.0,
                ];
                let market = MarketContext {
                    change_percent: Some(sign * 1.2),
                    trail: if name == "no-trail" {
                        Vec::new()
                    } else {
                        trail.iter().map(|by| 70_000.0 + sign * by).collect()
                    },
                };
                if name == "note" {
                    state.show_script(
                        1,
                        "Trend · BTCUSDT 1h",
                        "Fast average crossed the slow",
                        now,
                    );
                } else {
                    state.show_price(&fired, market, &settings, now);
                }
                let mut output = None;
                for _ in 0..3 {
                    output = Some(screen.run(vec![], |ui| {
                        ui.ctx().set_theme(if light {
                            egui::Theme::Light
                        } else {
                            egui::Theme::Dark
                        });
                        theme::sync(ui.ctx());
                        egui::CentralPanel::default().show(ui, |ui| {
                            show(ui.ctx(), &mut state, now);
                        });
                    }));
                }
                screen.save(&format!("alert-card-{name}-{theme}"), output.unwrap());
            }
        }
    }

    #[test]
    fn banners_leave_after_six_seconds() {
        let mut state = AlertBannerState::default();
        state.show_price(
            &event(1),
            MarketContext::default(),
            &AlertNotificationSettings::default(),
            1_000,
        );
        state.expire(6_999);
        assert!(state.price().is_some());
        state.expire(7_000);
        assert!(state.price().is_none());
        assert!(state.is_empty());
    }

    #[test]
    fn a_burst_keeps_every_unpainted_card_and_restarts_the_clock() {
        let settings = AlertNotificationSettings::default();
        let mut state = AlertBannerState::default();
        state.show_price(&event(1), MarketContext::default(), &settings, 0);
        state.show_price(&event(2), MarketContext::default(), &settings, 5_000);
        state.expire(6_500);
        assert_eq!(
            state.price().unwrap().id,
            2,
            "the first one's deadline does not dismiss the second"
        );
        state.expire(11_000);
        assert_eq!(state.price().unwrap().id, 1);
        state.expire(17_000);
        assert!(state.price().is_none());
    }

    fn act_on_a_card_during_a_burst(keyboard: bool) {
        let _restore = theme::RestoreDefaultTheme;
        let settings = AlertNotificationSettings::default();
        let state = SharedAlertBanner::default();
        assert!(state.show_price(&event(1), MarketContext::default(), &settings, 0));
        let mut rig = Clicker::new(Vec2::new(500.0, 300.0));
        let now = std::cell::Cell::new(1_000);
        let mut asked = None;
        let mut paint = |ui: &mut egui::Ui| {
            if let Some(action) = state.show(ui.ctx(), now.get()) {
                asked = Some(action);
            }
        };
        rig.frame(vec![], &mut paint);
        rig.frame(vec![], &mut paint);
        let target = rig.rects_of("Turn off")[0].center();
        now.set(5_000);
        if keyboard {
            let ctx = rig.context();
            let on_action = || {
                ctx.memory(|m| m.focused())
                    .and_then(|id| ctx.read_response(id))
                    .is_some_and(|r| r.rect.contains(target))
            };
            for _ in 0..12 {
                if on_action() {
                    break;
                }
                rig.press_key(egui::Key::Tab, &mut paint);
            }
            assert!(on_action(), "Tab must reach Turn off");
        } else {
            rig.frame(vec![egui::Event::PointerMoved(target)], &mut paint);
        }
        now.set(5_500);
        rig.frame(vec![], &mut paint);
        let mut next = event(2);
        next.timestamp_ms = 5_600;
        assert!(state.show_price(&next, MarketContext::default(), &settings, 5_600));
        // Still on the first card, past its original six-second deadline.
        now.set(7_000);
        rig.frame(vec![], &mut paint);
        if keyboard {
            rig.press_key(egui::Key::Enter, &mut paint);
        } else {
            rig.click_at(target, &mut paint);
        }
        assert_eq!(
            asked,
            Some(BannerAction::FromCard {
                event_id: 1,
                snooze: false,
            }),
            "a second arrival must not retarget Turn off"
        );
        assert_eq!(lock(&state.0).price().unwrap().id, 2);
    }

    #[test]
    fn a_burst_preserves_the_hovered_card_action() {
        act_on_a_card_during_a_burst(false);
    }

    #[test]
    fn a_burst_preserves_the_keyboard_focused_card_action() {
        act_on_a_card_during_a_burst(true);
    }

    #[test]
    fn switched_off_banners_never_show() {
        let off = AlertNotificationSettings {
            in_app_banners_enabled: false,
            ..Default::default()
        };
        let master = AlertNotificationSettings {
            delivery_enabled: false,
            ..Default::default()
        };
        let mut state = AlertBannerState::default();
        for settings in [&off, &master] {
            assert!(!state.show_price(&event(1), MarketContext::default(), settings, 0));
        }
        assert!(state.is_empty());
        // macOS notifications being off does not hide the in-app banner.
        let no_macos = AlertNotificationSettings {
            macos_notifications_enabled: false,
            ..Default::default()
        };
        assert!(state.show_price(&event(1), MarketContext::default(), &no_macos, 0));
    }

    #[test]
    fn a_shared_banner_is_painted_by_every_window() {
        // Each window is its own egui viewport, with its own context here; a banner drawn only
        // into the app's root viewport (hidden) is never seen.
        let banner = SharedAlertBanner::default();
        let windows: Vec<egui::Context> = (0..2).map(|_| egui::Context::default()).collect();
        let painted = |ctx: &egui::Context, now: i64| {
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                banner.show(ui.ctx(), now);
            });
            output.textures_delta.clear();
            !output.shapes.is_empty()
        };
        assert!(windows.iter().all(|ctx| !painted(ctx, 1_000)));
        assert!(banner.show_price(
            &event(1),
            MarketContext::default(),
            &AlertNotificationSettings::default(),
            1_000
        ));
        assert!(
            windows.iter().all(|ctx| painted(ctx, 1_500)),
            "every window paints the one banner"
        );
        assert!(
            windows
                .iter()
                .all(|ctx| !painted(ctx, 1_000 + AUTO_DISMISS_MS)),
            "and every window drops it when it expires"
        );
        assert!(banner.is_empty());
    }

    #[test]
    fn the_next_expiry_drives_the_repaint() {
        let settings = AlertNotificationSettings::default();
        let mut state = AlertBannerState::default();
        assert_eq!(state.next_expiry_in(0), None);
        state.show_price(&event(1), MarketContext::default(), &settings, 1_000);
        assert_eq!(state.next_expiry_in(2_000), Some(5_000));
        assert_eq!(state.next_expiry_in(6_500), Some(500));
        assert_eq!(state.next_expiry_in(9_500), Some(0), "never negative");
    }
}
