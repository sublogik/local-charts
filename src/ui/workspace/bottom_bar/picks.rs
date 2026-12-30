//! Pinned markets come from the same listings as charts and watchlists.
//! Browsing these rows never subscribes a market.
use super::{labels, strip, *};
use crate::{
    i18n::tr,
    model::bottom_bar::{Block, MAX_PICKS},
    ui::{
        icons::{self, Icon},
        kit, theme,
    },
};
use egui::{Rect, Sense, pos2, vec2};
use local_charts_market_core::market::well_known;
use std::collections::HashSet;

fn ready() -> impl Iterator<Item = InstrumentId> {
    // Names and trading hours come from the market catalog. ZN=F is a
    // Treasury future. Its price must never be presented as a yield.
    use DataSource::*;
    [
        (Yahoo, "^GSPC"),
        (Yahoo, "^NDX"),
        (Yahoo, "^IXIC"),
        (Yahoo, "^DJI"),
        (Yahoo, "ES=F"),
        (Yahoo, "NQ=F"),
        (Yahoo, "^VIX"),
        (Biquote, "DXY"),
        (Yahoo, "EURUSD=X"),
        (Yahoo, "ZN=F"),
        (Yahoo, "ZT=F"),
        (Yahoo, "GC=F"),
        (Yahoo, "CL=F"),
        (Binance, "BTCUSDT"),
        (Binance, "ETHUSDT"),
    ]
    .into_iter()
    .map(|(source, s)| InstrumentId::new(source, s))
    .chain(
        well_known::STOCKS
            .iter()
            .chain(&well_known::ETFS)
            .map(|s| InstrumentId::new(Yahoo, s.ticker)),
    )
}

fn name<'a>(i: &InstrumentId, data: &'a Snapshot) -> &'a str {
    let source = i.source;
    let ticker = i.symbol.as_str();
    if let Some(name) = data
        .names
        .get(&i.key())
        .filter(|n| !n.eq_ignore_ascii_case(ticker))
    {
        return name;
    }
    if let Some(index) = source.index(ticker) {
        return index.name;
    }
    if let Some(contract) = source.contract(ticker) {
        return contract.name;
    }
    if source.is_stock(ticker)
        && let Some(company) = well_known::company(ticker)
    {
        return company;
    }
    match (source, ticker) {
        (DataSource::Biquote, "DXY") => "US Dollar Index",
        (DataSource::Binance, "BTCUSDT") => "Bitcoin",
        (DataSource::Binance, "ETHUSDT") => "Ethereum",
        _ => "",
    }
}

fn options(data: &Snapshot, b: &Block, query: &str) -> Vec<InstrumentId> {
    let query = query.trim().to_lowercase();
    let mut seen = HashSet::new();
    let mut options = b
        .picks
        .iter()
        .cloned()
        .chain(data.charts.iter().cloned())
        .chain(
            data.lists
                .iter()
                .flat_map(|(_, _, list)| list.iter().cloned()),
        )
        .chain(ready())
        .filter(|i| {
            b.kind != Kind::Sessions
                || Hours::for_market(i.source, &i.symbol).is_some()
                || b.picks.contains(i)
        })
        .filter(|i| seen.insert(i.key()))
        .filter(|i| {
            query.is_empty()
                || i.symbol.to_lowercase().contains(&query)
                || name(i, data).to_lowercase().contains(&query)
                || labels::source(i.source).to_lowercase().contains(&query)
        })
        .collect::<Vec<_>>();
    if !query.is_empty() {
        options.sort_by_key(|i| !i.symbol.eq_ignore_ascii_case(&query));
    }
    options
}

enum Edit {
    Toggle(InstrumentId),
    Move(usize, usize),
}

pub(super) fn choose(ui: &mut Ui, b: &mut Block, data: &Snapshot, search: &mut String) {
    let id = ui.scope_id().with(("pick", b.id));
    kit::search_field(
        ui,
        id.with("search"),
        search,
        tr!("Find a symbol or company"),
        ui.available_width(),
    );
    let choices = options(data, b, search);
    let mut edit = None;
    let area = egui::ScrollArea::vertical()
        .id_salt(id)
        .max_height(224.)
        .auto_shrink([false, true])
        .show_rows(ui, 40., choices.len(), |ui, rows| {
            for row in rows {
                let i = &choices[row];
                let position = b.picks.iter().position(|market| market.key() == i.key());
                let picked = position.is_some();
                let enabled = picked || b.picks.len() < MAX_PICKS;
                let (r, response) =
                    ui.allocate_exact_size(vec2(ui.available_width(), 40.), Sense::hover());
                let y = r.center().y;
                let right = r.right() - 13.;
                let x = r.left() + 31.;
                let symbol = i.source.display_symbol(&i.symbol);
                let source = labels::source(i.source);
                let company = name(i, data);
                let info = if company.is_empty() {
                    source.to_owned()
                } else {
                    format!("{company} · {source}")
                };
                let controls = if picked { 76. } else { 28. };
                let click = Rect::from_min_max(r.min, pos2(r.right() - controls, r.bottom()));
                let add = ui.interact(
                    click,
                    id.with(i.key()),
                    if enabled {
                        Sense::click()
                    } else {
                        Sense::hover()
                    },
                );
                let add = crate::ui::accessibility::label(add, format!("{symbol} · {info}"));
                if add.clicked() {
                    edit = Some(Edit::Toggle(i.clone()));
                }
                if response.hovered() || add.hovered() {
                    ui.painter().rect_filled(r, 4., theme::selected_tint(false));
                }
                add.on_hover_text(&info);
                let text = if enabled {
                    theme::text_primary()
                } else {
                    theme::text_tertiary()
                };
                let mark = Rect::from_center_size(pos2(r.left() + 14., y), vec2(21., 21.));
                strip::mark(ui, mark, i);
                let price = data.catalog.get(&i.key()).filter(|q| q.last.is_some());
                let available = click.right() - x;
                let figures = price.filter(|_| available > 215.);
                let company = kit::galley(
                    ui,
                    &info,
                    kit::size::CALLOUT,
                    kit::REGULAR,
                    theme::text_secondary(),
                    f32::INFINITY,
                );
                let spark = figures.is_some_and(|q| q.spark.len() > 1)
                    && available >= company.size().x + 146.;
                let labels = available
                    - if spark {
                        146.
                    } else if figures.is_some() {
                        90.
                    } else {
                        0.
                    };
                for (line, dy, size, color, weight) in [
                    (&symbol, -9., kit::size::BODY, text, kit::SEMIBOLD),
                    (
                        &info,
                        8.,
                        kit::size::CALLOUT,
                        theme::text_secondary(),
                        kit::REGULAR,
                    ),
                ] {
                    let g = kit::galley(ui, line, size, weight, color, labels.max(30.));
                    ui.painter()
                        .galley(pos2(x, y + dy - g.size().y / 2.), g, color);
                }
                if let Some(q) = figures {
                    let c = strip::ink(q.percent.map_or(0, |n| n.total_cmp(&0.) as i8));
                    let value = strip::quote_price(q);
                    let number = if !q.live() {
                        q.status()
                    } else {
                        strip::quote_change(q, crate::model::bottom_bar::Change::Percent)
                    };
                    let ink = if q.delayed {
                        kit::Tone::Warning.text()
                    } else {
                        c
                    };
                    for (line, dy, color) in [(&value, -8., text), (&number, 8., ink)] {
                        let g = kit::galley(ui, line, kit::size::CALLOUT, kit::MEDIUM, color, 82.);
                        ui.painter().galley(
                            pos2(click.right() - g.size().x - 4., y + dy - g.size().y / 2.),
                            g,
                            color,
                        );
                    }
                    if spark {
                        strip::spark(
                            ui,
                            Rect::from_min_size(pos2(click.right() - 142., y - 8.), vec2(48., 16.)),
                            &q.spark,
                            c,
                        );
                    }
                }
                let mut tools = ui.new_child(
                    egui::UiBuilder::new()
                        .id_salt(("choose", row))
                        .max_rect(Rect::from_min_max(pos2(click.right(), r.top()), r.max))
                        .layout(egui::Layout::left_to_right(egui::Align::Center)),
                );
                tools.spacing_mut().item_spacing.x = 3.;
                if let Some(at) = position {
                    for (icon, other, label) in [
                        (Icon::ChevronLeft, at.checked_sub(1), tr!("Move left")),
                        (
                            Icon::ChevronRight,
                            (at + 1 < b.picks.len()).then_some(at + 1),
                            tr!("Move right"),
                        ),
                    ] {
                        if let Some(other) = other {
                            if icons::button(&mut tools, icon, 20., theme::text_secondary(), label)
                                .clicked()
                            {
                                edit = Some(Edit::Move(at, other));
                            }
                        } else {
                            tools.add_space(23.);
                        }
                    }
                }
                if enabled
                    && icons::button(
                        &mut tools,
                        if picked { Icon::Xmark } else { Icon::Plus },
                        20.,
                        text,
                        if picked { tr!("Remove") } else { tr!("Add") },
                    )
                    .clicked()
                {
                    edit = Some(Edit::Toggle(i.clone()));
                }
                ui.painter().hline(
                    r.left()..=right + 10.,
                    r.bottom() + 2.,
                    egui::Stroke::new(1., theme::separator()),
                );
            }
        });
    kit::scroll::fade_page(ui, &area, theme::floating());
    match edit {
        Some(Edit::Toggle(i)) => b.toggle_quote(i),
        Some(Edit::Move(a, other)) => b.picks.swap(a, other),
        None => (),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn company_search_keeps_the_listing_and_ready_picks_use_supported_markets() {
        let mut data = Snapshot::default();
        let market = InstrumentId::new(DataSource::Ibkr, "ALDR");
        data.names.insert(market.key(), "Alder Systems".into());
        data.charts.push(market.clone());
        let mut b = Block::new(Kind::Quotes, 4);
        b.toggle_quote(market.clone());
        assert_eq!(options(&data, &b, "Alder"), vec![market]);
        for (query, expected) in [
            ("Treasury", "ZN=F"),
            ("Nasdaq", "^NDX"),
            ("oil", "CL=F"),
            ("US Dollar Index", "DXY"),
            ("Bitcoin", "BTCUSDT"),
        ] {
            assert!(
                options(&data, &b, query)
                    .iter()
                    .any(|i| i.symbol == expected),
                "{query}"
            );
        }
        for i in ready() {
            if i.source == DataSource::Yahoo {
                assert!(
                    i.source.index(&i.symbol).is_some()
                        || i.source.contract(&i.symbol).is_some()
                        || well_known::company(&i.symbol).is_some(),
                    "{}",
                    i.symbol
                );
            }
        }
    }
}
