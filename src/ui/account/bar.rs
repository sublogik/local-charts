//! The bar of the account pages, on the shared flat bar: which page and which account on the left;
//! how the page is shown, reading it again, its settings and the privacy eye on the right.

use super::list::Column;
use super::{Look, Page, Room, Wish, orders, positions, set_hidden, summary, trades};
use crate::host::account::{AccountHost, Choices};
use crate::i18n::{tr, tr_c};
use crate::trading::ibkr::snapshot::State;
use crate::trading::ibkr::standing::{AccountId, Standing};
use crate::ui::icons::Icon;
use crate::ui::kit::bar::{self, Button, Item};
use crate::ui::kit::{self, header_controls};
use eframe::egui::{self, Response, Ui};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Act {
    Again,
    FetchFlex,
    Settings,
    Privacy,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
enum Menu {
    Page,
    Account,
    View,
    /// A narrow bar has one button for everything but the eye.
    More,
}

/// Below this the buttons would run into the names of the page and the account.
const NARROW: f32 = 560.0;

type BarButton = Button<Act, Menu>;

fn has_flex(look: &Look) -> bool {
    look.page == Page::Trades && look.view.flex.settings.is_ready()
}

fn can_read(look: &Look) -> bool {
    let reads = matches!(look.view.state, State::Connecting | State::Confirming);
    look.view.choices.is_on && !reads
}

/// What the buttons of a wide bar do, for the menu of a narrow one, and whether each can now.
fn acts(look: &Look) -> Vec<(Act, Icon, &'static str, bool)> {
    let mut acts = Vec::new();
    if has_flex(look) {
        acts.push((
            Act::FetchFlex,
            Icon::Download,
            tr!("Fetch a Flex report of past trades"),
            !look.view.flex.is_running,
        ));
    }
    acts.push((
        Act::Again,
        Icon::Repeat,
        tr!("Read everything again"),
        can_read(look),
    ));
    acts.push((Act::Settings, Icon::Gear, tr!("Account settings"), true));
    acts
}

fn account_label(look: &Look, account: &AccountId) -> String {
    let number = look.mask.account(account);
    match look.view.standings.of(account) {
        Some(Standing::Live) => tr!("{account}, live", account = number),
        Some(Standing::Paper) => tr!("{account}, paper", account = number),
        None => number,
    }
}

fn items(
    look: &Look,
    chosen: Option<&AccountId>,
    is_narrow: bool,
) -> (Vec<Item<Act, Menu>>, Vec<Item<Act, Menu>>) {
    let mut page = BarButton::new("account-page", tr!("Choose a page"))
        .icon(look.page.icon())
        .label(look.page.title())
        .with_menu(Menu::Page)
        .chevron();
    page.keep_label = true;
    let mut left = vec![Item::Button(page)];
    if let Some(first) = look.accounts.first() {
        let label = match chosen {
            Some(account) if look.accounts.contains(account) => account_label(look, account),
            _ if look.accounts.len() == 1 => account_label(look, first),
            _ => tr!("All accounts").to_owned(),
        };
        let mut account = BarButton::new("account-choice", tr!("Choose an account"))
            .label(label)
            .with_menu(Menu::Account)
            .chevron();
        account.keep_label = true;
        left.push(Item::Button(account));
    }
    let mut right = Vec::new();
    if is_narrow {
        right.push(Item::Button(
            BarButton::new("account-more", tr!("More"))
                .icon(Icon::Ellipsis)
                .busy(look.view.flex.is_running)
                .with_menu(Menu::More),
        ));
    } else {
        if has_flex(look) {
            right.push(Item::Button(
                BarButton::new("account-flex", tr!("Fetch a Flex report of past trades"))
                    .icon(Icon::Download)
                    .enabled(!look.view.flex.is_running)
                    .busy(look.view.flex.is_running)
                    .on_click(Act::FetchFlex),
            ));
        }
        if look.page != Page::Balances {
            right.push(Item::Button(
                BarButton::new("account-view", tr!("Choose what is shown"))
                    .icon(Icon::Sliders)
                    .with_menu(Menu::View),
            ));
        }
        right.push(Item::Button(
            BarButton::new("account-again", tr!("Read everything again"))
                .icon(Icon::Repeat)
                .enabled(can_read(look))
                .on_click(Act::Again),
        ));
        right.push(Item::Button(
            BarButton::new("account-settings", tr!("Account settings"))
                .icon(Icon::Gear)
                .on_click(Act::Settings),
        ));
    }
    right.push(Item::Separator);
    right.push(Item::Button(
        BarButton::new(
            "account-privacy",
            if look.mask.0 {
                tr!("Show amounts and account numbers")
            } else {
                tr!("Hide amounts and account numbers")
            },
        )
        .icon(if look.mask.0 {
            Icon::EyeSlash
        } else {
            Icon::Eye
        })
        .active(look.mask.0)
        .on_click(Act::Privacy),
    ));
    (left, right)
}

pub fn show(
    ui: &mut Ui,
    host: &AccountHost,
    look: &Look,
    page: &mut Page,
    chosen: &mut Option<AccountId>,
) -> Option<Wish> {
    let is_narrow = ui.available_width() < NARROW;
    let (left, right) = items(look, chosen.as_ref(), is_narrow);
    let mut more = None;
    let mut actions = bar::show(ui, &left, &right, |ui, menu, response, _| match menu {
        Menu::Page => page_menu(ui, response, page),
        Menu::Account => account_menu(ui, response, look, chosen),
        Menu::View => {
            view_menu(ui, response, host, look, &[]);
        }
        Menu::More => more = view_menu(ui, response, host, look, &acts(look)),
    });
    actions.extend(more);
    let mut wish = None;
    for action in actions {
        match action {
            Act::Again => host.look_again(),
            Act::FetchFlex => host.fetch_flex(),
            Act::Settings => wish = Some(Wish::Settings),
            Act::Privacy => set_hidden(host, !look.mask.0),
        }
    }
    wish
}

fn page_menu(ui: &Ui, response: &Response, page: &mut Page) {
    let labels = Page::ALL.map(Page::title);
    kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_START, &labels, |ui| {
        for choice in Page::ALL {
            if header_controls::choice(ui, choice.title(), choice == *page) {
                *page = choice;
            }
        }
    });
}

fn account_menu(ui: &Ui, response: &Response, look: &Look, chosen: &mut Option<AccountId>) {
    let mut all: Vec<AccountId> = look.view.snapshot.accounts.clone();
    if all.is_empty() {
        all = look
            .view
            .standings
            .known()
            .map(|(account, _)| account.clone())
            .collect();
    }
    let everything = tr!("All accounts");
    let mut labels = vec![everything.to_owned()];
    labels.extend(all.iter().map(|account| account_label(look, account)));
    kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_START, &labels, |ui| {
        if header_controls::choice(ui, everything, chosen.is_none()) {
            *chosen = None;
        }
        for (account, label) in all.iter().zip(&labels[1..]) {
            if header_controls::choice(ui, label, chosen.as_ref() == Some(account)) {
                *chosen = Some(account.clone());
            }
        }
    });
}

fn columns(page: Page) -> Vec<(Column, bool)> {
    match page {
        Page::Positions => positions::columns(),
        Page::Orders => orders::columns(),
        Page::Trades => trades::columns(),
        Page::Balances => Vec::new(),
    }
}

/// `acts` first, then the columns and figures to show, and for positions how the list is written.
/// The act that was chosen.
fn view_menu(
    ui: &Ui,
    response: &Response,
    host: &AccountHost,
    look: &Look,
    acts: &[(Act, Icon, &'static str, bool)],
) -> Option<Act> {
    // A page this small shows the few columns that fit.
    let columns = if look.room == Room::Small {
        Vec::new()
    } else {
        columns(look.page)
    };
    let figures = summary::figures();
    let is_positions = look.page == Page::Positions;
    let in_base = tr!("In the account's currency");
    let grouped = tr!("Options under their stock");
    let scroll = tr!("One scrolling list");
    let sizes: Vec<String> = positions::PAGE_SIZES
        .iter()
        .map(|size| tr!("{count} per page", count = size))
        .collect();
    let mut labels: Vec<&str> = columns.iter().map(|(column, _)| column.title).collect();
    let headings = [
        tr_c!("account view", "Columns"),
        tr_c!("account view", "Figures"),
    ];
    labels.extend(headings);
    labels.extend(acts.iter().map(|(_, _, title, _)| *title));
    if is_positions {
        labels.extend([in_base, grouped, scroll]);
        labels.extend(sizes.iter().map(String::as_str));
        labels.extend(figures.iter().map(|(_, title, _)| *title));
    }
    let choices = &look.view.choices;
    let mut next: Option<Choices> = None;
    let mut asked = None;
    kit::fitted_menu(ui, response, egui::RectAlign::BOTTOM_END, &labels, |ui| {
        let room = (ui.ctx().content_rect().height() - 120.0).max(120.0);
        ui.set_max_height(room);
        egui::ScrollArea::vertical()
            .max_height(room)
            .show(ui, |ui| {
                let mut flip = |ui: &mut Ui, slug: &str, title: &str, default: bool| {
                    if kit::menu_item_marked(ui, Icon::Check, title, look.shows(slug, default)) {
                        let mut changed = choices.clone();
                        let name = format!("{}.{slug}", look.page.slug());
                        if !changed.flipped.remove(&name) {
                            changed.flipped.insert(name);
                        }
                        next = Some(changed);
                    }
                };
                for (act, icon, title, enabled) in acts {
                    if kit::menu_item(ui, *icon, title, *enabled, false) {
                        asked = Some(*act);
                    }
                }
                if !columns.is_empty() {
                    if !acts.is_empty() {
                        kit::menu_separator(ui);
                    }
                    kit::menu_heading(ui, headings[0]);
                }
                for (column, default) in &columns {
                    // The name of the thing is what the other columns are about.
                    if column.slug != "instrument" {
                        flip(ui, column.slug, column.title, *default);
                    }
                }
                if !is_positions {
                    return;
                }
                kit::menu_separator(ui);
                kit::menu_heading(ui, headings[1]);
                for (slug, title, default) in &figures {
                    flip(ui, slug, title, *default);
                }
                kit::menu_separator(ui);
                if kit::menu_item_marked(ui, Icon::Check, in_base, choices.in_base) {
                    next = Some(Choices {
                        in_base: !choices.in_base,
                        ..choices.clone()
                    });
                }
                if kit::menu_item_marked(ui, Icon::Check, grouped, choices.grouped) {
                    next = Some(Choices {
                        grouped: !choices.grouped,
                        ..choices.clone()
                    });
                }
                kit::menu_separator(ui);
                if kit::menu_item_marked(ui, Icon::Check, scroll, choices.per_page.is_none()) {
                    next = Some(Choices {
                        per_page: None,
                        ..choices.clone()
                    });
                }
                for (size, label) in positions::PAGE_SIZES.into_iter().zip(&sizes) {
                    if kit::menu_item_marked(ui, Icon::Check, label, choices.per_page == Some(size))
                    {
                        next = Some(Choices {
                            per_page: Some(size),
                            ..choices.clone()
                        });
                    }
                }
            });
    });
    if let Some(next) = next {
        host.set_choices(next);
    }
    asked
}
