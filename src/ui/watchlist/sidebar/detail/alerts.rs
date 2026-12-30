//! The rule, its distance and the two buttons each have a separate cell.
//! Distances use a verified trade converted to the rule's unit.
use super::*;
use crate::model::alert::{AlertCondition, AlertState, FxRates, PriceAlert};
use crate::ui::alert::center;

fn description(alert: &PriceAlert) -> String {
    let target = alert
        .condition
        .target()
        .map(|p| alert.format_price(p))
        .unwrap_or_default();
    match alert.condition {
        AlertCondition::CrossesAbove { .. } => tr!("Crosses above {price}", price = target),
        AlertCondition::CrossesBelow { .. } => tr!("Crosses below {price}", price = target),
        AlertCondition::Crosses { .. } => tr!("Crosses {price}", price = target),
        _ => center::condition_chip(&alert.condition).1,
    }
}

fn current(
    alert: &PriceAlert,
    id: &InstrumentId,
    q: Option<&quote::WatchlistQuote>,
    rates: Option<&FxRates>,
    now: i64,
) -> Option<f64> {
    let q = q?;
    if alert.asset.key() != id.key()
        || q.waiting_for_line
        || id.source.data_delay(&id.symbol).is_some()
        || !q.verified_live(id.source, now)
    {
        return None;
    }
    let rate = if alert.unit.needs_rates() {
        alert.unit.rate(&alert.asset, rates?)?
    } else {
        1.
    };
    let price = q.last? * rate;
    price.is_finite().then_some(price)
}

pub(super) fn show(ui: &mut Ui, card: &Card<'_>, actions: &mut Vec<WatchlistAction>) {
    let reading = &card.reading;
    let now = crate::clock::now_ms();
    for alert in reading.alerts() {
        ui.push_id(alert.id, |ui| {
            let live = current(
                alert,
                card.id(),
                reading.quote,
                reading.input.extra.rates,
                now,
            );
            let description = description(alert);
            let (status, _, hint) = center::status(alert, live.is_some());
            let away =
                center::secondary_text(alert, None, live, now).unwrap_or_else(|| status.to_owned());
            let target = alert
                .condition
                .target()
                .map(|price| alert.format_price(price))
                .unwrap_or_default();
            let label = format!(
                "{}  {description}  {away}\n{target}  {hint}\n{}",
                card.symbol(),
                alert.note
            );
            let row = rule(ui, &card.symbol(), &description, &away, &label);
            let supported =
                alert.state != AlertState::Unsupported && alert.condition.target().is_some();
            let active = alert.state == AlertState::Active;
            if supported
                && icon(
                    ui,
                    "toggle",
                    row.pause,
                    if active {
                        Icon::PauseFill
                    } else {
                        Icon::PlayFill
                    },
                    center::toggle_title(alert.state),
                    false,
                )
                .clicked()
            {
                actions.push(WatchlistAction::SetAlertState {
                    id: alert.id,
                    state: if active {
                        AlertState::Paused
                    } else {
                        AlertState::Active
                    },
                });
            }
            let menu = icon(ui, "menu", row.options, Icon::Ellipsis, tr!("More"), false);
            let mut labels = vec![tr!("Alerts")];
            if supported {
                labels.push(tr!("Edit alert"));
            }
            kit::fitted_menu(ui, &menu, egui::RectAlign::BOTTOM_END, &labels, |ui| {
                if supported && kit::menu_item(ui, Icon::Pencil, tr!("Edit alert"), true, false) {
                    actions.push(WatchlistAction::EditAlert(alert.id));
                    ui.close();
                }
                if kit::menu_item(ui, Icon::Bell, tr!("Alerts"), true, false) {
                    actions.push(WatchlistAction::OpenAlerts);
                    ui.close();
                }
            });
        });
    }
    if reading.alerts().is_empty() && card.can_alert() {
        let r = band(ui, 24.);
        if link(ui, r, tr!("Create Price Alert…")) {
            actions.push(WatchlistAction::CreateAlert(reading.item.clone()));
        }
    }
}

struct Controls {
    pause: Rect,
    options: Rect,
}

fn rule(ui: &mut Ui, symbol: &str, description: &str, away: &str, hint: &str) -> Controls {
    let width = ui.available_width() - PAD * 2.;
    let compact = width < 251.;
    let side = if compact { 19. } else { 23. };
    let size = if compact { 10.5 } else { 11.5 };
    let ink = theme::text_primary();
    let quiet = theme::text_secondary();
    let room = (width - 2. * side - 3.).max(1.);
    let ticker = kit::galley(ui, symbol, size, kit::MEDIUM, ink, (room * 0.25).min(68.));
    let available = (room - ticker.size().x - 5.).max(1.);
    let sentence = kit::galley_rows(ui, description, size, kit::REGULAR, ink, available, 3);
    let distance = kit::galley_rows(ui, away, 10.5, kit::REGULAR, quiet, available, 2);
    // Keep a rule and its actions together. When the full sentence and the
    // distance cannot share the line, put the distance under the sentence.
    let wrap = sentence.size().x + 5. + distance.size().x > available;
    let height = if wrap {
        sentence.size().y + 2. + distance.size().y
    } else {
        sentence.size().y.max(distance.size().y)
    };
    let r = band(ui, (height + 9.).max(29.));
    let options = slot(r, 0, side);
    let pause = slot(r, 1, side);
    let content = r.with_max_x(pause.left() - 3.);
    let painter = ui.painter_at(content);
    let x = r.left() + ticker.size().x + 5.;
    let y = r.center().y - height / 2.;
    let center = |height| r.center().y - height / 2.;
    painter.galley(
        pos2(r.left(), if wrap { y } else { center(ticker.size().y) }),
        ticker,
        ink,
    );
    let at = if wrap {
        pos2(x, y + sentence.size().y + 2.)
    } else {
        pos2(
            content.right() - distance.size().x,
            center(distance.size().y),
        )
    };
    painter.galley(
        pos2(x, if wrap { y } else { center(sentence.size().y) }),
        sentence,
        ink,
    );
    painter.galley(at, distance, quiet);
    accessibility::label(
        ui.interact(content, ui.scope_id().with("rule"), Sense::hover()),
        hint,
    )
    .on_hover_text(hint);
    Controls { pause, options }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::alert::{AlertAsset, AlertCurrency, PriceUnit};
    use local_charts_market_core::DataSource;
    #[test]
    fn distances_reject_stale_waiting_mismatched_and_unconverted_marks() {
        let id = InstrumentId::new(DataSource::Alpaca, "AAPL");
        let asset = AlertAsset::new(id.clone(), "AAPL", "Apple");
        let mut alert = PriceAlert::new(asset, AlertCondition::CrossesAbove { target: 110. }, 100);
        let mut quote = quote::WatchlistQuote {
            last: Some(100.),
            freshness: quote::Freshness::Live,
            timestamp_ms: Some(100),
            ..Default::default()
        };
        let now = 200;
        assert_eq!(current(&alert, &id, Some(&quote), None, now), Some(100.));
        assert!(current(&alert, &id, Some(&quote), None, now + 86_400_000).is_none());
        assert!(
            current(
                &alert,
                &InstrumentId::new(DataSource::Alpaca, "TSLA"),
                Some(&quote),
                None,
                now
            )
            .is_none()
        );
        quote.waiting_for_line = true;
        assert!(current(&alert, &id, Some(&quote), None, now).is_none());
        quote.waiting_for_line = false;
        alert.unit = PriceUnit::Converted(AlertCurrency::Eur);
        assert!(current(&alert, &id, Some(&quote), None, now).is_none());
        assert_eq!(
            current(
                &alert,
                &id,
                Some(&quote),
                Some(&FxRates::from([(AlertCurrency::Eur, 0.9)])),
                now
            ),
            Some(90.)
        );
    }
}
