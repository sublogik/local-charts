//! Lists shown in pages: the choice between scrolling and pages, and the arrows between them.
//! The watchlists, the portfolio's positions and Settings all draw these.

use super::{HEADING_INSET, MenuRow, REGULAR, menu_heading, menu_row, menu_separator, size, text};
use crate::i18n::{tr, tr_n};
use crate::model::pages::PageSettings;
use crate::ui::icons::{self, Icon};
use crate::ui::theme;
use eframe::egui::{self, Align, Key, Modifiers, Ui};

/// The width of a menu that draws [`choices`], its frame included.
pub fn choices_width(ui: &Ui) -> f32 {
    super::menu_width_for_rows(
        ui,
        &[
            (tr!("Scrolling list"), None),
            (tr!("Pages"), None),
            (tr!("Rows per page"), None),
            (tr!("Custom"), Some("100")),
        ],
        0.0,
    )
}

/// The rows of a menu that sets `choice`. The menu must not close on a click inside, or the size
/// could not be typed; a row that ends it closes it. Returns the choice made this frame.
pub fn choices(ui: &mut Ui, current: PageSettings) -> Option<PageSettings> {
    let mut choice = current;
    for (enabled, name) in [(false, tr!("Scrolling list")), (true, tr!("Pages"))] {
        let row = MenuRow {
            checked: enabled == choice.enabled,
            ..MenuRow::new(name)
        };
        if menu_row(ui, row).clicked() {
            choice.enabled = enabled;
            ui.close();
        }
    }
    menu_separator(ui);
    menu_heading(ui, tr!("Rows per page"));
    for rows in [5, 10, 25] {
        let name = rows.to_string();
        let row = MenuRow {
            checked: current.enabled && current.size() == rows,
            ..MenuRow::new(&name)
        };
        if menu_row(ui, row).clicked() {
            choice = PageSettings::paged(rows);
            ui.close();
        }
    }
    ui.horizontal(|ui| {
        ui.add_space(HEADING_INSET);
        ui.label(text(
            tr!("Custom"),
            size::BODY,
            REGULAR,
            theme::text_primary(),
        ));
        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
            let mut rows = current.size();
            let field = ui.add(
                egui::DragValue::new(&mut rows)
                    .range(1..=100)
                    .update_while_editing(false),
            );
            if crate::ui::accessibility::label_as(
                field,
                egui::accesskit::Role::SpinButton,
                tr!("Rows per page"),
            )
            .changed()
            {
                choice = PageSettings::paged(rows);
            }
        });
    });
    (choice != current).then_some(choice)
}

fn label(choice: PageSettings) -> String {
    if choice.enabled {
        let rows = usize::from(choice.size());
        tr_n!(rows, "{count} row per page", "{count} rows per page")
    } else {
        tr!("Scrolling list").to_owned()
    }
}

/// The width of [`picker`], wide enough for every choice.
pub fn picker_width(ui: &Ui) -> f32 {
    let labels = [PageSettings::default(), PageSettings::paged(100)].map(label);
    super::fitted_picker_width(ui, 0.0, &labels)
}

/// A pull-down showing `current` whose menu holds [`choices`]. `name` says what it is of.
pub fn picker(ui: &mut Ui, name: &str, current: PageSettings) -> Option<PageSettings> {
    let shown = label(current);
    let width = picker_width(ui);
    let trigger = super::picker_trigger(ui, width, super::outline::HEIGHT, Some(&shown), "", true);
    let trigger = crate::ui::accessibility::label(trigger, format!("{name}: {shown}"));
    let popup = super::menu_popup(&trigger).gap(4.0);
    super::show_popup(&trigger, popup, |ui| {
        super::menu_scope(ui, choices_width(ui) - super::MENU_FRAME_MARGIN);
        ui.set_width(choices_width(ui) - super::MENU_FRAME_MARGIN);
        ui.style_mut().explanation_tooltips = false;
        choices(ui, current)
    })
    .and_then(|menu| menu.inner)
}

/// The turn Page Up and Page Down ask for: -1, 0 or 1. The list says when its keys count.
pub fn key_step(ui: &Ui) -> isize {
    if super::focus::any_menu_open(ui.ctx())
        || !ui.memory(|m| m.allows_interaction(ui.layer_id()))
        || !super::focus::keys_reach(ui)
    {
        return 0;
    }
    ui.input_mut(|i| {
        isize::from(i.consume_key(Modifiers::NONE, Key::PageDown))
            - isize::from(i.consume_key(Modifiers::NONE, Key::PageUp))
    })
}

/// The arrows and "Page 2 of 5", left to right. Returns the page asked for, which is `page` when
/// nothing was clicked.
pub fn pager(ui: &mut Ui, page: usize, count: usize) -> usize {
    let last = count.saturating_sub(1);
    let mut wanted = page.min(last);
    let arrow = |ui: &mut Ui, enabled, icon, hint| {
        ui.add_enabled_ui(enabled, |ui| {
            icons::button(ui, icon, 24.0, theme::text_primary(), hint).clicked()
        })
        .inner
    };
    if arrow(
        ui,
        page > 0,
        Icon::ChevronLeft,
        tr!("Previous page (Page Up)"),
    ) {
        wanted = wanted.saturating_sub(1);
    }
    if arrow(
        ui,
        page < last,
        Icon::ChevronRight,
        tr!("Next page (Page Down)"),
    ) {
        wanted += 1;
    }
    let label = tr!(
        "Page {page} of {pages}",
        page = wanted + 1,
        pages = last + 1
    );
    ui.add(
        egui::Label::new(text(label, size::CAPTION, REGULAR, theme::text_secondary())).truncate(),
    );
    wanted
}
