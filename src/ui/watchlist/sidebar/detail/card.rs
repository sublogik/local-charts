//! The price is always the regular mark. An extended session has its own
//! amount, time and label below it.
use super::*;
use crate::model::PriceFormat;
use crate::ui::kit::time_text::{clock_time_seconds, date_time_text};

pub(super) fn collapsed(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    item: &WatchlistInstrument,
    input: &WatchlistSidebarInput,
    actions: &mut Vec<WatchlistAction>,
) {
    let r = band(ui, 32.);
    hairline(ui, r);
    let portfolio = item.card.is_some();
    let hint = if portfolio {
        tr!("Portfolio")
    } else {
        tr!("Show Details")
    };
    let response = accessibility::label(
        ui.interact(r, ui.scope_id().with("open-company"), Sense::click()),
        hint,
    )
    .on_hover_cursor(egui::CursorIcon::PointingHand);
    let icon = if portfolio {
        Icon::ArrowUpRight
    } else {
        Icon::ChevronUp
    };
    icons::paint(ui.painter(), slot(r, 0, 16.), icon, theme::text_secondary());
    let room = r.with_max_x(r.right() - 22.);
    if portfolio {
        text(
            ui,
            room,
            item.shown_name(),
            12.,
            theme::text_primary(),
            false,
        );
    } else {
        let q = (input.quote)(&item.instrument);
        let id = &item.instrument;
        let format = PriceFormat::quoted(id.source, &id.symbol);
        let last = quote::last_text(q.as_ref(), Some(id.source), format);
        let status = rows::status_text(
            q.as_ref(),
            WatchlistSortKey::Last,
            crate::clock::now_ms(),
            id.source.data_delay(&id.symbol).is_some(),
        );
        // Keep status on its own line even when a long name uses up the
        // entire gap before the price.
        let identity = state.look.company.identity;
        let show_status = identity.status
            || !rows::is_live(q.as_ref(), id.source.data_delay(&id.symbol).is_some());
        let top = if show_status {
            room.with_max_y(r.center().y + 1.)
        } else {
            room
        };
        let price = text(
            ui,
            top.with_min_x(top.center().x),
            &last,
            12.,
            theme::text_primary(),
            true,
        );
        let symbol = identity.primary(item);
        text(
            ui,
            top.with_max_x(price.left() - 5.),
            &symbol,
            12.,
            theme::text_primary(),
            false,
        );
        if show_status {
            text(
                ui,
                room.with_min_y(top.bottom()),
                &status,
                10.,
                theme::text_secondary(),
                false,
            );
        }
        response.clone().on_hover_text(status);
    }
    if response.clicked() {
        if portfolio {
            actions.push(WatchlistAction::OpenPortfolio);
        } else {
            state.set_shows_detail(true);
        }
    }
}

pub(super) fn header(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    card: &Card<'_>,
    list: Option<&Watchlist>,
    actions: &mut Vec<WatchlistAction>,
) {
    let id = card.id();
    let item = card.reading.item;
    let identity = state.look.company.identity;
    let height = if card.slim {
        32.
    } else if identity.subtitle {
        43.
    } else {
        35.
    };
    let r = band(ui, f32::from(identity.min_height()).max(height));
    let slim = card.slim || r.width() < 217.;
    let side = if slim { 21. } else { 25. };
    let pinned = state.pinned.is_some();
    let more = icon(
        ui,
        "company-options",
        slot(r, 0, side),
        Icon::Ellipsis,
        tr!("More"),
        false,
    );
    let pin = if pinned { Icon::PinFill } else { Icon::Pin };
    let pin_title = if pinned {
        tr!("Unpin company")
    } else {
        tr!("Pin company")
    };
    let mut toggle = icon(ui, "pin-company", slot(r, 1, side), pin, pin_title, pinned).clicked();
    let mut end = slot(r, 1, side).left() - 2.;
    if !slim && let Some(list) = list {
        if icon(
            ui,
            "company-settings",
            slot(r, 2, side),
            Icon::Sliders,
            tr!("Company blocks"),
            false,
        )
        .clicked()
        {
            state.editor.open(list.id, editor::Sheet::Company);
        }
        end = slot(r, 2, side).left() - 2.;
    }
    let mut choices = vec![
        (Icon::ChartLine, tr!("Open in Focused Chart")),
        (Icon::ArrowUpRightSquare, tr!("Open in New Tab")),
        (pin, pin_title),
    ];
    if list.is_some() {
        choices.push((Icon::Sliders, tr!("Company blocks")));
    }
    if card.company.is_some() {
        choices.push((Icon::BarChart, tr!("Financial overview")));
    }
    if card.can_alert() {
        choices.push((Icon::BellPlus, tr!("Create Price Alert…")));
    }
    choices.push((Icon::ChevronDown, tr!("Hide details")));
    let labels: Vec<_> = choices.iter().map(|(_, label)| *label).collect();
    kit::fitted_menu(ui, &more, egui::RectAlign::BOTTOM_END, &labels, |ui| {
        for (glyph, label) in choices {
            if kit::menu_item(ui, glyph, label, true, false) {
                match glyph {
                    Icon::ChartLine => actions.push(WatchlistAction::Open(item.clone())),
                    Icon::ArrowUpRightSquare => {
                        actions.push(WatchlistAction::OpenInNewTab(item.clone()))
                    }
                    Icon::Pin | Icon::PinFill => toggle = true,
                    Icon::Sliders => {
                        if let Some(list) = list {
                            state.editor.open(list.id, editor::Sheet::Company);
                        }
                    }
                    Icon::BarChart => state.company.overview = true,
                    Icon::BellPlus => actions.push(WatchlistAction::CreateAlert(item.clone())),
                    _ => {
                        state.set_shows_detail(false);
                        state.stock.list_folded = false;
                    }
                }
                ui.close();
            }
        }
    });
    if toggle {
        state.pinned = (!pinned).then(|| item.clone());
    }
    let mut room = r.with_max_x(end);
    if identity.logo {
        let size = f32::from(identity.logo_size).min((room.width() - 40.).max(12.));
        let logo =
            Rect::from_center_size(pos2(r.left() + size / 2., r.center().y), Vec2::splat(size));
        rows::paint_logo(ui, ui.painter(), logo, item, 1.);
        room.min.x = logo.right() + 6.;
    }
    if identity.flag
        && let Some(flag) = card.reading.input.flags.get(&card.reading.key)
    {
        let mark = Rect::from_center_size(pos2(r.left() - 5., r.center().y), vec2(4., 15.));
        ui.painter().rect_filled(mark, 1., style::flag_color(*flag));
        ui.interact(mark, ui.scope_id().with("company-flag"), Sense::hover())
            .on_hover_text(flag.title());
    }
    identity.paint(
        ui,
        room,
        &card.reading,
        card.company.as_ref(),
        crate::ui::watchlist::identity::Place::Company {
            pinned,
            chart: state.look.company.chart,
        },
        1.,
    );
    let title = card.symbol();
    let venue = id.source.name_beside(&id.symbol);
    let full = card
        .company
        .as_ref()
        .and_then(Company::name)
        .unwrap_or(item.shown_name());
    ui.interact(room, ui.scope_id().with("company-title"), Sense::hover())
        .on_hover_text(format!("{title} · {venue}\n{full}"));
    price(ui, card);
    stamp(ui, card, identity.status);
    ui.add_space(3.);
}

fn price(ui: &mut Ui, card: &Card<'_>) {
    let id = card.id();
    let q = card.reading.quote;
    let format = PriceFormat::quoted(id.source, &id.symbol);
    let last = quote::last_text(q, Some(id.source), format);
    let change = quote::change_text(q, Some(id.source), format);
    let percent = quote::percent_text(q, Some(id.source));
    let moved = if change == quote::MISSING || card.slim {
        percent
    } else {
        format!("{change}   {percent}")
    };
    let color = match quote::direction(q) {
        quote::Direction::Up => theme::up(),
        quote::Direction::Down => theme::down(),
        _ => theme::text_secondary(),
    };
    let r = band(ui, if card.slim { 24. } else { 29. });
    let slim = card.slim || r.width() < 198.;
    let size = if slim { 18. } else { 23. };
    let price_width = if q.is_some_and(|q| q.shown().change_percent.is_some()) {
        r.width() * 0.60
    } else {
        r.width()
    };
    let price = kit::galley_fitted(
        ui,
        &last,
        size,
        kit::SEMIBOLD,
        theme::text_primary(),
        price_width,
    );
    let x = r.left() + price.size().x;
    ui.painter_at(r).galley(
        pos2(r.left(), r.center().y - price.size().y * 0.5),
        price,
        theme::text_primary(),
    );
    let mut start = x + 4.;
    let currency = id.source.price_currency(&id.symbol);
    if !slim
        && !currency.is_empty()
        && q.is_some_and(|q| q.shown().last.is_some())
        && r.right() - start > 108.
    {
        let unit = text(
            ui,
            r.with_min_x(start).with_max_x(start + 38.),
            &currency,
            10.5,
            theme::text_secondary(),
            false,
        );
        start = unit.right() + 6.;
    }
    if moved != quote::MISSING {
        text(
            ui,
            r.with_min_x(start),
            &moved,
            if slim { 11. } else { 12. },
            color,
            true,
        );
    }
    let basis = q
        .and_then(|q| q.change_basis)
        .map_or("", |basis| basis.label());
    ui.interact(r, ui.scope_id().with("price"), Sense::hover())
        .on_hover_text(format!("{last} {currency}   {moved}\n{basis}"));
}

fn stamp(ui: &mut Ui, card: &Card<'_>, show_live: bool) {
    let id = card.id();
    let q = card.reading.quote;
    let delay = id.source.data_delay(&id.symbol);
    let word = rows::status_word(q, delay.is_some());
    let now = crate::clock::now_ms();
    let full = rows::status_text(q, WatchlistSortKey::Last, now, delay.is_some());
    let r = band(ui, 18.);
    let late = delay.is_some() || q.is_some_and(rows::delayed);
    let tint = if late {
        theme::ORANGE
    } else {
        rows::status_color(q)
    };
    let show_status = show_live || !rows::is_live(q, delay.is_some());
    if show_status {
        ui.painter()
            .circle_filled(pos2(r.left() + 3., r.center().y), 2.4, tint);
    }
    let time = q.and_then(|q| q.extended.map(|e| e.regular_close_ms).or(q.timestamp_ms));
    let at = time.or_else(|| q?.delivery.map(|d| d.received_at_ms));
    let head = r.with_min_x(r.left() + 10.);
    let mut right = head.right();
    let mut tooltip = full;
    if let Some(at) = at {
        let offset = crate::service::system::timezone::local_utc_offset_secs(at);
        let stamp = clock_time_seconds(Some(at));
        let clock = if time.is_none() {
            tr!("Received {time}", time = stamp)
        } else {
            stamp
        };
        let width = kit::galley(
            ui,
            &clock,
            10.5,
            kit::REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        )
        .size()
        .x;
        let label_width = kit::galley(
            ui,
            &word,
            10.5,
            kit::REGULAR,
            theme::text_secondary(),
            f32::INFINITY,
        )
        .size()
        .x;
        let area = if show_status && width + label_width + 5. > head.width() {
            band(ui, 16.)
        } else {
            head.with_min_x(head.right() - width - 1.)
        };
        let label = text(ui, area, &clock, 10.5, theme::text_secondary(), true);
        if area.top() == head.top() {
            right = label.left() - 4.;
        }
        tooltip.push_str(&format!("\n{} {}", date_time_text(at, offset), gmt(offset)));
    } else if q.is_some_and(|q| q.shown().last.is_some()) {
        let line = band(ui, 16.);
        text(
            ui,
            line,
            tr!("Quote time unknown"),
            10.5,
            theme::text_secondary(),
            false,
        );
    }
    if show_status {
        text(
            ui,
            head.with_max_x(right),
            &word,
            10.5,
            theme::text_secondary(),
            false,
        );
    }
    if let Some(delay) = delay {
        tooltip.push_str(&format!("\n{}", crate::model::labels::data_delay(delay)));
    }
    ui.interact(r, ui.scope_id().with("time"), Sense::hover())
        .on_hover_text(tooltip);
}

fn gmt(seconds: i64) -> String {
    let sign = if seconds < 0 { "−" } else { "+" };
    let minutes = seconds.unsigned_abs() / 60;
    match (minutes / 60, minutes % 60) {
        (0, 0) => "GMT".into(),
        (hours, 0) => format!("GMT{sign}{hours}"),
        (hours, rest) => format!("GMT{sign}{hours}:{rest:02}"),
    }
}

pub(super) fn session(ui: &mut Ui, card: &Card<'_>) {
    if let Some(extended) = card.reading.quote.and_then(|q| q.extended) {
        let glyph = Icon::of_session(extended.session);
        let r = band(ui, 19.);
        let color = theme::extended_session(extended.session);
        icons::paint(
            ui.painter(),
            Rect::from_center_size(r.left_center() + vec2(6., 0.), Vec2::splat(12.)),
            glyph,
            color,
        );
        let at = extended.timestamp_ms;
        let time = text(
            ui,
            r.with_min_x(r.center().x),
            &clock_time_seconds(Some(at)),
            10.5,
            theme::text_secondary(),
            true,
        );
        text(
            ui,
            r.with_min_x(r.left() + 15.).with_max_x(time.left() - 4.),
            crate::model::labels::extended_session(extended.session),
            11.,
            color,
            false,
        );
        let offset = crate::service::system::timezone::local_utc_offset_secs(at);
        ui.interact(r, ui.scope_id().with("extended-time"), Sense::hover())
            .on_hover_text(format!("{} {}", date_time_text(at, offset), gmt(offset)));
        let r = band(ui, 21.);
        let (change, percent) = extended.change();
        let format = PriceFormat::quoted(card.id().source, &card.id().symbol);
        let amount = text(
            ui,
            r.with_max_x(r.center().x),
            &format.format(extended.price),
            13.,
            theme::text_primary(),
            false,
        );
        let value = if r.width() < 184. {
            format!("{percent:+.2}%")
        } else {
            format!(
                "{}{}   {percent:+.2}%",
                if change >= 0. { "+" } else { "" },
                format.format(change)
            )
        };
        text(
            ui,
            r.with_min_x(amount.right() + 4.),
            &value,
            11.,
            prices::direction(change),
            true,
        );
    }
    if let Some(note) = card
        .reading
        .quote
        .and_then(|q| q.note.as_deref())
        .filter(|s| !s.trim().is_empty())
    {
        caption(ui, note);
    }
    if !card.slim
        && let Some(industry) = card.company.as_ref().and_then(Company::industry)
    {
        caption(ui, industry);
    }
}

pub(super) fn footer(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    card: &Card<'_>,
    actions: &mut Vec<WatchlistAction>,
) {
    let r = band(ui, 30.);
    hairline(ui, r);
    if icon(
        ui,
        "hide",
        slot(r, 0, 24.),
        Icon::ChevronDown,
        tr!("Hide details"),
        false,
    )
    .clicked()
    {
        state.set_shows_detail(false);
        state.stock.list_folded = false;
    }
    let folded = state.stock.list_folded;
    if icon(
        ui,
        "expand",
        slot(r, 1, 24.),
        if folded {
            Icon::Restore
        } else {
            Icon::Maximize
        },
        if folded {
            tr!("Show watchlist")
        } else {
            tr!("Company only")
        },
        false,
    )
    .clicked()
    {
        state.stock.list_folded = !folded;
    }
    let mut right = slot(r, 1, 24.).left();
    if card.can_alert() {
        right -= 24.;
        if icon(
            ui,
            "alert",
            slot(r, 2, 24.),
            Icon::BellPlus,
            tr!("Create Price Alert…"),
            false,
        )
        .clicked()
        {
            actions.push(WatchlistAction::CreateAlert(card.reading.item.clone()));
        }
    }
    let label = if card.company.is_some() {
        tr!("Financials")
    } else {
        tr!("Open in New Tab")
    };
    let size = kit::galley(
        ui,
        label,
        10.5,
        kit::REGULAR,
        theme::text_secondary(),
        f32::INFINITY,
    )
    .size()
    .x;
    if link(ui, r.with_max_x((r.left() + size).min(right - 6.)), label) {
        actions.push(if card.company.is_some() {
            card.financials(Place::page(Page::Overview))
        } else {
            WatchlistAction::OpenInNewTab(card.reading.item.clone())
        });
    }
}

pub(super) fn overview(
    ui: &mut Ui,
    state: &mut WatchlistSidebarState,
    card: &Card<'_>,
    actions: &mut Vec<WatchlistAction>,
) {
    let Some(company) = card.company.as_ref() else {
        state.company.overview = false;
        return;
    };
    let ctx = ui.ctx();
    let window = kit::sheet::window_id(ctx, Id::unique("financial-overview"));
    let width = (ctx.content_rect().width() - 32.).clamp(216., 430.);
    let (done, escape) = kit::sheet::show_escapable(ctx, window, width, |ui| {
        let title = band(ui, 38.);
        text(
            ui,
            title.with_max_x(title.right() - 27.),
            &card.symbol(),
            14.,
            theme::text_primary(),
            false,
        );
        let close = icon(
            ui,
            "close",
            slot(title, 0, 25.),
            Icon::Xmark,
            tr!("Close"),
            false,
        )
        .clicked();
        let request = egui::ScrollArea::vertical()
            .max_height((ctx.content_rect().height() - 110.).max(120.))
            .show(ui, |ui| {
                summary::show(
                    ui,
                    &mut state.company.summary,
                    &summary::Input {
                        snapshot: company.snapshot,
                        price: company.price,
                        today: company.today,
                    },
                )
            })
            .inner;
        match request {
            Some(summary::Asked::Financials(place)) => actions.push(card.financials(place)),
            Some(summary::Asked::SecSettings) => actions.push(WatchlistAction::OpenSecSettings),
            None => {}
        }
        close || request.is_some()
    });
    state.company.overview = !(done || escape);
}
