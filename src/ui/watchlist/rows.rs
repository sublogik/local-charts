//! The rows of the watchlist panel: column header, symbol rows, section headings and
//! the empty-section placeholder. Each is painted by hand so the left and right edges
//! line up exactly (see `watchlist_style`), and each returns the `Response` the
//! sidebar uses for clicks, drags and menus.

use super::{
    appearance::{Column, Field, ListStyle},
    grid::Grid,
    sidebar::WatchlistSidebarInput,
    values::Reading,
};
use crate::i18n::{tr, tr_n};
use crate::model::PriceFormat;
use crate::model::watchlist;
use crate::model::watchlist::quote::{Direction, Freshness, WatchlistQuote};
use crate::model::watchlist::{
    WatchlistColumn, WatchlistInstrument, WatchlistSection, WatchlistSortKey,
    WatchlistSymbolDisplay,
};
#[cfg(test)]
use crate::model::watchlist::{WatchlistDisplaySettings, layout::Flags};
use crate::ui::accessibility;
use crate::ui::icons::{self, Icon};
use crate::ui::kit::{self, size, sparkline};
use crate::ui::theme;
use crate::ui::watchlist::style::{self, LEADING_INSET, TRAILING_INSET};
use eframe::egui::{self, Align2, Color32, FontId, Pos2, Rect, Response, Sense, Stroke, Vec2};
use local_charts_market_core::DataSource;
use local_charts_market_core::market::option::OptionContract;
#[cfg(test)]
use local_charts_market_core::market::quote::ExtendedQuote;
use local_charts_market_core::market::quote::ExtendedSession;
use local_charts_market_core::market::trend::Trend;
use std::borrow::Cow;

const DIVIDER_ALPHA: u8 = 12;
const EXTENDED_ICON: f32 = 10.0;
const ICON_HOVER_SLACK: f32 = 3.0;

/// The asset whose artwork to look up, matching what a chart card uses.
pub fn icon_base_symbol(item: &WatchlistInstrument) -> String {
    let symbol = &item.instrument.symbol;
    match item.instrument.source {
        source @ (DataSource::Binance
        | DataSource::Bybit
        | DataSource::Bitget
        | DataSource::Mexc
        | DataSource::Bitstamp) => source.base_asset(symbol),
        DataSource::Coinbase
        | DataSource::Okx
        | DataSource::KuCoin
        | DataSource::BingX
        | DataSource::Bitvavo
        | DataSource::Bitpanda
        | DataSource::Robinhood => symbol.split('-').next().unwrap_or(symbol).to_uppercase(),
        DataSource::Kraken => symbol.split('/').next().unwrap_or(symbol).to_uppercase(),
        DataSource::Gate | DataSource::Oanda => {
            symbol.split('_').next().unwrap_or(symbol).to_uppercase()
        }
        source @ (DataSource::Tiingo
        | DataSource::TwelveData
        | DataSource::DxFeed
        | DataSource::Biquote
        | DataSource::MetaTrader
        | DataSource::Deriv) => source.base_asset(symbol),
        source @ DataSource::Hyperliquid if !source.is_opaque(symbol) => source.base_asset(symbol),
        DataSource::CoinGecko | DataSource::DexScreener | DataSource::Hyperliquid => item
            .label
            .split('/')
            .next()
            .unwrap_or(&item.label)
            .to_uppercase(),
        DataSource::Polymarket | DataSource::Kalshi => item
            .display_name
            .clone()
            .unwrap_or_else(|| item.name.clone()),
        DataSource::Alpaca
        | DataSource::Yahoo
        | DataSource::Ibkr
        | DataSource::Schwab
        | DataSource::Massive
        | DataSource::CryptoCap
        | DataSource::Custom => symbol.to_uppercase(),
        source @ (DataSource::Vci | DataSource::Moex) => source.display_symbol(symbol),
        DataSource::CoinMarketCap => "CMC".to_owned(),
        source @ DataSource::Formula => source.display_symbol(symbol),
    }
}

/// The contract an option's row is of.
pub(super) fn contract(item: &WatchlistInstrument) -> Option<OptionContract> {
    item.card
        .is_none()
        .then(|| item.instrument.source.option(&item.instrument.symbol))
        .flatten()
}

/// The ticker symbol for a row in `WatchlistSymbolDisplay::Ticker` mode, resolved from provider
/// metadata rather than trusting `item.label` blindly (which may hold a `"ticker — name"` search
/// label or a CoinGecko coin id from text import or the chart star).
fn ticker_title_with<'a>(
    item: &'a WatchlistInstrument,
    coin_symbol: impl FnOnce(&str) -> Option<String>,
) -> Cow<'a, str> {
    let source = item.instrument.source;
    let symbol = &item.instrument.symbol;
    match source {
        DataSource::CoinGecko => {
            if !item.label.is_empty() && !item.label.eq_ignore_ascii_case(symbol) {
                Cow::Borrowed(&item.label)
            } else if let Some(ticker) = coin_symbol(symbol) {
                Cow::Owned(ticker)
            } else if !item.label.is_empty() {
                Cow::Borrowed(&item.label)
            } else {
                Cow::Owned(source.display_symbol(symbol))
            }
        }
        DataSource::DexScreener => opaque_label(item),
        DataSource::Hyperliquid if source.is_opaque(symbol) => opaque_label(item),
        _ => Cow::Owned(source.display_symbol(symbol)),
    }
}

fn opaque_label(item: &WatchlistInstrument) -> Cow<'_, str> {
    let label = item
        .label
        .split_once(" — ")
        .map_or(item.label.as_str(), |(ticker, _)| ticker)
        .trim();
    if !label.is_empty() {
        Cow::Borrowed(label)
    } else {
        Cow::Owned(
            item.instrument
                .source
                .display_symbol(&item.instrument.symbol),
        )
    }
}

/// The name a row leads with. A narrow row cuts a contract's full name before its strike, so an
/// option's row leads with strike and right, and its stock and date open the line below. When the
/// list is set to show ticker symbols only, markets with a ticker lead with it instead of the
/// company or asset name.
fn title_with<'a>(
    item: &'a WatchlistInstrument,
    display: WatchlistSymbolDisplay,
    coin_symbol: impl FnOnce(&str) -> Option<String>,
) -> Cow<'a, str> {
    if let Some(contract) = contract(item) {
        return Cow::Owned(contract.strike_name());
    }
    if display == WatchlistSymbolDisplay::Ticker
        && item.card.is_none()
        && !item.instrument.source.is_prediction_market()
        && item.instrument.source != DataSource::CoinMarketCap
    {
        return ticker_title_with(item, coin_symbol);
    }
    Cow::Borrowed(item.shown_name())
}

pub(super) fn title(item: &WatchlistInstrument, display: WatchlistSymbolDisplay) -> Cow<'_, str> {
    title_with(
        item,
        display,
        crate::service::discovery::coin_index::cached_symbol_for_id,
    )
}

/// The line under the name: the provider ("Binance"). Where the short label says
/// something the name does not (a stock's ticker beside its company name) it
/// comes first: "AAPL · Alpaca (IEX)". When the row already leads with the ticker,
/// only the provider is shown.
pub fn subtitle(item: &WatchlistInstrument, display: WatchlistSymbolDisplay) -> String {
    // A portfolio card's label is the portfolio it covers; there is no provider to name.
    if item.card.is_some() {
        return item.label.clone();
    }
    let source = item.instrument.source.name_beside(&item.instrument.symbol);
    if let Some(contract) = contract(item) {
        let expiry = contract.expiry_text();
        return format!("{} {expiry} · {source}", contract.root);
    }
    // A prediction market's label is the provider's opaque token (rows saved before it was
    // dropped still carry it), so only the provider names the row.
    if display == WatchlistSymbolDisplay::Ticker
        || item.instrument.source.is_prediction_market()
        || item.label.is_empty()
        || item.label.eq_ignore_ascii_case(item.shown_name())
    {
        source.to_owned()
    } else {
        format!("{} · {source}", item.label)
    }
}

fn direction_color(direction: Direction, flat: Color32) -> Color32 {
    match direction {
        Direction::Up => theme::up(),
        Direction::Down => theme::down(),
        Direction::Flat => flat,
    }
}

// MARK: Symbol row

pub(super) struct RowStyle<'a> {
    pub list: &'a ListStyle,
    pub grid: &'a Grid,
    pub input: &'a WatchlistSidebarInput<'a>,
    pub pages: bool,
    pub sort: WatchlistSortKey,
    pub selected: bool,
    pub dragged: bool,
    pub divider: bool,
}

fn draw_cell(
    ui: &egui::Ui,
    rect: Rect,
    s: &str,
    left: bool,
    color: Color32,
    font: f32,
    weight: f32,
) -> Rect {
    let natural = kit::digits(ui, s, font, weight, color, f32::INFINITY);
    let words = if natural.size().x <= rect.width() {
        natural
    } else {
        let smaller = (font * rect.width() / natural.size().x).max(9.0);
        kit::digits(ui, s, smaller, weight, color, rect.width())
    };
    let anchor = if left {
        Align2::LEFT_CENTER
    } else {
        Align2::RIGHT_CENTER
    };
    let at = anchor.align_size_within_rect(words.size(), rect);
    ui.painter_at(rect).galley(at.min, words, color);
    at
}

fn value_color(c: Column, n: Option<f64>, q: Option<&WatchlistQuote>, normal: Color32) -> Color32 {
    if !c.color || n.is_none() {
        return normal;
    }
    match c.field {
        Field::Basic(WatchlistColumn::Status) => status_color(q),
        Field::Basic(WatchlistColumn::Last)
        | Field::Bid
        | Field::Ask
        | Field::Previous
        | Field::Open
        | Field::High
        | Field::Low
        | Field::YearLow
        | Field::YearHigh => direction_color(watchlist::quote::direction(q), normal),
        _ if n.is_some_and(|v| v < 0.0) => theme::down(),
        _ if n.is_some_and(|v| v > 0.0) => theme::up(),
        _ => normal,
    }
}

pub(super) fn status_color(q: Option<&WatchlistQuote>) -> Color32 {
    match q {
        Some(q) if q.waiting_for_line => theme::text_secondary(),
        Some(q) if delayed(q) => kit::Tone::Warning.text(),
        Some(q) if q.freshness == Freshness::Live => theme::up(),
        _ => theme::text_secondary(),
    }
}

/// A quote can age while waiting for a line, including a quote that was
/// delayed when it arrived. Its age and its source are independent.
pub(super) fn delayed(q: &WatchlistQuote) -> bool {
    q.delayed
        || q.freshness == Freshness::Delayed
        || (q.freshness == Freshness::Stale && q.last_said == Some(Freshness::Delayed))
}

pub(super) fn is_live(quote: Option<&WatchlistQuote>, published_late: bool) -> bool {
    !published_late
        && quote.is_some_and(|q| {
            q.freshness == Freshness::Live
                && !delayed(q)
                && !q.waiting_for_line
                && q.shown().last.is_some()
        })
}

pub(super) fn status_word(q: Option<&WatchlistQuote>, published_late: bool) -> Cow<'static, str> {
    let Some(q) = q else {
        return tr!("Waiting for a quote").into();
    };
    let late = published_late || delayed(q);
    let waiting = q.waiting_for_line;
    let price = q.shown().last.is_some();
    let age = match q.freshness {
        Freshness::Stale if price => Some(tr!("Saved")),
        Freshness::Stale | Freshness::Frozen | Freshness::Unverified => Some(q.freshness.label()),
        Freshness::Live if late => None,
        Freshness::Delayed => None,
        _ if waiting => None,
        _ => Some(q.freshness.label()),
    };
    let mut words = [
        age,
        (late
            && (price || !waiting && matches!(q.freshness, Freshness::Live | Freshness::Delayed)))
        .then(|| Freshness::Delayed.label()),
        waiting.then(|| tr!("Waiting for a line")),
    ]
    .into_iter()
    .flatten();
    let mut label = Cow::Borrowed(words.next().unwrap_or_else(|| q.freshness.label()));
    for word in words {
        label.to_mut().push_str(" · ");
        label.to_mut().push_str(word);
    }
    label
}

pub(super) fn action_rect(rect: Rect, list: &ListStyle) -> Rect {
    let slot = list.identity.slot();
    Rect::from_center_size(
        rect.left_center() + Vec2::new(LEADING_INSET + slot / 2., 0.),
        Vec2::splat(slot),
    )
}

pub(super) fn action_icon(ui: &egui::Ui, rect: Rect) {
    icons::paint(
        ui.painter(),
        Rect::from_center_size(rect.center(), Vec2::splat(13.0)),
        Icon::Ellipsis,
        theme::text_secondary(),
    );
}

pub(super) fn instrument_row(
    ui: &mut egui::Ui,
    item: &WatchlistInstrument,
    row: &RowStyle,
) -> Response {
    use super::appearance::Field::Basic;
    let id = &item.instrument;
    let height = row.list.height();
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), height),
        Sense::click_and_drag(),
    );
    // Register a hidden row for focus and assistive technology without reading prices.
    let visible = ui.is_rect_visible(rect);
    if !visible && !kit::scroll::reads_screen(ui) {
        return response;
    }
    let details = if item.card.is_some() || id.source.is_prediction_market() {
        subtitle(item, row.list.identity.lead)
    } else {
        format!("{}:{}", id.source.watchlist_slug(), id.symbol)
    };
    let response = accessibility::label(response, format!("{} {details}", item.shown_name()));
    if !visible {
        return response;
    }
    let quote = item.card.is_none().then(|| (row.input.quote)(id)).flatten();
    let quote = quote.as_ref();
    let reading = Reading::new(row.input, item, quote);
    let painter = ui.painter_at(rect);
    let late = id
        .source
        .data_delay(&id.symbol)
        .filter(|_| item.card.is_none());
    let delayed = late.is_some() || quote.is_some_and(delayed);
    let dimmed = quote.is_some_and(|q| q.last.is_some() && !q.freshness.is_current());
    let stamped = item.card.is_none()
        && (row.pages
            || delayed
            || quote.is_none()
            || quote.is_some_and(|q| {
                q.waiting_for_line
                    || matches!(
                        q.freshness,
                        Freshness::Stale | Freshness::Frozen | Freshness::Unverified
                    )
                    || q.last.is_none()
            }));
    let alpha = if row.dragged {
        0.45
    } else if dimmed {
        0.76
    } else {
        1.0
    };
    if row.selected {
        painter.rect_filled(rect, 0.0, theme::surface_selected());
        painter.vline(
            rect.left() + 1.5,
            rect.y_range().shrink(2.0),
            Stroke::new(2.0, theme::text_primary()),
        );
    } else if response.hovered() && !row.dragged {
        painter.rect_filled(rect, 0.0, theme::ink(10));
    } else if row.divider && row.list.separators {
        painter.hline(
            rect.x_range(),
            rect.top(),
            Stroke::new(1.0, theme::ink(DIVIDER_ALPHA)),
        );
    }
    if row.list.identity.flag
        && let Some(flag) = row.input.flags.get(&reading.key)
    {
        style::paint_flag(&painter, rect.left(), rect.center().y, *flag);
    }
    let extended = quote.and_then(|q| q.extended);
    let format = PriceFormat::quoted(id.source, &id.symbol);
    let shows = |key| row.grid.contains(Basic(key));
    let two = row.list.identity.subtitle;
    let second = two && shows(WatchlistColumn::Last) && (!stamped || height >= 42.0);
    let mut body = rect;
    if stamped {
        body.max.y -= 12.0;
    }
    let weak = theme::text_secondary().gamma_multiply(alpha);
    let symbol = row.grid.symbol(rect);
    let identity = row.list.identity;
    if identity.logo {
        let logo = Rect::from_center_size(
            Pos2::new(symbol.left() + identity.slot() / 2., rect.center().y),
            Vec2::splat(f32::from(identity.logo_size)),
        );
        paint_logo(ui, &painter, logo, item, alpha);
    }
    let name_left = symbol.left() + identity.slot() + 4.;
    let snapshot = if item.card.is_none()
        && (identity.dividend
            || identity.earnings
            || (identity.shows(WatchlistSymbolDisplay::CompanyName) && item.is_named_by_ticker()))
    {
        row.input.extra.known.and_then(|peek| peek(id))
    } else {
        None
    };
    let company = snapshot.as_ref().map(|snapshot| super::company::Company {
        snapshot,
        today: row.input.today,
        expected: None,
        price: None,
    });
    identity.paint(
        ui,
        symbol.with_min_x(name_left).with_max_y(body.bottom()),
        &reading,
        company.as_ref(),
        super::identity::Place::Row {
            live: is_live(quote, late.is_some()),
        },
        alpha,
    );

    let mut mark = None;
    let mut hover_value = None;
    let mut warning = None;
    let ext = extended.filter(|_| second).map(|ext| {
        (
            ext.session,
            watchlist::quote::extended_text(&ext, Some(id.source), format),
        )
    });
    for cell in &row.grid.cells {
        let col = cell.column;
        let slot = cell.rect(body);
        if col.field == Field::Trend {
            if item.card.is_none() {
                let trend = reading.trend(col.days);
                let plot = slot.shrink2(Vec2::new(1.0, if stamped { 2.0 } else { 5.0 }));
                if col.color {
                    sparkline::paint_trail(&painter, plot, trend.as_deref());
                } else if let Some(Trend::Ready(values)) = trend.as_deref() {
                    painter.add(egui::Shape::line(
                        sparkline::points(values, plot),
                        Stroke::new(1.0, weak),
                    ));
                }
            }
            continue;
        }
        let mut main = slot;
        let mut foot = slot;
        let extra = match col.field {
            Field::Position | Field::Profit if two && !stamped => reading
                .position()
                .and_then(|p| p.label())
                .map(|label| (label.to_owned(), weak)),
            Basic(WatchlistColumn::Last) if second => {
                if let Some((_, text)) = &ext {
                    Some((text.price.clone(), weak))
                } else if !shows(WatchlistColumn::Change) && item.card.is_none() {
                    Some((
                        watchlist::quote::change_text(quote, Some(id.source), format),
                        direction_color(watchlist::quote::direction(quote), weak),
                    ))
                } else {
                    None
                }
            }
            Basic(WatchlistColumn::Change | WatchlistColumn::ChangePercent)
                if !shows(WatchlistColumn::ExtendedHours) =>
            {
                ext.as_ref().map(|(_, text)| {
                    (
                        if col.percent {
                            text.percent.clone()
                        } else {
                            text.change.clone()
                        },
                        if col.color {
                            direction_color(text.direction, weak)
                        } else {
                            weak
                        },
                    )
                })
            }
            _ => None,
        };
        if extra.is_some() {
            main.max.y = slot.center().y;
            foot.min.y = slot.center().y;
        }
        let (mut text, n) = reading.text(col);
        let mut color = value_color(
            col,
            n,
            quote,
            if matches!(
                col.field,
                Basic(WatchlistColumn::Exchange | WatchlistColumn::Volume)
            ) {
                theme::text_secondary()
            } else {
                theme::text_primary()
            },
        )
        .gamma_multiply(alpha);
        if col.field == Basic(WatchlistColumn::Last)
            && quote.is_some_and(|q| q.last.is_none() && q.note.is_some())
        {
            warning = quote.and_then(|q| q.note.clone());
            text = "⚠".into();
            color = kit::Tone::Warning.text();
        }
        if col.field == Basic(WatchlistColumn::Status) && item.card.is_none() {
            text = status_word(quote, late.is_some()).into_owned();
            if delayed && col.color {
                color = kit::Tone::Warning.text();
            }
        }
        let weight = if col.field == Basic(WatchlistColumn::ChangePercent) {
            kit::SEMIBOLD
        } else {
            kit::REGULAR
        };
        if row.list.shade_change
            && col.color
            && matches!(
                col.field,
                Basic(WatchlistColumn::Change | WatchlistColumn::ChangePercent)
                    | Field::PeriodChange
            )
            && n.is_some_and(|v| v.is_finite() && v != 0.)
        {
            painter.rect_filled(
                main.shrink2(Vec2::new(0., 1.)),
                0.,
                theme::with_alpha(color, 0.12),
            );
        }
        let font = f32::from(identity.font_size).min((main.height() - 1.).max(10.));
        draw_cell(ui, main, &text, col.left, color, font, weight);
        if response.hover_pos().is_some_and(|p| slot.contains(p)) {
            hover_value = Some((col.field.title(), text));
        }
        if let Some((small, color)) = extra {
            if col.field == Basic(WatchlistColumn::Last)
                && let Some((session, text)) = &ext
            {
                let only_price = !shows(WatchlistColumn::ChangePercent)
                    && !shows(WatchlistColumn::Change)
                    && !shows(WatchlistColumn::ExtendedHours);
                if only_price {
                    let percent = draw_cell(
                        ui,
                        foot,
                        &text.percent,
                        false,
                        direction_color(text.direction, weak),
                        size::CAPTION,
                        kit::REGULAR,
                    );
                    foot.max.x = percent.left() - 3.0;
                }
                foot.min.x += EXTENDED_ICON + 2.0;
                let price = draw_cell(
                    ui,
                    foot,
                    &small,
                    col.left,
                    color,
                    size::SUBHEADLINE,
                    kit::REGULAR,
                );
                let icon = Rect::from_center_size(
                    Pos2::new(price.left() - 7.0, foot.center().y),
                    Vec2::splat(EXTENDED_ICON),
                );
                icons::paint(
                    &painter,
                    icon,
                    Icon::of_session(*session),
                    theme::extended_session(*session).gamma_multiply(alpha),
                );
                mark = Some((icon.expand(ICON_HOVER_SLACK), *session));
            } else {
                draw_cell(
                    ui,
                    foot,
                    &small,
                    col.left,
                    color,
                    size::SUBHEADLINE,
                    kit::REGULAR,
                );
            }
        }
    }
    // Formatting a market clock and the relative age is only necessary
    // for a shown stamp or an open tooltip.
    let status = || status_text(quote, row.sort, crate::clock::now_ms(), late.is_some());
    if stamped {
        let stamp = Rect::from_min_max(
            Pos2::new(name_left, body.bottom()),
            Pos2::new(rect.right() - TRAILING_INSET, rect.bottom()),
        );
        let color = if delayed {
            kit::Tone::Warning.text()
        } else {
            theme::text_secondary()
        };
        draw_cell(
            ui,
            stamp,
            &status(),
            true,
            color,
            size::CAPTION,
            kit::REGULAR,
        );
    }
    let on_mark = mark.is_some_and(|(rect, session)| {
        let words = crate::model::labels::extended_session(session);
        let icon = ui.interact(rect, response.id.with("session-icon"), Sense::hover());
        accessibility::label_as(icon, egui::accesskit::Role::Image, words)
            .on_hover_text(words)
            .contains_pointer()
    });
    if on_mark {
        return response;
    }
    response.on_hover_ui(|ui| {
        ui.label(item.shown_name());
        ui.label(details);
        if item.card.is_some() {
            return;
        }
        if let Some(label) = reading.position().and_then(|p| p.label()) {
            ui.label(format!("{} · {label}", tr!("IBKR account")));
        }
        if let Some((name, text)) = hover_value {
            ui.label(format!("{name}   {text}"));
        }
        if let Some(message) = warning.or_else(|| quote.and_then(|q| q.note.clone())) {
            ui.label(message);
        }
        ui.label(status());
        if let Some(delay) = late {
            ui.label(crate::model::labels::data_delay(delay));
        }
        if let Some(e) = extended {
            let (_, pct) = e.change();
            let price = format.format(e.price);
            let percent = format!("{pct:+.2}%");
            ui.label(match e.session {
                ExtendedSession::Pre => tr!(
                    "Pre-market {price} ({percent})",
                    price = price,
                    percent = percent
                ),
                ExtendedSession::Post => tr!(
                    "Post-market {price} ({percent})",
                    price = price,
                    percent = percent
                ),
                ExtendedSession::Overnight => tr!(
                    "Overnight {price} ({percent})",
                    price = price,
                    percent = percent
                ),
            });
        }
        if let Some(basis) = quote.and_then(|q| q.change_basis) {
            ui.label(basis.label());
        }
    })
}

/// Never present the time an untimed broker quote arrived as a trade time.
#[cfg(test)]
fn page_status(quote: Option<&WatchlistQuote>, sort: WatchlistSortKey, now: i64) -> String {
    status_text(quote, sort, now, false)
}

pub(super) fn status_text(
    quote: Option<&WatchlistQuote>,
    sort: WatchlistSortKey,
    now: i64,
    late: bool,
) -> String {
    use crate::ui::kit::time_text::{clock_time_seconds, relative_time};
    let status = status_word(quote, late);
    let Some(q) = quote else {
        return status.into_owned();
    };
    let mut parts = vec![status.into_owned()];
    // Last and the regular change columns show the close during extended hours.
    let time = match q.extended {
        Some(extended) if sort == WatchlistSortKey::ExtendedHours => Some(extended.timestamp_ms),
        Some(extended) => Some(extended.regular_close_ms),
        None => q.timestamp_ms,
    };
    if let Some(time) = time {
        parts.push(clock_time_seconds(Some(time)));
        parts.push(relative_time(now, time));
    } else if let Some(delivery) = q.delivery {
        parts.push(tr!(
            "Received {time}",
            time = clock_time_seconds(Some(delivery.received_at_ms))
        ));
        parts.push(relative_time(now, delivery.received_at_ms));
    } else if q.shown().last.is_some() {
        parts.push(tr!("Quote time unknown").to_owned());
    }
    parts.join(" · ")
}

/// Use the same artwork and texture size as a visible row. The row is outside the clip.
pub(super) fn request_logo(ui: &egui::Ui, row: Rect, item: &WatchlistInstrument, list: &ListStyle) {
    if list.identity.logo && item.card.is_none() {
        let logo = Rect::from_min_size(row.min, Vec2::splat(f32::from(list.identity.logo_size)));
        paint_logo(ui, &ui.painter_at(row), logo, item, 1.0);
    }
}

/// The coin artwork, or a monogram while it resolves (or when there is none).
pub(super) fn paint_logo(
    ui: &egui::Ui,
    painter: &egui::Painter,
    logo: Rect,
    item: &WatchlistInstrument,
    alpha: f32,
) {
    if let Some(card) = &item.card {
        let painter = painter.clone();
        crate::ui::portfolio::cards::paint_badge(&painter, logo, card.kind);
        return;
    }
    let base = icon_base_symbol(item);
    let tint = Color32::WHITE.gamma_multiply(alpha);
    if let Some(url) = item.image_url.as_deref() {
        kit::round_image(ui, logo, url, tint);
        return;
    }
    // Offline sidebar tests use the normal monogram instead of requesting artwork.
    #[cfg(not(test))]
    if kit::cached_logo(
        ui,
        logo,
        item.instrument.source,
        &item.instrument.symbol,
        None,
        tint,
    ) {
        return;
    }
    painter.circle_filled(
        logo.center(),
        logo.width() / 2.0,
        theme::pick(Color32::from_gray(70), Color32::from_gray(222)).gamma_multiply(alpha),
    );
    painter.text(
        logo.center(),
        Align2::CENTER_CENTER,
        base.chars()
            .next()
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default(),
        FontId::proportional(11.0),
        theme::pick(Color32::from_gray(210), Color32::from_gray(90)).gamma_multiply(alpha),
    );
}

// MARK: Section row

#[derive(Clone, Copy, Default, Debug, PartialEq)]
pub(super) struct Breadth {
    pub up: usize,
    pub down: usize,
}

impl Breadth {
    pub fn observe(&mut self, quote: Option<&WatchlistQuote>) {
        let Some(q) = quote else { return };
        if q.waiting_for_line || !q.freshness.is_current() || q.shown().last.is_none() {
            return;
        }
        match watchlist::quote::direction(quote) {
            Direction::Up => self.up += 1,
            Direction::Down => self.down += 1,
            Direction::Flat => {}
        }
    }
}

/// Section titles, counts and menus always keep their own space.
pub(super) fn section_row(
    ui: &mut egui::Ui,
    section: &WatchlistSection,
    count: usize,
    dragged: bool,
    show_count: bool,
    breadth: Option<Breadth>,
) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        Vec2::new(ui.available_width(), style::SECTION_HEIGHT),
        Sense::click_and_drag(),
    );
    let painter = ui.painter_at(rect);
    painter.rect_filled(
        rect,
        0.0,
        theme::ink(if response.hovered() { 15 } else { 7 }),
    );
    let title_color = if dragged {
        theme::text_tertiary()
    } else {
        theme::text_secondary()
    };
    let y = rect.center().y;
    icons::paint(
        &painter,
        Rect::from_center_size(Pos2::new(rect.left() + 14.0, y), Vec2::splat(10.0)),
        if section.is_collapsed {
            Icon::ChevronRight
        } else {
            Icon::ChevronDown
        },
        title_color,
    );
    let count_galley = show_count.then(|| {
        kit::digits(
            ui,
            &count.to_string(),
            size::SUBHEADLINE,
            kit::REGULAR,
            theme::text_tertiary(),
            48.0,
        )
    });
    let count_room = count_galley
        .as_ref()
        .map_or(0., |words| words.size().x + 6.);
    let mut end = rect.right() - 32.;
    let mut response = response;
    let mut label = if show_count {
        tr_n!(
            count,
            "{title} section, {count} symbol",
            "{title} section, {count} symbols",
            title = section.title
        )
    } else {
        section.title.clone()
    };
    if let Some(Breadth { up, down }) = breadth {
        let width = (rect.width() * 0.14).clamp(22., 52.);
        let left = end - width;
        let mid = left + width * up as f32 / (up + down) as f32;
        if up > 0 {
            painter.hline(
                left..=mid,
                y,
                Stroke::new(3., theme::with_alpha(theme::up(), 0.75)),
            );
        }
        if down > 0 {
            painter.hline(
                mid..=end,
                y,
                Stroke::new(3., theme::with_alpha(theme::down(), 0.75)),
            );
        }
        let summary = tr!("{up} advancing, {down} declining", up = up, down = down);
        label = tr!("{label}: {value}", label = label, value = summary);
        if response
            .hover_pos()
            .is_some_and(|pos| (left..=end).contains(&pos.x))
        {
            response = response.on_hover_text(summary);
        }
        end = left - 8.;
    }
    let start = rect.left() + 24.;
    let title = kit::galley(
        ui,
        &section.title,
        size::SUBHEADLINE,
        kit::SEMIBOLD,
        title_color,
        (end - start - count_room).max(10.),
    );
    let x = start + title.size().x;
    painter.galley(
        Pos2::new(start, y - title.size().y / 2.0),
        title,
        title_color,
    );
    if let Some(words) = count_galley {
        painter.galley(
            Pos2::new(x + 6., y - words.size().y / 2.),
            words,
            theme::text_tertiary(),
        );
    }
    let line_start = x + count_room + 9.;
    if line_start < end {
        painter.hline(line_start..=end, y, Stroke::new(1.0, kit::hairline()));
    }
    accessibility::label(response, label).on_hover_text(if section.is_collapsed {
        tr!("Expand section")
    } else {
        tr!("Collapse section")
    })
}

/// What an open section with no symbols shows: a quiet dashed area on the same edges
/// as every row. Dropping a symbol anywhere under the heading puts it in the section.
pub fn empty_section_row(ui: &mut egui::Ui) -> Response {
    let width = ui.available_width();
    let (rect, response) =
        ui.allocate_exact_size(Vec2::new(width, style::EMPTY_HEIGHT), Sense::hover());
    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + LEADING_INSET, rect.top() + 2.0),
        Pos2::new(rect.right() - TRAILING_INSET, rect.bottom() - 2.0),
    );
    let painter = ui.painter_at(rect);
    let color = ui.visuals().weak_text_color().gamma_multiply(0.35);
    let corners = [
        inner.left_top(),
        inner.right_top(),
        inner.right_bottom(),
        inner.left_bottom(),
        inner.left_top(),
    ];
    painter.add(egui::Shape::dashed_line(
        &corners,
        Stroke::new(1.0, color),
        4.0,
        3.0,
    ));
    painter.text(
        inner.center(),
        Align2::CENTER_CENTER,
        tr!("Drag symbols here"),
        FontId::proportional(11.0),
        ui.visuals().weak_text_color().gamma_multiply(0.7),
    );
    response
}

#[cfg(test)]
mod tests {
    use super::*;
    use local_charts_market_core::{DataSource, InstrumentId};

    fn item(source: DataSource, symbol: &str, name: &str, label: &str) -> WatchlistInstrument {
        WatchlistInstrument::new(InstrumentId::new(source, symbol), name, label)
    }

    #[test]
    fn icon_base_per_source() {
        let cases = [
            (
                item(DataSource::Binance, "BTCUSDT", "BTCUSDT", "BTC"),
                "BTC",
            ),
            (item(DataSource::Binance, "ethusdc", "ETH", "ETH"), "ETH"),
            (item(DataSource::Binance, "BTCUSDT.P", "BTC", "BTC"), "BTC"),
            (item(DataSource::Binance, "ETHBTC", "ETH", "ETH"), "ETH"),
            (item(DataSource::Binance, "USDT", "USDT", "USDT"), "USDT"),
            (
                item(DataSource::Coinbase, "eth-usd", "ETH/USD", "ETH-USD"),
                "ETH",
            ),
            (
                item(DataSource::CoinGecko, "bitcoin", "Bitcoin", "btc/usd"),
                "BTC",
            ),
            (item(DataSource::Alpaca, "aapl", "Apple", "AAPL"), "AAPL"),
        ];
        for (item, expected) in cases {
            assert_eq!(icon_base_symbol(&item), expected, "{:?}", item.instrument);
        }
        let mut market = item(DataSource::Polymarket, "123", "Q", "123");
        market.display_name = Some("Will it rain?".to_owned());
        assert_eq!(icon_base_symbol(&market), "Will it rain?");
    }

    #[test]
    fn subtitle_leads_with_the_label_only_when_it_adds_something() {
        let company = WatchlistSymbolDisplay::CompanyName;
        let same = item(DataSource::Binance, "BTCUSDT", "BTCUSDT", "btcusdt");
        assert_eq!(subtitle(&same, company), "Binance");
        let stock = item(DataSource::Alpaca, "AAPL", "Apple Inc.", "AAPL");
        assert_eq!(
            subtitle(&stock, company),
            format!("AAPL · {}", DataSource::Alpaca.display_name())
        );
        let blank = item(DataSource::Binance, "X", "X coin", "");
        assert_eq!(subtitle(&blank, company), "Binance");
        let prediction = item(DataSource::Polymarket, "opaque-token", "Will it rain?", "");
        assert_eq!(subtitle(&prediction, company), "Polymarket");
        let saved = item(
            DataSource::Polymarket,
            "opaque-token",
            "Will it rain?",
            "0xdeadbeef",
        );
        assert_eq!(subtitle(&saved, company), "Polymarket");
    }

    #[test]
    fn ticker_display_shows_only_the_ticker_and_omits_company_name() {
        let ticker = WatchlistSymbolDisplay::Ticker;
        let coin_symbol = |id: &str| match id {
            "bitcoin-cash" => Some("BCH".to_owned()),
            _ => None,
        };
        let title_of =
            |row: &WatchlistInstrument| title_with(row, ticker, coin_symbol).into_owned();

        // Stock from search, text import, and chart star (with resolved company name).
        let stock =
            WatchlistInstrument::from_market(DataSource::Alpaca, "AAPL — Apple Inc.", "aapl");
        assert_eq!(title_of(&stock), "AAPL");
        assert_eq!(subtitle(&stock, ticker), DataSource::Alpaca.display_name());

        let mut starred = WatchlistInstrument::from_market(DataSource::Alpaca, "AAPL", "AAPL");
        starred.resolved_name = Some("Apple Inc.".to_owned());
        assert_eq!(title_of(&starred), "AAPL");
        assert_eq!(
            subtitle(&starred, ticker),
            DataSource::Alpaca.display_name()
        );

        // Hyperliquid xyz:SP500 from search (both split and legacy unsplit saved labels),
        // case-sensitive kPEPE, and opaque numbered spot pair @107.
        let hl_search = WatchlistInstrument::from_market(
            DataSource::Hyperliquid,
            "xyz:SP500 — S&P 500 (SPX)",
            "xyz:SP500",
        );
        assert_eq!(title_of(&hl_search), "xyz:SP500");
        let hl_legacy = item(
            DataSource::Hyperliquid,
            "xyz:SP500",
            "xyz:SP500 — S&P 500 (SPX)",
            "XYZ:SP500 — S&P 500 (SPX)",
        );
        assert_eq!(title_of(&hl_legacy), "xyz:SP500");
        let hl_pepe = WatchlistInstrument::from_market(DataSource::Hyperliquid, "kPEPE", "kPEPE");
        assert_eq!(title_of(&hl_pepe), "kPEPE");
        let hl_spot =
            WatchlistInstrument::from_market(DataSource::Hyperliquid, "HYPE/USDC", "@107");
        assert_eq!(title_of(&hl_spot), "HYPE/USDC");

        // CoinGecko from search carries the ticker; from text import or chart star carries the
        // coin id and resolves the ticker from the cached directory.
        let coin_search =
            WatchlistInstrument::from_market(DataSource::CoinGecko, "bch", "bitcoin-cash");
        assert_eq!(title_of(&coin_search), "BCH");
        assert_eq!(
            subtitle(&coin_search, ticker),
            DataSource::CoinGecko.display_name()
        );
        let imported =
            crate::model::watchlist::text::parse("COINGECKO:bitcoin-cash", DataSource::Alpaca);
        let coin_imported = match &imported.rows[0] {
            crate::model::watchlist::text::Row::Instrument(item) => item.clone(),
            _ => panic!("expected instrument"),
        };
        assert_eq!(title_of(&coin_imported), "BCH");
        let coin_starred =
            WatchlistInstrument::from_market(DataSource::CoinGecko, "BITCOIN-CASH", "bitcoin-cash");
        assert_eq!(title_of(&coin_starred), "BCH");

        // Fallback when label is empty: use the market's display symbol.
        let unlabeled = item(DataSource::Yahoo, "nvda", "NVIDIA Corporation", "");
        assert_eq!(title_of(&unlabeled), "NVDA");
        assert_eq!(
            subtitle(&unlabeled, ticker),
            DataSource::Yahoo.display_name()
        );

        // Prediction markets and portfolio cards keep their names.
        let prediction = item(
            DataSource::Polymarket,
            "opaque-token",
            "Will it rain?",
            "0xdeadbeef",
        );
        assert_eq!(title_of(&prediction), "Will it rain?");
        assert_eq!(subtitle(&prediction, ticker), "Polymarket");

        let card = WatchlistInstrument::for_card(
            crate::model::portfolio::card::PortfolioCard::new(
                crate::model::portfolio::card::CardKind::TopPerformers,
                None,
            ),
            "All",
        );
        assert_eq!(title_of(&card), card.shown_name());
        assert_eq!(subtitle(&card, ticker), "All");
    }

    #[test]
    fn an_options_row_leads_with_what_tells_its_contracts_apart() {
        let company = WatchlistSymbolDisplay::CompanyName;
        let put = item(
            DataSource::Yahoo,
            "AAPL270115P00350000",
            "AAPL Jan 15 2027 350 Put",
            "AAPL270115P00350000",
        );
        assert_eq!(title(&put, company), "350 Put");
        assert_eq!(
            subtitle(&put, company),
            format!("AAPL Jan 15 2027 · {}", DataSource::Yahoo.display_name())
        );
        assert_eq!(title(&put, WatchlistSymbolDisplay::Ticker), "350 Put");
        let share = item(DataSource::Yahoo, "AAPL", "Apple Inc.", "AAPL");
        assert_eq!(title(&share, company), "Apple Inc.");
    }
    /// One row as drawn: its height and every piece of text on it.
    fn drawn(
        display: &WatchlistDisplaySettings,
        quote: &WatchlistQuote,
    ) -> (f32, Vec<(String, f32)>) {
        let (height, shapes) = painted(display, quote);
        let texts = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Text(text) => Some((
                    text.galley.text().to_owned(),
                    text.pos.x + text.galley.size().x,
                )),
                _ => None,
            })
            .collect();
        (height, texts)
    }

    /// One row as drawn: its height and every shape on it.
    fn painted(
        display: &WatchlistDisplaySettings,
        quote: &WatchlistQuote,
    ) -> (f32, Vec<egui::Shape>) {
        let stock = item(DataSource::Alpaca, "AAPL", "Apple Inc.", "AAPL");
        let flags = Flags::default();
        let lookup = |_: &InstrumentId| Some(quote.clone());
        let mut height = 0.0;
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 200.0))),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let list = ListStyle::from_display(&display);
            let grid = Grid::new(&list, ui.available_width());
            let input = WatchlistSidebarInput {
                extra: Default::default(),
                lists: &[],
                flags: &flags,
                quote: &lookup,
                trends: &std::collections::HashMap::new(),
                focused_market: None,
                load_failed: false,
                error: None,
                import_report: None,
                fundamentals: &|_| None,
                today: crate::model::chart::events::new_york(0).0,
                volume: &|_| None,
            };
            let style = RowStyle {
                list: &list,
                grid: &grid,
                input: &input,
                pages: false,
                sort: display.sort.key,
                selected: false,
                dragged: false,
                divider: false,
            };
            height = instrument_row(ui, &stock, &style).rect.height();
        });
        output.textures_delta.clear();
        let shapes = output.shapes.into_iter().map(|clipped| clipped.shape);
        (height, shapes.collect())
    }

    fn pre_market() -> WatchlistQuote {
        WatchlistQuote {
            last: Some(348.5),
            extended: Some(ExtendedQuote {
                session: ExtendedSession::Pre,
                price: 348.5,
                timestamp_ms: 0,
                regular_close: 352.27,
                previous_close: Some(354.05),
                regular_close_ms: 0,
            }),
            ..WatchlistQuote::default()
        }
    }

    fn ends(texts: &[(String, f32)], wanted: &str) -> Vec<f32> {
        texts
            .iter()
            .filter(|(text, _)| text == wanted)
            .map(|(_, end)| *end)
            .collect()
    }

    #[test]
    fn section_breadth_uses_only_current_moves_with_prices() {
        let mut counts = Breadth::default();
        counts.observe(None);
        let mut q = WatchlistQuote {
            freshness: Freshness::Live,
            change: Some(1.),
            last: Some(22.),
            ..Default::default()
        };
        counts.observe(Some(&q));
        q.change = Some(-1.);
        q.freshness = Freshness::Delayed;
        counts.observe(Some(&q));
        q.freshness = Freshness::Stale;
        counts.observe(Some(&q));
        q.freshness = Freshness::Live;
        q.waiting_for_line = true;
        counts.observe(Some(&q));
        q.waiting_for_line = false;
        q.change = Some(0.);
        counts.observe(Some(&q));
        q.change = None;
        counts.observe(Some(&q));
        assert_eq!(counts, Breadth { up: 1, down: 1 });
    }

    #[test]
    fn page_times_distinguish_the_close_extended_trade_and_broker_arrival() {
        use crate::ui::kit::time_text::clock_time_seconds;
        use local_charts_market_core::market::quote::{MarketDataKind, QuoteDelivery};
        let mut q = pre_market();
        let later = 2_000_000;
        q.extended.as_mut().unwrap().timestamp_ms = later;
        let status = |q: &WatchlistQuote, key| page_status(Some(q), key, later);
        let close = clock_time_seconds(Some(0));
        let trade = clock_time_seconds(Some(later));
        assert!(status(&q, WatchlistSortKey::Last).contains(&close));
        assert!(status(&q, WatchlistSortKey::ExtendedHours).contains(&trade));
        q.extended = None;
        q.waiting_for_line = true;
        q.delivery = Some(QuoteDelivery {
            kind: MarketDataKind::Realtime,
            received_at_ms: later,
        });
        let label = status(&q, WatchlistSortKey::Last);
        assert!(label.contains(&format!("Received {trade}")), "{label}");
        assert!(label.contains("Waiting for a line"));
        q.last = Some(34.0);
        q.freshness = Freshness::Stale;
        q.last_said = Some(Freshness::Delayed);
        let label = status(&q, WatchlistSortKey::Last);
        for word in [
            "Saved",
            "Delayed",
            "Waiting for a line",
            &format!("Received {trade}"),
        ] {
            assert!(label.contains(word), "{label}");
        }
        q.waiting_for_line = false;
        q.last_said = None;
        assert_eq!(status_word(Some(&q), true), "Saved · Delayed");
        q.freshness = Freshness::Live;
        assert_eq!(status_word(Some(&q), true), "Delayed");
    }

    #[test]
    fn an_extended_price_goes_under_last_and_its_move_under_the_change_columns() {
        let mut display = WatchlistDisplaySettings::default();
        let (_, texts) = drawn(&display, &pre_market());
        // The price ends where the close above it does, the percent at the column's edge.
        assert!((ends(&texts, "348.50")[0] - ends(&texts, "352.27")[0]).abs() < 0.5);
        assert!(ends(&texts, "-1.07%")[0] > ends(&texts, "352.27")[0] + 40.0);
        // The amount has no place until its column is shown.
        assert!(ends(&texts, "-3.77").is_empty(), "{texts:?}");
        display.set_column(WatchlistColumn::Change, true);
        assert_eq!(ends(&drawn(&display, &pre_market()).1, "-3.77").len(), 1);
    }

    #[test]
    fn an_icon_not_a_word_leads_the_extended_price() {
        let (_, shapes) = painted(&WatchlistDisplaySettings::default(), &pre_market());
        let words = shapes.iter().any(
            |shape| matches!(shape, egui::Shape::Text(text) if text.galley.text().contains("Pre")),
        );
        assert!(!words);
        // The dot by the name, and the sun's disc below it in the same colour.
        let discs: Vec<&egui::epaint::CircleShape> = shapes
            .iter()
            .filter_map(|shape| match shape {
                egui::Shape::Circle(circle) => Some(circle),
                _ => None,
            })
            .collect();
        let dot = discs.iter().find(|disc| disc.radius == 2.5).expect("dot");
        let sun = discs
            .iter()
            .any(|disc| disc.fill == dot.fill && disc.center.y > dot.center.y + 8.0);
        assert!(sun, "{discs:?}");
    }

    /// Where a pre-market row draws the sun's disc.
    fn sun_centre() -> Pos2 {
        let (_, shapes) = painted(&WatchlistDisplaySettings::default(), &pre_market());
        shapes
            .iter()
            .find_map(|shape| match shape {
                egui::Shape::Circle(circle) if circle.center.y > 30.0 && circle.radius < 2.0 => {
                    Some(circle.center)
                }
                _ => None,
            })
            .expect("the sun's disc")
    }

    /// What hovering the row at `pointer` shows once the tooltip is up: every text and where it
    /// starts.
    fn hint_at(pointer: Pos2) -> Vec<(String, Pos2)> {
        let display = WatchlistDisplaySettings::default();
        let stock = item(DataSource::Alpaca, "AAPL", "Apple Inc.", "AAPL");
        let flags = Flags::default();
        let lookup = |_: &InstrumentId| Some(pre_market());
        let ctx = egui::Context::default();
        ctx.all_styles_mut(|style| {
            style.interaction.tooltip_delay = 0.0;
            style.interaction.show_tooltips_only_when_still = false;
        });
        let mut texts = Vec::new();
        for frame in 0..4 {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 200.0))),
                time: Some(f64::from(frame)),
                events: vec![egui::Event::PointerMoved(pointer)],
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let list = ListStyle::from_display(&display);
                let grid = Grid::new(&list, ui.available_width());
                let input = WatchlistSidebarInput {
                    extra: Default::default(),
                    lists: &[],
                    flags: &flags,
                    quote: &lookup,
                    trends: &std::collections::HashMap::new(),
                    focused_market: None,
                    load_failed: false,
                    error: None,
                    import_report: None,
                    fundamentals: &|_| None,
                    today: crate::model::chart::events::new_york(0).0,
                    volume: &|_| None,
                };
                let style = RowStyle {
                    list: &list,
                    grid: &grid,
                    input: &input,
                    pages: false,
                    sort: display.sort.key,
                    selected: false,
                    dragged: false,
                    divider: false,
                };
                instrument_row(ui, &stock, &style);
            });
            output.textures_delta.clear();
            texts = output
                .shapes
                .into_iter()
                .filter_map(|clipped| match clipped.shape {
                    egui::Shape::Text(text) => Some((text.galley.text().to_owned(), text.pos)),
                    _ => None,
                })
                .collect();
        }
        texts
    }

    #[test]
    fn pointing_at_the_session_icon_names_the_session() {
        let sun = sun_centre();
        let on_icon = hint_at(sun);
        let (_, at) = on_icon
            .iter()
            .find(|(text, _)| text == "Pre-market")
            .unwrap_or_else(|| panic!("{on_icon:?}"));
        // It hangs from the icon, and the row's own hint stays away.
        assert!((at.x - sun.x).abs() < 60.0, "{at:?} {sun:?}");
        assert!(!on_icon.iter().any(|(text, _)| text.contains("ALPACA:AAPL")));
        // Anywhere else the row's own hint stays.
        let elsewhere = hint_at(Pos2::new(60.0, 20.0));
        assert!(
            elsewhere
                .iter()
                .any(|(text, _)| text.contains("ALPACA:AAPL")),
            "{elsewhere:?}"
        );
    }

    #[test]
    fn a_click_on_the_session_icon_is_the_rows() {
        let display = WatchlistDisplaySettings::default();
        let stock = item(DataSource::Alpaca, "AAPL", "Apple Inc.", "AAPL");
        let flags = Flags::default();
        let lookup = |_: &InstrumentId| Some(pre_market());
        let ctx = egui::Context::default();
        let sun = sun_centre();
        let button = |pressed| egui::Event::PointerButton {
            pos: sun,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let mut clicked = false;
        let frames = [
            vec![egui::Event::PointerMoved(sun)],
            vec![button(true)],
            vec![button(false)],
        ];
        for events in frames {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(420.0, 200.0))),
                events,
                ..Default::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                let list = ListStyle::from_display(&display);
                let grid = Grid::new(&list, ui.available_width());
                let input = WatchlistSidebarInput {
                    extra: Default::default(),
                    lists: &[],
                    flags: &flags,
                    quote: &lookup,
                    trends: &std::collections::HashMap::new(),
                    focused_market: None,
                    load_failed: false,
                    error: None,
                    import_report: None,
                    fundamentals: &|_| None,
                    today: crate::model::chart::events::new_york(0).0,
                    volume: &|_| None,
                };
                let style = RowStyle {
                    list: &list,
                    grid: &grid,
                    input: &input,
                    pages: false,
                    sort: display.sort.key,
                    selected: false,
                    dragged: false,
                    divider: false,
                };
                clicked |= instrument_row(ui, &stock, &style).clicked();
            });
            output.textures_delta.clear();
        }
        assert!(clicked);
    }

    #[test]
    fn the_percent_follows_the_price_when_there_is_no_change_column() {
        let mut display = WatchlistDisplaySettings::default();
        display.set_column(WatchlistColumn::ChangePercent, false);
        let (_, texts) = drawn(&display, &pre_market());
        assert!((ends(&texts, "-1.07%")[0] - ends(&texts, "352.27")[0]).abs() < 0.5);
    }

    #[test]
    fn the_line_leaves_the_percent_to_its_column() {
        let mut display = WatchlistDisplaySettings::default();
        display.set_column(WatchlistColumn::ExtendedHours, true);
        let (_, texts) = drawn(&display, &pre_market());
        assert_eq!(ends(&texts, "348.50").len(), 1, "{texts:?}");
        assert_eq!(ends(&texts, "-1.07%").len(), 1, "{texts:?}");
    }

    #[test]
    fn rows_without_a_place_or_a_price_for_the_line_are_as_before() {
        let default = WatchlistDisplaySettings::default();
        let regular = WatchlistQuote {
            extended: None,
            ..pre_market()
        };
        let (_, texts) = drawn(&default, &regular);
        assert!(ends(&texts, "Pre").is_empty(), "{texts:?}");

        let mut compact = default.clone();
        compact.shows_description = false;
        assert!(ends(&drawn(&compact, &pre_market()).1, "348.50").is_empty());

        let mut no_last = default;
        no_last.set_column(WatchlistColumn::Last, false);
        assert!(ends(&drawn(&no_last, &pre_market()).1, "348.50").is_empty());
    }
}
