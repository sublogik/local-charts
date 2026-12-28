use super::*;
use crate::i18n::{Locale, with_locale};
use crate::model::screener::place::MIN;
use crate::model::tab::choice::{ChartTab, choices};
use crate::ui::render_tests::{Clicker, Screen, gallery_dir};
use crate::ui::workspace::screener::tests::sample_rows;

fn tabs() -> Vec<Choice> {
    let tab = |id, window, position, chart: Option<&str>, layout: Option<&str>, charts| ChartTab {
        id,
        window,
        here: window == 1,
        position,
        custom: None,
        chart: chart.map(str::to_owned),
        layout: layout.map(str::to_owned),
        charts,
    };
    choices(&[
        tab(1, 1, 1, Some("NVDA · 1D"), Some("Swing desk"), 3),
        tab(2, 1, 2, Some("AMD · 15m"), None, 1),
        tab(3, 1, 4, None, None, 0),
        tab(4, 2, 1, Some("SPY · 1D"), Some("Index watch"), 2),
    ])
}

struct Page {
    screen: Clicker,
    view: View,
    prefs: Preferences,
    rows: Vec<Row>,
    asked: Vec<Action>,
}

impl Page {
    fn new(width: f32, height: f32) -> Self {
        let screen = Clicker::new(vec2(width, height));
        screen.context().set_pixels_per_point(1.0);
        egui_extras::install_image_loaders(&screen.context());
        Self {
            screen,
            view: View::default(),
            prefs: Preferences::default(),
            rows: sample_rows(),
            asked: Vec::new(),
        }
    }

    fn draw(&mut self, spot: Spot, step: impl FnOnce(&mut Clicker, &mut dyn FnMut(&mut Ui))) {
        let (view, prefs, rows, asked) =
            (&mut self.view, &mut self.prefs, &self.rows, &mut self.asked);
        step(&mut self.screen, &mut |ui| {
            theme::sync(ui.ctx());
            asked.extend(view.show(
                ui,
                prefs,
                Input {
                    rows,
                    checked: 50,
                    total: 50,
                    stamp: 1_797_987_600_000,
                    spot,
                    ..Default::default()
                },
            ));
        });
    }

    fn settle(&mut self, spot: Spot) {
        for _ in 0..5 {
            self.draw(spot, |screen, mut ui| screen.frame(vec![], &mut ui));
        }
    }

    fn press(&mut self, spot: Spot, name: &str) {
        self.draw(spot, |screen, mut ui| screen.click(name, &mut ui));
        self.settle(spot);
    }

    fn pick(&mut self, spot: Spot, row: &str) {
        self.draw(spot, |screen, mut ui| screen.click_text(row, &mut ui));
        self.settle(spot);
    }

    fn save(&mut self, spot: Spot, name: &str) {
        self.draw(spot, |screen, mut ui| screen.save(name, &mut ui));
    }
}

#[test]
fn its_own_tab_asks_which_chart_tab_to_connect_to_or_dock_in() {
    let tabs = tabs();
    let spot = Spot {
        place: Place::Tab,
        tabs: &tabs,
        ..Default::default()
    };
    let mut page = Page::new(1100.0, 700.0);
    page.settle(spot);
    page.press(spot, "Choose the chart tab that a result opens in");
    page.pick(spot, "AMD · 15m");
    assert_eq!(page.asked, [Action::Connect(Target::Tab(2))]);
    page.asked.clear();
    page.press(spot, "Dock the screener at the right of a chart tab");
    assert!(page.asked.is_empty(), "several tabs: it asks which");
    page.pick(spot, "SPY · 1D");
    assert_eq!(
        page.asked,
        [Action::Move(Destination::Dock(Some(4)))],
        "also one of another window"
    );
    page.asked.clear();
    page.press(spot, "Move the screener to a window of its own");
    assert_eq!(page.asked, [Action::Move(Destination::Window)]);

    // With one chart tab there is nothing to ask.
    page.asked.clear();
    let one = Spot {
        tabs: &tabs[..1],
        ..spot
    };
    page.press(one, "Dock the screener at the right of a chart tab");
    assert_eq!(page.asked, [Action::Move(Destination::Dock(Some(1)))]);

    // The connected tab closed: the bar says the last used one is meant.
    let gone = Spot {
        chart_tab: Some(9),
        ..spot
    };
    page.settle(gone);
    assert!(
        page.screen
            .words()
            .iter()
            .any(|word| word.contains("Last used chart"))
    );
}

#[test]
fn long_names_never_push_a_move_button_out_or_hide_which_tab_is_which() {
    // The widest phrase of the bar is the Spanish one.
    let spanish = Locale::all().find(|locale| locale.tag() == "es").unwrap();
    let languages = [Locale::PSEUDO, spanish];
    for language in languages {
        with_locale(language, || {
            let long = "Semiconductor leaders against the index, weekly and monthly";
            let tab = |id, layout: &str| ChartTab {
                id,
                window: 1,
                here: true,
                position: id as usize,
                custom: Some(format!("{id} {long}")),
                layout: Some(format!("{layout} {long}")),
                charts: 4,
                ..Default::default()
            };
            let tabs = choices(&[tab(1, "A"), tab(2, "B")]);
            let spot = Spot {
                place: Place::Tab,
                tabs: &tabs,
                chart_tab: Some(1),
                ..Default::default()
            };
            for width in [480.0, 700.0, 1100.0] {
                let mut page = Page::new(width, 700.0);
                page.settle(spot);
                for name in [
                    tr!("Move the screener to a window of its own"),
                    tr!("Dock the screener at the right of a chart tab"),
                ] {
                    let rect = page.screen.rect_of(name);
                    assert!(rect.right() <= width, "{width}: {name}: {rect:?}");
                }
                page.press(spot, tr!("Choose the chart tab that a result opens in"));
                for tab in &tabs {
                    let name = page.screen.rects_of(&tab.name);
                    assert!(name[name.len() - 1].width() > 120.0, "{width}: {name:?}");
                }
            }
        });
    }
}

/// Alone in its bar or with a namesake, the tab a chart is added to can be told.
#[test]
fn a_chart_is_added_to_the_tab_the_menu_names() {
    let mut tabs = tabs();
    let mut spot = Spot::default();
    assert_eq!(spot.add_label().unwrap(), "Add to this layout");
    spot.place = Place::Tab;
    spot.tabs = &tabs;
    assert_eq!(spot.add_label(), None, "no chart tab to add it to");
    spot.target = Some(2);
    assert_eq!(spot.add_label().unwrap(), "Add to AMD · 15m");
    tabs[0].name = tabs[1].name.clone();
    let spot = Spot {
        place: Place::Tab,
        tabs: &tabs,
        target: Some(1),
        ..Default::default()
    };
    assert_eq!(
        spot.add_label().unwrap(),
        "Add to AMD · 15m · Swing desk · 3 charts"
    );
}

#[test]
fn the_filters_of_a_narrow_dock_go_back_to_the_results_from_either_page() {
    let spot = Spot::default();
    let mut page = Page::new(520.0, 700.0);
    page.settle(spot);
    for open in ["Filters", "Add filter"] {
        page.press(spot, open);
        assert!(page.screen.rects_of("ABC").is_empty(), "{open}");
        let back = page.screen.rect_of("Results");
        assert!(
            back.right() < 100.0,
            "a back arrow, where one is looked for"
        );
        page.press(spot, "Results");
        assert!(!page.screen.rects_of("ABC").is_empty(), "{open}");
    }
}

#[test]
fn the_dock_says_how_it_shares_the_room_at_its_usual_width() {
    let spot = Spot::default();
    let mut page = Page::new(crate::model::screener::place::DEFAULT, 700.0);
    page.settle(spot);
    page.press(spot, "Show over the charts");
    assert_eq!(page.asked, [Action::Fit(Fit::Over)]);
}

/// The preset sorts by six months, which is far to the right.
#[test]
fn the_column_sorted_by_is_in_view_wherever_the_table_is_shown() {
    for width in [520.0, 700.0, 1050.0] {
        let mut page = Page::new(width, 700.0);
        page.view.filters_hidden = true;
        page.settle(Spot::default());
        let heading = page.screen.rects_of("6M");
        assert!(
            heading.iter().any(|at| at.right() < width),
            "{width}: {heading:?}"
        );
    }
}

#[test]
fn a_narrow_dock_keeps_every_control_in_reach() {
    let spot = Spot::default();
    let mut page = Page::new(MIN, 500.0);
    page.settle(spot);
    let room = Rect::from_min_size(egui::Pos2::ZERO, vec2(MIN, 500.0));
    for name in [
        "Refresh",
        "Close",
        "More",
        "Open in its own tab",
        "Filters",
        "Add filter",
        "Reset",
        "Interactive Brokers",
        "US stocks",
        "Copy tickers",
    ] {
        let rect = page.screen.rect_of(name);
        assert!(room.contains_rect(rect), "{name}: {rect:?}");
    }
    page.press(spot, "Open in its own tab");
    assert_eq!(page.asked, [Action::Move(Destination::Tab)]);
    page.asked.clear();
    page.press(spot, "More");
    page.pick(spot, "Show over the charts");
    assert_eq!(page.asked, [Action::Fit(Fit::Over)]);
    page.asked.clear();
    page.press(spot, "More");
    let before = page.prefs.extended;
    page.pick(spot, "Extended hours");
    assert_ne!(page.prefs.extended, before);
    page.press(spot, "More");
    page.pick(spot, "Open in a separate window");
    assert_eq!(page.asked, [Action::Move(Destination::Window)]);
}

/// The place's own words, in a language 40% longer than English.
#[test]
fn the_places_are_named_in_full_in_a_long_language() {
    let _restore = theme::RestoreDefaultTheme;
    with_locale(Locale::PSEUDO, || {
        let tabs = tabs();
        for (place, width) in [(Place::Docked, MIN), (Place::Tab, 960.0)] {
            let spot = Spot {
                place,
                tabs: &tabs,
                ..Default::default()
            };
            let mut screen = Screen::new(vec2(width, 600.0));
            let (mut view, mut prefs, rows) =
                (View::default(), Preferences::default(), sample_rows());
            let mut output = None;
            for _ in 0..5 {
                output = Some(screen.run(vec![], |ui| {
                    view.show(
                        ui,
                        &mut prefs,
                        Input {
                            rows: &rows,
                            spot,
                            ..Default::default()
                        },
                    );
                }));
            }
            let cut = Screen::truncated_text(&output.unwrap());
            let ours = match place {
                Place::Docked => [tr!("US stocks"), tr!("Reset"), tr!("Copy tickers")],
                _ => [
                    tr!("Rows open in"),
                    tr!("Open in window"),
                    tr!("Open in chart tab"),
                ],
            };
            for word in ours {
                assert!(!cut.iter().any(|text| text == word), "{place:?}: {cut:?}");
            }
        }
    });
}

#[test]
fn screener_tab_gallery() {
    if gallery_dir().is_none() {
        return;
    }
    let _restore = theme::RestoreDefaultTheme;
    let tabs = tabs();
    for (look, preference) in [
        ("dark", egui::ThemePreference::Dark),
        ("light", egui::ThemePreference::Light),
    ] {
        for (width, size) in [("1540", 1540.0), ("480", 480.0)] {
            let spot = Spot {
                place: Place::Tab,
                tabs: &tabs,
                chart_tab: Some(1),
                ..Default::default()
            };
            let mut page = Page::new(size, 860.0);
            page.screen.context().set_theme(preference);
            page.settle(spot);
            page.save(spot, &format!("screener-tab-{width}-{look}"));
            page.press(spot, "Choose the chart tab that a result opens in");
            page.save(spot, &format!("screener-tab-{width}-selector-{look}"));
            page.draw(spot, |screen, mut ui| {
                screen.click_at(egui::pos2(200.0, 700.0), &mut ui);
            });
            page.press(spot, "Dock the screener at the right of a chart tab");
            page.save(spot, &format!("screener-tab-{width}-dock-menu-{look}"));
        }
        // Long names, and more tabs than the menu shows at once.
        let many: Vec<ChartTab> = (1..=18)
            .map(|id| ChartTab {
                id,
                window: 1,
                here: true,
                position: id as usize,
                custom: (id < 4).then(|| format!("{id} Semiconductor leaders against the index")),
                chart: Some("NVDA · 1D".into()),
                layout: Some(format!(
                    "Layout {id} for earnings season, weekly and monthly"
                )),
                charts: 4,
            })
            .collect();
        let many = choices(&many);
        for (width, size) in [("480", 480.0), ("700", 700.0)] {
            with_locale(Locale::PSEUDO, || {
                let spot = Spot {
                    place: Place::Tab,
                    tabs: &many,
                    chart_tab: Some(1),
                    target: Some(1),
                    ..Default::default()
                };
                let mut page = Page::new(size, 700.0);
                page.screen.context().set_theme(preference);
                page.settle(spot);
                page.save(spot, &format!("screener-tab-{width}-long-{look}"));
                page.press(spot, tr!("Choose the chart tab that a result opens in"));
                page.save(spot, &format!("screener-tab-{width}-long-selector-{look}"));
            });
        }
    }
}
