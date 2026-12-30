//! The market table. The first match is a fixed, actionable card. The listings view and
//! Compare instead follow the cursor, without removing the selected row from the table.

use super::cells::{Figures, band, heading, label, market, paint, right, slice};
use super::{
    Actions, Env, Item, Offer, Pick, PickKind, PickMode, Rows, Scope, SearchResult, SymbolPicker,
    describe, detail, graph, list, listing, search,
};
use crate::i18n::tr;
use crate::model::watchlist::quote::{self, Freshness};
use crate::ui::chart::picker_kit::artwork::result_icon;
use crate::ui::{kit, theme};
use eframe::egui::{self, Align, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2, pos2, vec2};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum View {
    Other,
    Results,
    Best,
    Listings,
    Compact,
    Compare,
    Months,
}

impl View {
    pub(super) fn first(self) -> usize {
        usize::from(self == Self::Best)
    }
}

impl SymbolPicker {
    pub(super) fn market_view(&self, rows: &Rows, width: f32, height: f32) -> View {
        if rows.is_empty()
            || self.in_chain()
            || self.mode == PickMode::Script
            || (self.scope == Scope::Options && self.query.trim().is_empty())
            || matches!(self.scope, Scope::Predictions | Scope::Dashboards)
        {
            return View::Other;
        }
        if matches!(self.scope, Scope::Futures | Scope::All)
            && rows.iter().any(|it| {
                matches!(it, Item::Family(_)) || it.market().is_some_and(super::futures::is_dated)
            })
        {
            return View::Months;
        }
        if width < super::DETAIL_MIN_WIDTH {
            return View::Compact;
        }
        if !self.caches.preview || height < 308. || self.scope == Scope::Watchlists {
            return View::Results;
        }
        if self.mode == PickMode::Compare {
            return View::Compare;
        }
        let lookup = self.lookup();
        let exact = |hit: &SearchResult| listing::same_ticker(hit, lookup.query.trim());
        if rows.get(0).and_then(Item::market).is_some_and(exact)
            && rows
                .iter()
                .filter_map(Item::market)
                .filter(|hit| exact(hit))
                .take(2)
                .count()
                > 1
        {
            return View::Listings;
        }
        if !rows.heads.is_empty() || lookup.is_empty() {
            return View::Results;
        }
        View::Best
    }

    pub(super) fn market_header(
        &mut self,
        ui: &mut Ui,
        view: View,
        rows: &Rows,
        env: &Env,
        width: f32,
    ) -> Option<(Pick, PickKind)> {
        let mut picked = None;
        if view == View::Months {
            if rows
                .get(0)
                .and_then(Item::market)
                .is_some_and(super::futures::is_dated)
            {
                super::futures::contract_heading(ui);
            }
            return None;
        }
        if view == View::Compare {
            self.compare_header(ui, width, rows, env);
        } else if view == View::Best
            && let Some(first) = rows.get(0)
            && let Some(hit) = first.market()
        {
            let (area, _) = ui.allocate_exact_size(vec2(width, 183.), Sense::hover());
            let card = band(area, 7., 176.);
            let offer = Offer::of(self.mode, Some(first), env);
            let actions = Actions::of(&offer, self.default_kind());
            let f = self.figures(ui, market(hit), true);
            let names = self.caches.names.of(hit);
            let name = describe::column(hit, &names);
            let mut state = self.row_state(0, first, env);
            let response = ui.interact(card, list::row_id(ui, hit, "best"), Sense::click());
            let response = crate::ui::accessibility::label(response, list::result_label(hit));
            let mut out = list::RowOutput::default();
            list::context_menu(ui, &response, self.replacing(env), state, &mut out);
            if (response.hovered() && ui.input(|i| i.pointer.delta() != Vec2::ZERO))
                || response.secondary_clicked()
                || response.clicked()
            {
                self.highlight = 0;
                self.chose_row(first);
                state.highlighted = true;
            }
            let mut action = best(
                ui,
                card,
                hit,
                &name,
                &f,
                actions.as_ref(),
                state.highlighted,
            );
            if out.add {
                action = Some(self.add_kind());
            }
            if out.overlay {
                action = Some(PickKind::Overlay);
            }
            if offer.enabled && (response.clicked() || out.pick) {
                action = Some(self.default_kind());
            }
            if let Some(kind) = action
                && !self.open_row(first)
            {
                picked = self.pick_of(first).map(|p| (p, kind));
            }
        } else if view == View::Listings
            && let Some(hit) = rows.get(self.highlight).and_then(Item::market)
        {
            let (area, _) = ui.allocate_exact_size(vec2(width, 80.), Sense::hover());
            let f = self.figures(ui, market(hit), true);
            let name = describe::column(hit, &self.caches.names.of(hit));
            summary(ui, area, hit, &name, &f);
            let response = ui.interact(area, list::row_id(ui, hit, "summary"), Sense::click());
            let response = crate::ui::accessibility::label(response, list::result_label(hit));
            if response.clicked()
                && let Some(item) = rows.get(self.highlight)
            {
                self.chose_row(item);
                if !self.open_row(item) {
                    picked = self.pick_of(item).map(|pick| (pick, self.default_kind()));
                }
            }
        }
        if view != View::Compact {
            let related = rows
                .get(self.highlight)
                .and_then(Item::market)
                .filter(|_| self.caches.preview && view != View::Listings)
                .and_then(|of| {
                    self.search
                        .related(ui.ctx(), of)
                        .map(|markets| (of, markets))
                })
                .filter(|(_, markets)| !markets.is_empty());
            let table = rows.len() > view.first();
            if table || related.is_some() {
                let (area, _) = ui.allocate_exact_size(vec2(width, 34.), Sense::hover());
                let mut trigger = relative(area, 0.016, 0.37);
                if table {
                    column_names(ui, area, view, self.mode);
                    // Use the remainder of Description without losing a caption. Keep
                    // the menu's chevron usable even with the longest translations.
                    if view != View::Listings {
                        let slot = relative(area, 0.16, 0.37);
                        let caption =
                            label(ui, slot.with_max_x(slot.right() - 24.), tr!("Description"));
                        trigger = slot.with_min_x(caption.right() + 6.);
                    }
                }
                if let Some((of, markets)) = related
                    && let Some(other) = alternatives(ui, trigger, of, &markets)
                {
                    self.cancel_selection();
                    picked = Some((Pick::Market(other), self.default_kind()));
                }
            }
        }
        picked
    }

    pub(super) fn market_row(
        &mut self,
        ui: &mut Ui,
        view: View,
        hit: &SearchResult,
        state: list::RowState,
        replacing: Option<&str>,
        index: usize,
    ) -> (Response, list::RowOutput) {
        let height = if view == View::Listings {
            55.
        } else {
            list::ROW_HEIGHT
        };
        let (_, rect) = ui.allocate_space(vec2(ui.available_width(), height));
        let response = ui.interact(
            rect,
            list::row_id(ui, hit, "match").with(index),
            Sense::click(),
        );
        let mut out = list::RowOutput::default();
        if !ui.is_rect_visible(rect) {
            return (response, out);
        }
        let response = crate::ui::accessibility::label(response, list::result_label(hit));
        out.hovered = response.hovered();
        out.opened_menu = response.secondary_clicked();
        list::context_menu(ui, &response, replacing, state, &mut out);
        list::paint_background(ui, rect, state.highlighted, out.hovered);
        let f = self.figures(ui, market(hit), view != View::Listings || state.highlighted);
        let name = describe::column(hit, &self.caches.names.of(hit));
        if view == View::Listings {
            listing_row(ui, rect, hit, &name, &f);
        } else {
            regular(ui, rect, hit, &name, &f, view == View::Compact);
        }
        let mut marks = ui.new_child(egui::UiBuilder::new().max_rect(rect).id_salt(index));
        list::marks(&mut marks, rect, hit, state, &mut out);
        out.pick |= response.clicked() && !out.add && !out.overlay;
        (
            response.on_hover_text(format!(
                "{}\n{}\n{}",
                hit.symbol,
                hit.source.name_beside(&hit.full_symbol),
                f.status.label()
            )),
            out,
        )
    }
}

fn relative(rect: Rect, left: f32, end: f32) -> Rect {
    slice(rect, rect.width() * left, rect.width() * end - 6.)
}

/// Other markets of the highlighted coin go beside Description. Their answer cannot move a result or outlive the highlighted asset.
fn alternatives(
    ui: &mut Ui,
    area: Rect,
    of: &SearchResult,
    markets: &[SearchResult],
) -> Option<SearchResult> {
    use crate::ui::icons::{self, Icon};
    let title = tr!("ALSO TRADES AS");
    let trigger = area.with_max_x(
        area.right().min(
            area.left()
                + kit::galley(
                    ui,
                    title,
                    11.5,
                    kit::MEDIUM,
                    theme::text_secondary(),
                    f32::INFINITY,
                )
                .size()
                .x
                + 20.,
        ),
    );
    let control = ui
        .interact(trigger, list::row_id(ui, of, "also"), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    let name = format!("{} · {title}", of.ticker());
    let control = crate::ui::accessibility::label(control, name.clone()).on_hover_text(name);
    let label_rect = trigger.with_max_x(trigger.right() - 18.);
    let text = paint(
        ui,
        label_rect,
        title,
        11.5,
        kit::MEDIUM,
        if control.hovered() {
            theme::text_primary()
        } else {
            theme::text_secondary()
        },
        Align::Min,
    );
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(text.right() + 10., area.center().y), Vec2::splat(12.)),
        Icon::ChevronDown,
        theme::text_secondary(),
    );
    let names = markets
        .iter()
        .map(|m| {
            format!(
                "{} · {} · {}",
                m.ticker(),
                search::trading_kind(m),
                m.source.name_beside(&m.full_symbol)
            )
        })
        .collect::<Vec<_>>();
    let captions = names
        .iter()
        .map(|name| (name.as_str(), None))
        .collect::<Vec<_>>();
    let mut picked = None;
    kit::fitted_menu_rows(
        ui,
        &control,
        egui::RectAlign::BOTTOM_START,
        &captions,
        |ui| {
            kit::menu_scope(ui, 0.);
            ui.spacing_mut().item_spacing = Vec2::ZERO;
            for (hit, name) in markets.iter().zip(&names) {
                let mut row = kit::MenuRow::new(name);
                row.reserve_icon = false;
                if kit::menu_row(ui, row).clicked() {
                    picked = Some(hit.clone());
                    ui.close();
                }
            }
        },
    );
    picked
}

fn column_names(ui: &Ui, r: Rect, view: View, mode: PickMode) {
    if view == View::Listings {
        for (l, end, name) in [
            (0.017, 0.20, tr!("Market")),
            (0.20, 0.335, tr!("Symbol")),
            (0.335, 0.49, tr!("Exchange")),
            (0.49, 0.58, tr!("Currency")),
            (0.745, 0.87, tr!("Source")),
            (0.87, 0.99, tr!("Market status")),
        ] {
            label(ui, relative(r, l, end), name);
        }
        right(ui, relative(r, 0.58, 0.65), tr!("Last"));
        right(ui, relative(r, 0.65, 0.74), tr!("Change"));
        list::paint_separator(ui, r);
    } else {
        label(
            ui,
            relative(r, 0.016, 0.16),
            if mode == PickMode::Compare {
                tr!("Add to chart")
            } else {
                tr!("Symbol")
            },
        );
        label(ui, relative(r, 0.37, 0.485), tr!("Venue"));
        label(ui, relative(r, 0.485, 0.605), tr!("Source"));
        right(ui, relative(r, 0.605, 0.70), tr!("Last"));
        right(ui, relative(r, 0.70, 0.80), tr!("Change"));
        paint(
            ui,
            relative(r, 0.805, 0.925),
            tr!("Today"),
            12.,
            kit::REGULAR,
            theme::text_secondary(),
            Align::Center,
        );
    }
}

fn regular(ui: &mut Ui, r: Rect, hit: &SearchResult, name: &str, f: &Figures, compact: bool) {
    let icon = Rect::from_center_size(pos2(r.left() + 28., r.center().y), Vec2::splat(27.));
    result_icon(ui, icon, hit);
    let source = if compact && hit.source == super::DataSource::Ibkr {
        "IBKR"
    } else {
        hit.source.name_beside(&hit.full_symbol)
    };
    let place_name = describe::listing(hit);
    let venue = place_name
        .as_deref()
        .or_else(|| listing::venue(hit))
        .unwrap_or_else(|| search::hit_kind(hit));
    if compact {
        let x = r.width();
        let main = (x - 74.).max(0.);
        let sym = slice(r, 54., main * 0.39);
        let place = slice(r, main * 0.40, main * 0.61);
        heading(ui, sym.translate(vec2(0., -8.)), list::name(hit));
        label(ui, sym.translate(vec2(0., 9.)), name);
        label(ui, place.translate(vec2(0., -8.)), venue);
        label(ui, place.translate(vec2(0., 9.)), source);
        if main >= 390. {
            graph::spark(
                ui,
                slice(r, main * 0.62, main * 0.73).shrink2(vec2(0., 11.)),
                f,
            );
        }
        let start = if main >= 390. {
            main * 0.735
        } else {
            main * 0.62
        };
        f.last(ui, slice(r, start, main * 0.87), 13., true);
        f.percent(ui, slice(r, main * 0.88, main), 13.);
    } else {
        heading(ui, slice(r, 54., r.width() * 0.16 - 8.), list::name(hit));
        paint(
            ui,
            relative(r, 0.16, 0.37),
            name,
            13.5,
            kit::REGULAR,
            theme::text_primary(),
            Align::Min,
        );
        label(ui, relative(r, 0.37, 0.485), venue);
        label(ui, relative(r, 0.485, 0.605), source);
        f.last(ui, relative(r, 0.605, 0.70), 14., true);
        f.percent(ui, relative(r, 0.70, 0.80), 13.5);
        graph::spark(
            ui,
            slice(r, r.width() * 0.812, r.width() - 74.).shrink2(vec2(1., 11.)),
            f,
        );
    }
}

fn listing_row(ui: &Ui, r: Rect, hit: &SearchResult, name: &str, f: &Figures) {
    if let Some((code, country)) = listing::market(hit) {
        let badge = Rect::from_center_size(pos2(r.left() + 30., r.center().y), vec2(31., 21.));
        ui.painter().rect(
            badge,
            5.,
            theme::ink(12),
            Stroke::new(1., theme::ink(25)),
            StrokeKind::Inside,
        );
        paint(
            ui,
            badge,
            code,
            11.,
            kit::SEMIBOLD,
            theme::text_secondary(),
            Align::Center,
        );
        paint(
            ui,
            slice(r, 55., r.width() * 0.20 - 8.),
            country,
            13.,
            kit::REGULAR,
            theme::text_primary(),
            Align::Min,
        );
    } else {
        label(ui, relative(r, 0.017, 0.20), "—");
    }
    let title = relative(r, 0.20, 0.335);
    if name.is_empty() {
        heading(ui, title, hit.ticker());
    } else {
        heading(ui, title.translate(vec2(0., -8.)), hit.ticker());
        label(ui, title.translate(vec2(0., 10.)), name);
    }
    label(
        ui,
        relative(r, 0.335, 0.49),
        listing::venue(hit).unwrap_or("—"),
    );
    heading(
        ui,
        relative(r, 0.49, 0.58),
        &hit.source.price_currency(&hit.full_symbol),
    );
    f.last(ui, relative(r, 0.57, 0.65), 13., false);
    f.percent(ui, relative(r, 0.65, 0.74), 13.);
    label(
        ui,
        relative(r, 0.745, 0.87),
        hit.source.name_beside(&hit.full_symbol),
    );
    let status = slice(r, r.width() * 0.87, r.width() - 71.);
    let word = f.note();
    let galley = kit::galley_fitted(
        ui,
        word,
        11.5,
        kit::REGULAR,
        theme::text_secondary(),
        status.width().max(1.),
    );
    if galley.size().y >= 10. {
        ui.painter().galley(
            pos2(status.left(), status.center().y - galley.size().y * 0.5),
            galley,
            theme::text_secondary(),
        );
    } else {
        label(ui, status, word);
    }
}

fn summary(ui: &mut Ui, area: Rect, hit: &SearchResult, name: &str, f: &Figures) {
    let r = area.translate(vec2(0., -2.));
    let icon = Rect::from_center_size(pos2(r.left() + 33., r.center().y), Vec2::splat(39.));
    result_icon(ui, icon, hit);
    let title = slice(r, 65., r.width() * 0.53);
    paint(
        ui,
        title.translate(vec2(0., -11.)),
        if name.is_empty() { hit.ticker() } else { name },
        18.,
        kit::SEMIBOLD,
        theme::text_primary(),
        Align::Min,
    );
    let venue = describe::listing(hit);
    let mut line = title.translate(vec2(0., 13.));
    for part in [
        Some(hit.ticker()),
        venue.as_deref(),
        Some(hit.source.name_beside(&hit.full_symbol)),
    ]
    .into_iter()
    .flatten()
    {
        if line.left() > title.left() {
            line.min.x = label(ui, line, "·").right() + 5.;
        }
        line.min.x = label(ui, line, part).right() + 5.;
    }
    f.last(ui, relative(r, 0.53, 0.69), 24., false);
    label(
        ui,
        relative(r, 0.69, 0.75),
        &hit.source.price_currency(&hit.full_symbol),
    );
    f.percent(ui, relative(r, 0.75, 0.82), 14.);
    graph::spark(ui, relative(r, 0.84, 0.99).shrink2(vec2(0., 21.)), f);
    list::paint_separator(ui, area);
}

fn best(
    ui: &mut Ui,
    r: Rect,
    hit: &SearchResult,
    name: &str,
    f: &Figures,
    actions: Option<&Actions>,
    selected: bool,
) -> Option<PickKind> {
    let edge = Stroke::new(1., theme::ink(if selected { 75 } else { 35 }));
    ui.painter()
        .rect(r, 10., theme::background(), edge, StrokeKind::Inside);
    let w = r.width();
    let split = (w * 0.40).max(345.);
    let mark = Rect::from_center_size(pos2(r.left() + 42., r.top() + 40.), Vec2::splat(44.));
    result_icon(ui, mark, hit);
    let title = slice(r, 76., split - 18.);
    paint(
        ui,
        band(title, 15., 43.),
        list::name(hit),
        20.,
        kit::SEMIBOLD,
        theme::text_primary(),
        Align::Min,
    );
    paint(
        ui,
        band(title, 43., 65.),
        name,
        14.,
        kit::REGULAR,
        theme::text_secondary(),
        Align::Min,
    );
    let price = band(r, 68., 110.);
    let currency = hit.source.price_currency(&hit.full_symbol);
    let share = paint(
        ui,
        slice(price, 20., split * 0.46),
        &f.price,
        29.,
        kit::SEMIBOLD,
        theme::text_primary(),
        Align::Min,
    );
    let unit = paint(
        ui,
        Rect::from_min_size(
            pos2(share.right() + 10., share.center().y - 6.),
            vec2(55., 20.),
        ),
        &currency,
        12.5,
        kit::SEMIBOLD,
        theme::text_secondary(),
        Align::Min,
    );
    let change = f
        .quote
        .as_ref()
        .and_then(|q| q.shown().change)
        .filter(|v| v.is_finite())
        .map(|v| quote::market_change_text(hit.source, &hit.full_symbol, v));
    let mut display = f.change.clone();
    let change_box = Rect::from_min_max(
        pos2(unit.right() + 10., price.top()),
        pos2(r.left() + split - 12., price.bottom()),
    );
    if let Some(change) = change
        && f.change != "—"
    {
        let both = format!("{change} ({})", f.change);
        if kit::galley(ui, &both, 15., kit::SEMIBOLD, f.color, f32::INFINITY)
            .size()
            .x
            <= change_box.width()
        {
            display = both;
        }
    }
    paint(
        ui,
        change_box,
        &display,
        15.,
        kit::SEMIBOLD,
        f.color,
        Align::Min,
    );
    let meta = band(r, 116., 148.);
    let button = slice(meta, split - 189., split - 20.);
    let dot = if f.status == Freshness::Live {
        theme::up()
    } else {
        theme::text_tertiary()
    };
    ui.painter()
        .circle_filled(pos2(r.left() + 24., meta.center().y), 3.5, dot);
    let status = if f.status == Freshness::Live {
        tr!("Market open")
    } else {
        f.status.label()
    };
    let state = paint(
        ui,
        slice(meta, 36., split - 193.),
        status,
        12.5,
        kit::MEDIUM,
        theme::text_primary(),
        Align::Min,
    );
    if let Some(at) = f
        .quote
        .as_ref()
        .and_then(super::quotes::shown_at)
        .filter(|_| button.left() - state.right() > 72.)
    {
        let time = format!("{} UTC", kit::time_text::clock_time(at, 0));
        label(
            ui,
            Rect::from_min_max(
                pos2(state.right() + 8., meta.top()),
                button.right_bottom() - vec2(button.width() + 4., 0.),
            ),
            &time,
        );
    }
    let chart = slice(r, split + 8., w - 20.);
    let caption = band(chart, 11., 35.);
    let source = hit.source.name_beside(&hit.full_symbol);
    let identity = listing::venue(hit)
        .map_or_else(|| source.to_owned(), |venue| format!("{venue} · {source}"));
    label(ui, relative(caption, 0., 0.57), &identity);
    let volume = f
        .quote
        .as_ref()
        .and_then(|q| q.volume)
        .filter(|v| v.is_finite() && *v > 0.)
        .map(|_| quote::volume_text(f.quote.as_ref(), &currency));
    let day = f
        .bars
        .as_deref()
        .and_then(|bars| bars.last())
        .map(|bar| bar.open_time)
        .or_else(|| f.quote.as_ref().and_then(super::quotes::shown_at));
    let when = match day {
        Some(at) if at.div_euclid(86_400_000) == crate::clock::now_ms().div_euclid(86_400_000) => {
            tr!("Today").to_owned()
        }
        Some(at) => kit::time_text::date_text(at),
        None => String::new(),
    };
    let session = match volume {
        Some(v) if !when.is_empty() => format!("{when} · {} {v}", tr!("Volume")),
        Some(v) => format!("{} {v}", tr!("Volume")),
        None => when,
    };
    right(ui, relative(caption, 0.57, 1.), &session);
    let area = band(chart, 40., 161.);
    if let Some(bars) = f.bars.as_deref() {
        graph::plot(
            ui,
            area,
            &[graph::Line {
                bars,
                previous: None,
                color: f.color,
                dashed: false,
            }],
            Some(f),
        );
    }
    actions.and_then(|a| detail::action::show_for(ui, button, a, Some(market(hit).key())))
}
