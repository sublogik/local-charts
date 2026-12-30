//! Fixed slots for labels and numbers. Background reads may change their contents, never
//! their size, hit target or the position of a neighbour.

use super::{InstrumentId, SearchResult, SymbolPicker, quotes};
use crate::model::watchlist::quote::{self, Freshness, WatchlistQuote};
use crate::ui::{kit, theme};
use eframe::egui::{Align, Color32, Rect, Ui, pos2, vec2};
use local_charts_market_core::Kline;
use std::sync::Arc;

pub(super) fn slice(rect: Rect, left: f32, right: f32) -> Rect {
    Rect::from_x_y_ranges(rect.left() + left..=rect.left() + right, rect.y_range())
}

pub(super) fn band(rect: Rect, top: f32, bottom: f32) -> Rect {
    Rect::from_x_y_ranges(rect.x_range(), rect.top() + top..=rect.top() + bottom)
}

pub(super) fn paint(
    ui: &Ui,
    area: Rect,
    text: &str,
    size: f32,
    weight: f32,
    color: Color32,
    align: Align,
) -> Rect {
    if area.width() <= 1. || text.is_empty() {
        return Rect::from_min_size(area.left_center(), vec2(0., 0.));
    }
    let galley = if align == Align::Max {
        kit::digits(ui, text, size, weight, color, area.width())
    } else {
        kit::galley(ui, text, size, weight, color, area.width())
    };
    let x = match align {
        Align::Min => area.left(),
        Align::Center => area.center().x - galley.size().x * 0.5,
        Align::Max => area.right() - galley.size().x,
    };
    let rect = Rect::from_min_size(
        pos2(x, area.center().y - galley.size().y * 0.5),
        galley.size(),
    );
    ui.painter().galley(rect.min, galley, color);
    rect
}

pub(super) fn label(ui: &Ui, area: Rect, text: &str) -> Rect {
    paint(
        ui,
        area,
        text,
        12.,
        kit::REGULAR,
        theme::text_secondary(),
        Align::Min,
    )
}

pub(super) fn heading(ui: &Ui, area: Rect, text: &str) -> Rect {
    paint(
        ui,
        area,
        text,
        14.,
        kit::SEMIBOLD,
        theme::text_primary(),
        Align::Min,
    )
}

pub(super) fn right(ui: &Ui, area: Rect, text: &str) -> Rect {
    paint(
        ui,
        area,
        text,
        12.,
        kit::REGULAR,
        theme::text_secondary(),
        Align::Max,
    )
}

pub(super) fn market(hit: &SearchResult) -> InstrumentId {
    InstrumentId::new(hit.source, &hit.full_symbol)
}

pub(super) struct Figures {
    pub(super) id: InstrumentId,
    pub(super) quote: Option<WatchlistQuote>,
    pub(super) bars: Option<Arc<[Kline]>>,
    pub(super) price: String,
    pub(super) change: String,
    pub(super) color: Color32,
    pub(super) status: Freshness,
}

impl SymbolPicker {
    pub(super) fn figures(&mut self, ui: &Ui, id: InstrumentId, history: bool) -> Figures {
        let quote = self.prices.see(&id);
        let bars = if history {
            self.days.show(ui.ctx(), &id, self.backend.candles)
        } else {
            None
        };
        Figures::new(id, quote, bars)
    }
}

impl Figures {
    pub(super) fn new(
        id: InstrumentId,
        quote: Option<WatchlistQuote>,
        bars: Option<Arc<[Kline]>>,
    ) -> Self {
        let status = quotes::status(&id, quote.as_ref(), crate::clock::now_ms());
        let shown = quote
            .as_ref()
            .map(WatchlistQuote::shown)
            .unwrap_or_default();
        let last = shown.last.filter(|v| v.is_finite());
        let price = last
            .map(|v| quote::market_price_text(id.source, &id.symbol, v))
            .unwrap_or_else(|| "—".to_owned());
        let moved = shown
            .change_percent
            .filter(|v| last.is_some() && v.is_finite());
        let (change, color) = match moved {
            Some(value) => (
                quote::percent_text(quote.as_ref(), Some(id.source)),
                if value > 0. {
                    theme::up()
                } else if value < 0. {
                    theme::down()
                } else {
                    theme::text_secondary()
                },
            ),
            None => ("—".to_owned(), theme::text_tertiary()),
        };
        Self {
            id,
            quote,
            bars,
            price,
            change,
            color,
            status,
        }
    }

    pub(super) fn note(&self) -> &'static str {
        match self.status {
            Freshness::MarketClosed => crate::i18n::tr!("Closed"),
            other => other.label(),
        }
    }

    pub(super) fn last(&self, ui: &Ui, area: Rect, size: f32, show_status: bool) {
        let note = show_status && self.status != Freshness::Live;
        paint(
            ui,
            area,
            &self.price,
            size,
            kit::SEMIBOLD,
            theme::text_primary(),
            Align::Max,
        );
        if note {
            paint(
                ui,
                area.translate(vec2(0., 14.)),
                self.note(),
                10.5,
                kit::REGULAR,
                theme::text_secondary(),
                Align::Max,
            );
        }
    }

    pub(super) fn percent(&self, ui: &Ui, area: Rect, size: f32) {
        paint(
            ui,
            area,
            &self.change,
            size,
            kit::SEMIBOLD,
            self.color,
            Align::Max,
        );
    }
}
