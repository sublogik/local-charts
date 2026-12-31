//! The scanner's control strip. Only Run spends a request. The menu,
//! column tabs, moving-average selection and search stay local.
use super::*;
use crate::ui::icons::{self, Icon};
use egui::{Color32, Rect, Response, Sense, Stroke, pos2};
use local_charts_market_core::screener::ALL_MAS;
pub(super) mod pins;
pub(super) mod place;
pub(super) mod snapshot;

pub(super) fn strip(ui: &mut Ui, height: f32) -> Rect {
    ui.allocate_exact_size(vec2(ui.available_width(), height), Sense::hover())
        .0
}

pub(super) fn rule(ui: &Ui, r: Rect) {
    ui.painter()
        .hline(r.x_range(), r.bottom(), Stroke::new(1.0, theme::ink(28)));
}
fn divider(ui: &Ui, x: f32, y: f32) {
    ui.painter()
        .vline(x, (y - 8.0)..=(y + 8.0), Stroke::new(1.0, theme::ink(37)));
}
fn size(ui: &Ui, text: &str, px: f32, weight: f32) -> f32 {
    kit::galley(ui, text, px, weight, theme::text_primary(), f32::INFINITY)
        .size()
        .x
        .ceil()
}
fn icon(ui: &Ui, x: f32, y: f32, px: f32, what: Icon, ink: Color32) {
    icons::paint(
        ui.painter(),
        Rect::from_center_size(pos2(x, y), vec2(px, px)),
        what,
        ink,
    );
}
fn at(left: f32, y: f32, width: f32, height: f32) -> Rect {
    Rect::from_center_size(pos2(left + width / 2.0, y), vec2(width, height))
}
fn hit(ui: &Ui, r: Rect, id: impl std::hash::Hash + std::fmt::Debug, text: &str) -> Response {
    let response = ui
        .interact(r, ui.scope_id().with(id), Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand);
    crate::ui::accessibility::label(response, text)
}
fn hover(ui: &Ui, response: &Response) {
    if response.hovered()
        || response.has_focus()
        || egui::Popup::is_id_open(ui.ctx(), egui::Popup::default_response_id(response))
    {
        ui.painter().rect_filled(response.rect, 5.0, theme::ink(16));
    }
}

fn select(
    ui: &Ui,
    r: Rect,
    id: &str,
    items: &[&str],
    selected: usize,
    large: bool,
    logo: Option<DataSource>,
) -> Option<usize> {
    let current = items[selected];
    let response = hit(ui, r, id, current);
    hover(ui, &response);
    let mut left = r.left() + 8.0;
    if let Some(feed) = logo {
        kit::source_logo::paint(ui, feed, at(left, r.center().y, 16.0, 16.0));
        left += 24.0;
    }
    let color = theme::text_primary();
    let text = kit::galley(
        ui,
        current,
        if large { 16.0 } else { 13.0 },
        if large { kit::SEMIBOLD } else { kit::MEDIUM },
        color,
        (r.right() - left - 23.0).max(4.0),
    );
    let y = r.center().y;
    ui.painter()
        .galley(pos2(left, y - text.size().y * 0.5), text, color);
    icon(
        ui,
        r.right() - 12.0,
        y,
        13.0,
        Icon::ChevronDown,
        theme::text_secondary(),
    );
    let mut choice = None;
    kit::fitted_menu(ui, &response, egui::RectAlign::BOTTOM_START, items, |ui| {
        egui::ScrollArea::vertical()
            .max_height(kit::MENU_MAX_HEIGHT)
            .show(ui, |ui| {
                for (i, name) in items.iter().enumerate() {
                    if kit::menu_item_marked(ui, Icon::Check, name, i == selected) {
                        choice = Some(i);
                        ui.close();
                    }
                }
            });
    });
    choice
}

/// The switch of the extended hours at the right end of `r`. Returns the room left of it.
fn hours(ui: &Ui, r: Rect, prefs: &mut Preferences) -> f32 {
    let y = r.center().y;
    let extended = tr!("Extended hours");
    let width = (size(ui, extended, 13.0, kit::MEDIUM) + 34.0).min(r.width() * 0.36);
    let check = at(r.right() - width, y, width, 30.0);
    let response = hit(ui, check, "extended", extended);
    if response.clicked() {
        prefs.extended = !prefs.extended;
    }
    let mark = at(check.left() + 6.0, y, 14.0, 14.0);
    let fg = theme::text_primary();
    let soft = theme::text_secondary();
    if prefs.extended {
        ui.painter().rect_filled(mark, 3.0, fg);
        icon(
            ui,
            mark.center().x,
            y,
            12.0,
            Icon::Check,
            theme::background(),
        );
    } else {
        ui.painter()
            .rect_stroke(mark, 3.0, Stroke::new(1.0, soft), egui::StrokeKind::Inside);
    }
    let caption = kit::galley(
        ui,
        extended,
        13.0,
        kit::MEDIUM,
        if prefs.extended || response.hovered() {
            fg
        } else {
            soft
        },
        width - 28.0,
    );
    ui.painter().galley(
        pos2(check.left() + 28.0, y - caption.size().y / 2.0),
        caption,
        fg,
    );
    if r.width() >= 465.0 {
        divider(ui, check.left() - 10.0, y);
        return check.left() - r.left() - 22.0;
    }
    check.left() - r.left() - 4.0
}

/// The provider and what it scans, at the right of `r`, and after them the hours unless a menu
/// has those.
fn sources(ui: &Ui, r: Rect, with_hours: bool, prefs: &mut Preferences, data: &Input) {
    let y = r.center().y;
    let remaining = if with_hours {
        hours(ui, r, prefs)
    } else {
        r.width()
    };
    let mut end = r.left() + remaining;
    let mut scope = Vec::with_capacity(3);
    if prefs.source == DataSource::Ibkr {
        scope.push(tr!("US stocks"));
    }
    let custom = scope.len();
    scope.push(tr!("Custom"));
    let watchlist = scope.len();
    if !data.watchlists.is_empty() || prefs.watchlist.is_some() {
        scope.push(tr!("Watchlist"));
    }
    if scope.len() > 1 {
        let now = if prefs.watchlist.is_some() {
            watchlist
        } else if prefs.using_list() {
            custom
        } else {
            0
        };
        let w = (size(ui, scope[now], 13.0, kit::MEDIUM) + 34.0).min(remaining * 0.43);
        if let Some(i) = select(
            ui,
            at(end - w, y, w, 30.0),
            "scope",
            &scope,
            now,
            false,
            None,
        ) {
            if i == watchlist {
                prefs.custom = false;
                prefs.watchlist = data
                    .watchlists
                    .iter()
                    .find(|list| Some(list.id) == data.preferred_watchlist)
                    .or_else(|| data.watchlists.first())
                    .map(|list| list.id);
            } else {
                prefs.watchlist = None;
                prefs.custom = i == custom && prefs.source == DataSource::Ibkr;
            }
            prefs.watchlist_page = 0;
        }
        end -= w + 4.0;
    }
    let names = SOURCES.iter().map(|s| s.display_name()).collect::<Vec<_>>();
    let selected = SOURCES.iter().position(|v| *v == prefs.source).unwrap_or(0);
    let logo = (end - r.left() >= 136.0).then_some(prefs.source);
    let w = (size(ui, names[selected], 13.0, kit::MEDIUM)
        + if logo.is_some() { 56.0 } else { 32.0 })
    .min(end - r.left());
    if let Some(i) = select(
        ui,
        at(end - w, y, w, 30.0),
        "provider",
        &names,
        selected,
        false,
        logo,
    ) && prefs.source != SOURCES[i]
    {
        prefs.source = SOURCES[i];
        prefs.watchlist_page = 0;
    }
}

/// Preview exactly the local symbols the next manual run will request. Picking
/// a different provider or page never sends a history or quote request here.
fn watchlist_preview(ui: &mut Ui, prefs: &mut Preferences, data: &Input) {
    use crate::service::screener::LIMIT;
    use local_charts_market_core::screener::Metric;
    let mut names: Vec<_> = data
        .watchlists
        .iter()
        .map(|list| list.name.as_str())
        .collect();
    let selected = data
        .watchlists
        .iter()
        .position(|list| Some(list.id) == prefs.watchlist)
        .unwrap_or_else(|| {
            names.push(tr!("Unavailable"));
            names.len() - 1
        });
    let bar = strip(ui, 32.0).shrink2(vec2(14.0, 0.0));
    let y = bar.center().y;
    let name_width = (size(ui, names[selected], 13.0, kit::MEDIUM) + 34.0).min(bar.width() * 0.45);
    if let Some(index) = select(
        ui,
        at(bar.left(), y, name_width, 30.0),
        "watchlist",
        &names,
        selected,
        false,
        None,
    ) && let Some(list) = data.watchlists.get(index)
    {
        prefs.watchlist = Some(list.id);
        prefs.watchlist_page = 0;
    }
    let preview = data
        .watchlist
        .filter(|v| Some(v.id) == prefs.watchlist && v.source == prefs.source);
    let mut left = bar.left() + name_width + 8.0;
    let eligible = preview.map_or(0, |v| v.eligible.len());
    let pages = eligible.div_ceil(LIMIT);
    prefs.watchlist_page = prefs.watchlist_page.min(pages.saturating_sub(1));
    if pages > 1 {
        let ranges = (0..pages)
            .map(|page| {
                format!(
                    "{}–{}",
                    page * LIMIT + 1,
                    ((page + 1) * LIMIT).min(eligible)
                )
            })
            .collect::<Vec<_>>();
        let options = ranges.iter().map(String::as_str).collect::<Vec<_>>();
        let width = (size(ui, options[prefs.watchlist_page], 13.0, kit::MEDIUM) + 34.0)
            .min(bar.right() - left);
        if let Some(page) = select(
            ui,
            at(left, y, width, 30.0),
            "watchlist-page",
            &options,
            prefs.watchlist_page,
            false,
            None,
        ) {
            prefs.watchlist_page = page;
        }
        left += width + 8.0;
    }
    let page = preview.map_or(&[][..], |v| v.page(prefs.watchlist_page, LIMIT));
    let status = if page.is_empty() {
        tr!("No eligible US stocks on this feed.").to_owned()
    } else {
        tr!(
            "{eligible} eligible · {skipped} skipped",
            eligible = eligible,
            skipped = preview.map_or(0, |v| v.skipped)
        )
    };
    let area = if bar.right() - left < size(ui, &status, 12.5, kit::MEDIUM) {
        strip(ui, 26.0).shrink2(vec2(20.0, 0.0))
    } else {
        bar.with_min_x(left)
    };
    let preview_text = if page.is_empty() {
        status.clone()
    } else {
        format!("{}    {}", status, page.join(", "))
    };
    ma::label(
        ui,
        area,
        &preview_text,
        false,
        theme::text_secondary(),
        12.5,
        kit::MEDIUM,
    );
    ui.interact(
        area,
        ui.scope_id().with("watchlist-preview"),
        Sense::hover(),
    )
    .on_hover_text(format!(
        "{}  ·  {}\n{}",
        prefs.source.display_name(),
        status,
        page.join(", ")
    ));
    let mut filters = prefs.filters();
    if !page.is_empty() && filters.rule(prefs.preset, Metric::MarketCap).is_some() {
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(20, 4))
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.label(kit::text(
                        tr!("Watchlists have no market caps."),
                        12.5,
                        kit::MEDIUM,
                        theme::text_secondary(),
                    ));
                    if kit::sheet_button(ui, tr!("Remove market cap filter"), false, true).clicked()
                    {
                        filters.set(prefs.preset, Metric::MarketCap, None);
                        prefs.set_filters(filters);
                    }
                });
            });
    }
}

/// Keep Stop available while work is running. A daily file uses its own symbols.
pub(super) fn watchlist_issue(prefs: &Preferences, data: &Input) -> Option<&'static str> {
    use crate::model::screener::Problem;
    if data.busy || data.daily || prefs.watchlist.is_none() {
        return None;
    }
    match prefs.watchlist_symbols(
        crate::service::screener::LIMIT,
        data.watchlist,
        &prefs.filters(),
    ) {
        Err(Problem::WatchlistCap) => Some(tr!(
            "Watchlists have no market caps. Remove the market cap filter to continue."
        )),
        Err(Problem::Watchlist) => Some(tr!("No eligible US stocks on this feed.")),
        _ => None,
    }
}

pub(super) fn header(
    ui: &mut Ui,
    prefs: &mut Preferences,
    data: &Input,
    view: &mut View,
) -> Option<Action> {
    let hidden = &mut view.filters_hidden;
    let bar = strip(ui, 60.0);
    let mut action = None;
    let y = bar.center().y;
    let run = if data.busy {
        tr!("Stop")
    } else if data.stamp > 0 {
        tr!("Refresh")
    } else {
        tr!("Run")
    };
    let fg = theme::text_primary();
    let narrow = bar.width() < place::NARROW;
    let files = (narrow && !data.busy).then_some(data.daily);
    // A narrow dock has no row to spare for the hours.
    let sources_width = bar.width() - 28.0;
    let hours_in_menu = sources_width < 420.0 && !data.daily;
    let hours = hours_in_menu.then_some(&mut prefs.extended);
    let (tools, asked) = place::buttons(ui, bar, &data.spot, files, hours);
    action = asked.or(action);
    // The icon alone says it where the screen's name would have no room left.
    let bare = bar.width() < if data.spot.moves() { 480.0 } else { 440.0 };
    let button_width = if bare {
        36.0
    } else {
        (size(ui, run, 13.0, kit::SEMIBOLD) + 49.0).min(bar.width() * 0.33)
    };
    let r = at(tools - button_width - 8.0, y, button_width, 31.0);
    let blocked = watchlist_issue(prefs, data);
    let button = if let Some(reason) = blocked {
        ui.interact(r, ui.scope_id().with("run"), Sense::hover())
            .on_hover_text(reason)
    } else {
        let button = hit(ui, r, "run", run);
        if bare {
            button.on_hover_text(run)
        } else {
            button
        }
    };
    let fill = if blocked.is_some() {
        theme::ink(34)
    } else if button.hovered() {
        fg.lerp_to_gamma(theme::background(), 0.125)
    } else {
        fg
    };
    ui.painter().rect_filled(r, 6.0, fill);
    let ink = if blocked.is_some() {
        theme::text_secondary()
    } else {
        theme::background()
    };
    icon(
        ui,
        r.left() + 18.0,
        y,
        15.0,
        if data.busy {
            Icon::StopFill
        } else {
            Icon::PlayFill
        },
        ink,
    );
    if !bare {
        ma::label(
            ui,
            r.with_min_x(r.left() + 32.0),
            run,
            false,
            ink,
            13.0,
            kit::SEMIBOLD,
        );
    }
    if blocked.is_none() && button.clicked() {
        action = Some(if data.busy { Action::Stop } else { Action::Run });
    }
    let mut x = bar.left() + 18.0;
    if *hidden {
        let button = hit(ui, at(x - 7.0, y, 30.0, 32.0), "rail-show", tr!("Filters"))
            .on_hover_text(tr!("Filters"));
        hover(ui, &button);
        icon(
            ui,
            x + 8.0,
            y,
            17.0,
            Icon::RectLeft,
            theme::text_secondary(),
        );
        x += 34.0;
        if button.clicked() {
            *hidden = false;
        }
    }
    let csv = if narrow {
        r.with_max_x(r.left())
    } else {
        at(r.left() - 70., y, 60., 30.)
    };
    if !data.busy && !narrow {
        let open = hit(ui, csv, "csv", "CSV");
        hover(ui, &open);
        ma::label(
            ui,
            csv.with_min_x(csv.left() + 8.),
            "CSV",
            false,
            theme::text_secondary(),
            13.,
            kit::MEDIUM,
        );
        icon(
            ui,
            csv.right() - 11.,
            y,
            13.,
            Icon::ChevronDown,
            theme::text_secondary(),
        );
        let popup = egui::Popup::menu(&open)
            .frame(kit::menu_frame())
            .width(270.);
        kit::show_popup(&open, popup, |ui| {
            ui.set_width(270. - kit::MENU_FRAME_MARGIN);
            if kit::menu_item(ui, Icon::List, tr!("Screener export"), true, false) {
                action = Some(Action::Snapshot);
                ui.close();
            }
            kit::field_hint(ui, tr!("One row per symbol. Filter any column locally."));
            ui.add_space(8.);
            kit::menu_separator(ui);
            if kit::menu_item(ui, Icon::ChartLine, tr!("Daily history"), true, false) {
                action = Some(Action::Daily);
                ui.close();
            }
            kit::field_hint(
                ui,
                tr!("Run this preset on daily bars grouped by symbol, oldest first."),
            );
            kit::field_hint(
                ui,
                "symbol, date, open, high, low, close, volume, market_cap",
            );
            if data.daily {
                kit::menu_separator(ui);
                if kit::menu_item(ui, Icon::Xmark, tr!("Close file"), true, false) {
                    action = Some(Action::Unload);
                    ui.close();
                }
            }
        });
    }
    let name = view
        .screens
        .current
        .as_deref()
        .unwrap_or_else(|| preset_name(prefs.preset));
    let (px, spare) = if narrow { (17.0, 26.0) } else { (20.0, 62.0) };
    let available = (csv.left() - x - spare).clamp(1.0, 284.0);
    let caption = kit::galley(ui, name, px, kit::SEMIBOLD, fg, available);
    let end = x + caption.size().x + 21.;
    let trigger = hit(
        ui,
        at(x - 6., y, end - x + 10., 34.),
        "screen-menu",
        tr!("Saved screens"),
    )
    .on_hover_text(tr!("Saved screens"));
    hover(ui, &trigger);
    ui.painter()
        .galley(pos2(x, y - caption.size().y / 2.0), caption, fg);
    icon(
        ui,
        end - 9.,
        y,
        14.,
        Icon::ChevronDown,
        theme::text_secondary(),
    );
    if let Some(menu_action) = view.screens.menu(
        ui,
        &trigger,
        prefs,
        hidden,
        &mut view.desk,
        &mut view.section,
    ) {
        action = Some(menu_action);
    }
    let mut after_title = end;
    if end + 26. <= csv.left() {
        use crate::model::screener::PinnedScreen;
        let pin = view
            .screens
            .current
            .clone()
            .map(PinnedScreen::Saved)
            .unwrap_or(PinnedScreen::Preset(prefs.preset));
        pins::star(ui, prefs, pin, at(end + 2., y, 25., 28.), true, false);
        after_title += 27.;
    }
    if !data.daily
        && let Some(diff) = data.scan_diff
    {
        let plus = format!("+{}", diff.entered.len());
        let minus = format!("−{}", diff.exited.len());
        let pw = size(ui, &plus, 11.5, kit::SEMIBOLD);
        let mw = size(ui, &minus, 11.5, kit::SEMIBOLD);
        let sw = size(ui, " / ", 11.5, kit::REGULAR);
        let unknown = diff.no_previous.len() + diff.no_current.len();
        let uncertain = format!("  ?{unknown}");
        let uw = if unknown > 0 {
            size(ui, &uncertain, 11.5, kit::MEDIUM)
        } else {
            0.0
        };
        let badge_w = pw + sw + mw + uw + 14.0;
        if csv.left() - after_title - 20.0 >= badge_w {
            let badge = at(after_title + 8.0, y, badge_w, 22.0);
            ui.painter().rect_filled(badge, 5.0, theme::ink(14));
            ui.painter().rect_stroke(
                badge,
                5.0,
                Stroke::new(1.0, theme::ink(24)),
                egui::StrokeKind::Inside,
            );
            let mut tx = badge.left() + 7.0;
            let p_color = if diff.entered.is_empty() {
                theme::text_secondary()
            } else {
                theme::WIN
            };
            let m_color = if diff.exited.is_empty() {
                theme::text_secondary()
            } else {
                theme::LOSS
            };
            ma::label(
                ui,
                at(tx, y, pw + 1.0, 20.0),
                &plus,
                false,
                p_color,
                11.5,
                kit::SEMIBOLD,
            );
            tx += pw;
            ma::label(
                ui,
                at(tx, y, sw + 1.0, 20.0),
                " / ",
                false,
                theme::text_tertiary(),
                11.5,
                kit::REGULAR,
            );
            tx += sw;
            ma::label(
                ui,
                at(tx, y, mw + 1.0, 20.0),
                &minus,
                false,
                m_color,
                11.5,
                kit::SEMIBOLD,
            );
            if unknown > 0 {
                ma::label(
                    ui,
                    at(tx + mw, y, uw + 1.0, 20.0),
                    &uncertain,
                    false,
                    theme::text_secondary(),
                    11.5,
                    kit::MEDIUM,
                );
            }
            let preview = |list: &[String]| {
                if list.is_empty() {
                    "—".to_owned()
                } else if list.len() > 20 {
                    format!("{}, …", list[..20].join(", "))
                } else {
                    list.join(", ")
                }
            };
            let mut tip = format!(
                "{}  {}\n{}  {}",
                tr!("Entered"),
                preview(&diff.entered),
                tr!("Exited"),
                preview(&diff.exited)
            );
            if unknown > 0 {
                tip.push_str(&format!(
                    "\n{}  {}\n{}  {}",
                    tr!("No previous result"),
                    preview(&diff.no_previous),
                    tr!("No current result"),
                    preview(&diff.no_current)
                ));
            }
            ui.interact(badge, ui.scope_id().with("scan-diff"), Sense::hover())
                .on_hover_text(tip);
            after_title = badge.right();
        }
    }
    let space = csv.left() - after_title - 28.0;
    if data.daily {
        let row = if space > 260. {
            at(after_title + 14., y, space, 31.)
        } else {
            strip(ui, 35.).shrink2(vec2(18., 0.))
        };
        let leave =
            hit(ui, row, "leave-history", tr!("Close file")).on_hover_text(tr!("Close file"));
        hover(ui, &leave);
        let label = format!("CSV   ·   {}   ×", tr!("Daily history"));
        ma::label(
            ui,
            row.shrink2(vec2(8., 0.)),
            &label,
            false,
            theme::text_secondary(),
            13.,
            kit::MEDIUM,
        );
        if leave.clicked() {
            action = Some(Action::Unload);
        }
    } else if space >= 465.0 {
        sources(
            ui,
            at(after_title + 16.0, y, space, 32.0),
            true,
            prefs,
            data,
        );
    } else {
        let row = strip(ui, 38.0).shrink2(vec2(14.0, 0.0));
        let line = at(
            row.left(),
            row.center().y - 4.0,
            row.width().min(500.0),
            32.0,
        );
        sources(ui, line, !hours_in_menu, prefs, data);
    }
    if prefs.watchlist.is_some() && !data.daily {
        watchlist_preview(ui, prefs, data);
    } else if prefs.using_list() && !data.daily {
        egui::Frame::new().inner_margin(egui::Margin::symmetric(20,6)).show(ui,|ui|{
            let tickers=prefs.lists.entry(prefs.source).or_default();
            let id=ui.scope_id().with("tickers");
            let focus=ui.memory(|m|m.has_focus(id));
            kit::field_frame(focus).show(ui,|ui|{
                let response = kit::plain_field(ui,id,tickers,"NVDA, AMD, MSFT, AAPL",13.0,kit::MEDIUM,ui.available_width());
                if response.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    action = Some(Action::Run);
                }
            });
            kit::field_hint(ui,tr!("Use up to 50 tickers. Add caps in millions (ABC:450) or set the cap filter to 0."));
        });
    }
    action
}
pub(super) mod criteria;
pub(super) use criteria::Desk;
mod rail;
pub(super) use rail::layout;
fn selection(ui: &Ui, r: Rect, mask: &mut u16) {
    let target = tr!("Closest MA");
    let response = hit(ui, r, "sma-choice", target);
    hover(ui, &response);
    let y = r.center().y;
    let fg = theme::text_primary();
    icon(
        ui,
        r.left() + 15.0,
        y,
        15.0,
        Icon::Sliders,
        theme::text_secondary(),
    );
    let caption = format!("SMA  {}", mask.count_ones());
    ma::label(
        ui,
        r.with_min_x(r.left() + 30.0),
        &caption,
        false,
        fg,
        12.5,
        kit::MEDIUM,
    );
    icon(
        ui,
        r.right() - 12.0,
        y,
        12.0,
        Icon::ChevronDown,
        theme::text_secondary(),
    );
    let width = 276.0;
    let popup = egui::Popup::menu(&response)
        .frame(kit::menu_frame())
        .width(width)
        .close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    kit::show_popup(&response, popup, |ui| {
        ui.set_width(width - kit::MENU_FRAME_MARGIN);
        ui.spacing_mut().item_spacing.y = 0.0;
        let head = strip(ui, 38.0);
        ma::label(
            ui,
            head.shrink2(vec2(10.0, 0.0)),
            target,
            false,
            fg,
            14.0,
            kit::SEMIBOLD,
        );
        rule(ui, head);
        criteria::average_grid(ui, mask);
        kit::menu_separator(ui);
        if kit::menu_item_marked(ui, Icon::Check, tr!("All"), *mask == ALL_MAS) {
            *mask = ALL_MAS;
        }
        if kit::menu_item_marked(ui, Icon::Check, tr!("None"), *mask == 0) {
            *mask = 0;
        }
    });
}

fn map_options(ui: &Ui, rect: Rect, prefs: &mut Preferences, extended: bool) {
    use crate::model::screener::{TileColor, TileSize};
    let sizes = [
        TileSize::Equal,
        TileSize::Volume,
        TileSize::Turnover,
        TileSize::MarketCap,
    ];
    let size_names = sizes.map(|s| s.title());
    let colors = [
        TileColor::Change,
        TileColor::Performance,
        TileColor::RelativeVolume,
        TileColor::Gap,
        TileColor::ClosestMa,
        TileColor::PreMarket,
    ];
    let color_names = colors.map(|c| c.title(prefs));
    let color_names = color_names.each_ref().map(String::as_str);
    let n = if extended || prefs.heatmap.color == TileColor::PreMarket {
        6
    } else {
        5
    };
    let by_size = sizes
        .iter()
        .position(|s| *s == prefs.heatmap.size)
        .unwrap_or(0);
    let by_color = colors
        .iter()
        .position(|c| *c == prefs.heatmap.color)
        .unwrap_or(0);
    let room = (rect.width() - 36.) * 0.5;
    let mut x = rect.left();
    for (id, label, items, selected) in [
        ("map-size", tr!("Size"), size_names.as_slice(), by_size),
        ("map-hue", tr!("Color"), &color_names[..n], by_color),
    ] {
        let start = x;
        let w = size(ui, label, 12.0, kit::MEDIUM) + 5.;
        if room >= w + 112. {
            ma::label(
                ui,
                at(x, rect.center().y, w, 28.),
                label,
                false,
                theme::text_secondary(),
                12.,
                kit::MEDIUM,
            );
            x += w;
        }
        let needed = size(ui, items[selected], 13., kit::MEDIUM) + 38.;
        let width = (room - (x - start)).min(needed);
        let r = at(x, rect.center().y, width, 30.);
        if let Some(i) = select(ui, r, id, items, selected, false, None) {
            if id == "map-size" {
                prefs.heatmap.size = sizes[i];
            } else {
                prefs.heatmap.color = colors[i];
            }
        }
        x += width + 4.;
    }
    let r = at(x, rect.center().y, 28., 28.);
    let caption = if prefs.heatmap.alternative_palette {
        tr!("Red and green")
    } else {
        tr!("Purple and gold")
    };
    let button = hit(ui, r, "alternate-map-palette", caption).on_hover_text(caption);
    hover(ui, &button);
    if button.clicked() {
        prefs.heatmap.alternative_palette = !prefs.heatmap.alternative_palette;
    }
    for (i, color) in super::heatmap::palette(prefs.heatmap.alternative_palette)
        .into_iter()
        .enumerate()
    {
        ui.painter().rect_filled(
            at(x + 6. + i as f32 * 9., r.center().y, 7., 13.),
            1.0,
            color,
        );
    }
}

pub(super) fn navigation(ui: &mut Ui, view: &mut View, prefs: &mut Preferences) {
    use table::Section;
    let extended = prefs.extended && !view.daily;
    if !prefs.extended && view.section == Section::Hours {
        view.section = Section::Overview;
    }
    let shown_section = view.shown_section();
    let width = ui.available_width();
    let tab_width = Section::all(extended)
        .map(|s| size(ui, s.name(), 13.0, kit::SEMIBOLD) + 25.0)
        .sum::<f32>();
    let mode = if prefs.heatmap.visible {
        tr!("Table")
    } else {
        tr!("Heatmap")
    };
    let toggle_width = (size(ui, mode, 13., kit::MEDIUM) + 39.).min(width * 0.46);
    let narrow = width < tab_width + 420.0 + toggle_width;
    let row = strip(ui, 44.0);
    let y = row.center().y;
    let toggle = at(row.left() + 9., y, toggle_width, 30.);
    let response = hit(ui, toggle, "screener-mode", mode);
    hover(ui, &response);
    let icon_rect = at(toggle.left() + 7., y, 14., 14.);
    if prefs.heatmap.visible {
        icon(
            ui,
            icon_rect.center().x,
            y,
            15.,
            Icon::TableTool,
            theme::text_secondary(),
        );
    } else {
        let (left, right) = icon_rect.split_left_right_at_fraction(0.51);
        let (top, bottom) = right.split_top_bottom_at_fraction(0.55);
        for rect in [left, top, bottom] {
            ui.painter()
                .rect_filled(rect.shrink(0.6), 1., theme::text_secondary());
        }
    }
    ma::label(
        ui,
        toggle.with_min_x(toggle.left() + 28.),
        mode,
        false,
        theme::text_primary(),
        13.,
        kit::MEDIUM,
    );
    if response.clicked() {
        prefs.heatmap.visible = !prefs.heatmap.visible;
    }
    divider(ui, toggle.right() + 4., y);
    let tab_space = row.with_min_x(toggle.right() + 8.);
    let row_tools = prefs.heatmap.visible;
    if row_tools {
        if width >= 840. {
            map_options(
                ui,
                tab_space.with_max_x(row.right() - (width * 0.17).clamp(146., 244.) - 196.),
                prefs,
                extended,
            );
        } else {
            let opts = strip(ui, 36.);
            map_options(ui, opts.shrink2(vec2(8., 0.)), prefs, extended);
        }
    }
    let separate_tools = width < 430. + toggle_width;
    if !row_tools && narrow {
        let items = Section::all(extended).collect::<Vec<_>>();
        let names = items.iter().map(|s| s.name()).collect::<Vec<_>>();
        let i = items.iter().position(|s| *s == shown_section).unwrap_or(0);
        if let Some(n) = select(
            ui,
            at(
                tab_space.left(),
                y,
                if separate_tools {
                    (tab_space.width() - 10.).min(178.)
                } else {
                    (tab_space.width() - 323.).clamp(88.0, 178.0)
                },
                30.0,
            ),
            "column-set",
            &names,
            i,
            false,
            None,
        ) {
            view.section = items[n];
            view.sort.reset(view.section);
        }
    } else if !row_tools {
        let mut x = tab_space.left() + 12.0;
        for tab in Section::all(extended) {
            let name = tab.name();
            let w = size(ui, name, 13.0, kit::SEMIBOLD);
            let r = at(x - 6.0, y, w + 12.0, 38.0);
            let response = hit(ui, r, ("view", tab), name);
            if response.clicked() {
                view.section = tab;
                view.sort.reset(tab);
            }
            let chosen = shown_section == tab;
            let color = if chosen || response.hovered() {
                theme::text_primary()
            } else {
                theme::text_secondary()
            };
            ma::label(
                ui,
                r.with_min_x(x),
                name,
                false,
                color,
                13.0,
                if chosen { kit::SEMIBOLD } else { kit::MEDIUM },
            );
            if chosen {
                ui.painter()
                    .hline(x..=x + w, row.bottom() - 1.0, Stroke::new(2.0, color));
            }
            x += w + 25.0;
        }
    }
    let tools = if separate_tools { strip(ui, 36.0) } else { row };
    let tools = tools.with_max_x(tools.right() - 34.0);
    let plus = at(tools.right() - 12., tools.center().y, 30., 30.);
    let add = hit(ui, plus, "column-menu", tr!("Add column")).on_hover_text(tr!("Add column"));
    hover(ui, &add);
    icon(
        ui,
        plus.center().x,
        plus.center().y,
        15.,
        Icon::Plus,
        theme::text_secondary(),
    );
    if add.clicked() || view.screens.opening_columns() {
        prefs.heatmap.visible = false;
    }
    view.screens
        .column_menu(ui, &add, prefs, shown_section, extended);
    let search_width = (width * 0.17)
        .clamp(146.0, 244.0)
        .min((width - 171.0).max(60.));
    let field = at(
        tools.right() - 20.0 - search_width,
        tools.center().y,
        search_width,
        26.0,
    );
    let mut child = ui.new_child(egui::UiBuilder::new().max_rect(field));
    kit::search_field(
        &mut child,
        ui.scope_id().with("search"),
        &mut view.query,
        tr!("Search symbol"),
        search_width,
    );
    selection(
        ui,
        at(field.left() - 115.0, tools.center().y, 103.0, 30.0),
        &mut prefs.selected_mas,
    );
    rule(ui, tools.with_max_x(tools.right() + 34.0));
    if !view.daily {
        view.sort.prepare(shown_section, prefs, extended);
    }
}

pub(super) fn footer(
    ui: &Ui,
    r: Rect,
    view: &mut View,
    prefs: &Preferences,
    data: &Input,
    displayed: &[&Row],
    changed: bool,
) {
    let y = r.center().y;
    let fg = theme::text_primary();
    let secondary = theme::text_secondary();
    ui.painter()
        .hline(r.x_range(), r.top(), Stroke::new(1.0, theme::ink(30)));
    let count = format!("{}  {}", tr!("Results"), displayed.len());
    let x = r.left() + 20.0;
    let w = size(ui, &count, 12.5, kit::SEMIBOLD);
    ma::label(
        ui,
        at(x, y, w + 2.0, 24.0),
        &count,
        false,
        fg,
        12.5,
        kit::SEMIBOLD,
    );
    let mut end = r.right() - 20.0;
    if !displayed.is_empty() {
        let recent = view.copied.is_some_and(|at| at.elapsed().as_secs() < 2);
        let text = if recent {
            tr!("Copied")
        } else {
            tr!("Copy tickers")
        };
        let width = size(ui, text, 12.5, kit::MEDIUM) + 36.0;
        let control = hit(ui, at(end - width + 6.0, y, width, 30.0), "copy", text);
        hover(ui, &control);
        let color = if control.hovered() { fg } else { secondary };
        icon(
            ui,
            control.rect.left() + 14.0,
            y,
            15.0,
            if recent { Icon::Check } else { Icon::CopyDoc },
            color,
        );
        ma::label(
            ui,
            control.rect.with_min_x(control.rect.left() + 28.0),
            text,
            false,
            color,
            12.5,
            kit::MEDIUM,
        );
        if control.clicked() {
            let symbols = displayed
                .iter()
                .map(|row| row.stock.ticker.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            ui.ctx().copy_text(symbols);
            view.copied = Some(std::time::Instant::now());
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_secs(2));
        }
        end -= width + 14.0;
    }
    let mut messages = Vec::new();
    if !changed && data.daily && data.stamp > 0 {
        messages.push(format!("CSV   ·   {} / {}", data.checked, data.total));
    } else if !changed && data.stamp > 0 {
        let time = (data.stamp + session::eastern_offset_ms(data.stamp))
            .div_euclid(60_000)
            .rem_euclid(1440);
        messages.push(format!(
            "{} / {}   ·   {:02}:{:02} ET",
            data.checked,
            data.total,
            time / 60,
            time % 60
        ));
    }
    if !changed && data.busy {
        messages.push(if data.pending_averages > 0 && data.checked == data.total {
            format!("SMA  ·  {}", data.pending_averages)
        } else {
            tr!("Loading…").to_owned()
        });
    }
    if !changed && data.unavailable > 0 {
        messages.push(format!("{}  {}", tr!("Unavailable"), data.unavailable));
    }
    if !changed && data.missing_extended > 0 {
        messages.push(format!(
            "{}  ·  {}  {}",
            tr!("Extended hours"),
            tr!("Unavailable"),
            data.missing_extended
        ));
    }
    if !prefs.using_list() && !data.daily {
        messages.push(tr!("Up to 50 IBKR candidates per scan").to_owned());
    }
    let left = x + w + 29.0;
    if end > left + 42.0 && !messages.is_empty() {
        divider(ui, x + w + 14.0, y);
        let caption = messages.join("    ·    ");
        let color = if !changed && data.unavailable + data.missing_extended > 0 {
            kit::ORANGE
        } else {
            secondary
        };
        let status = |text: &str| kit::galley(ui, text, 12.0, kit::REGULAR, color, end - left);
        let mut galley = status(&caption);
        if galley.elided && !prefs.using_list() {
            // Keep the provider ceiling distinct from scan progress. The tooltip
            // retains the full explanation and timestamp even in a narrow dock.
            messages.pop();
            let limit = crate::service::screener::LIMIT;
            messages.insert(0, format!("{} ≤ {limit}", prefs.source.watchlist_slug()));
            galley = status(&messages.join("  ·  "));
            if galley.elided && !changed && !data.daily && data.stamp > 0 {
                messages[1] = format!("{} / {}", data.checked, data.total);
                galley = status(&messages.join("  ·  "));
            }
        }
        ui.painter()
            .galley(pos2(left, y - galley.size().y * 0.5), galley, color);
        ui.interact(
            at(left, y, end - left, 30.0),
            ui.scope_id().with("scan-status"),
            Sense::hover(),
        )
        .on_hover_text(if !changed && !data.unresolved.is_empty() {
            format!(
                "{caption}\n{}  {}",
                tr!("Unavailable"),
                data.unresolved.join(", ")
            )
        } else {
            caption
        });
    }
    if !changed && data.busy && data.total > 0 {
        let fraction = (data.checked as f32 / data.total as f32).min(1.0);
        ui.painter().hline(
            r.left()..=r.left() + r.width() * fraction,
            r.top(),
            Stroke::new(1.5, fg),
        );
    }
}
