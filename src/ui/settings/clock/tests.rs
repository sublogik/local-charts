use super::*;
use crate::store::Store;
use crate::ui::render_tests::{Clicker, gallery_dir};
use std::cell::Cell;

const JULY: i64 = 1_782_912_600_000;

#[test]
fn city_search_is_offset_sorted_and_respects_dst_and_aliases() {
    let rows = choices(Some(Grid::Us24h), JULY);
    assert_eq!(rows[1].offset.as_deref(), Some("UTC−04:00"));
    let cities = &rows[3..];
    assert!(
        cities
            .windows(2)
            .all(|pair| { pair[0].zone.offset_at(JULY) <= pair[1].zone.offset_at(JULY) })
    );
    for (search, zone) in [
        ("America/New_York", ChartTimezone::NewYork),
        ("new york utc-04:00", ChartTimezone::NewYork),
        ("Frankfurt", ChartTimezone::Frankfurt),
        ("Berlin", ChartTimezone::Frankfurt),
        ("Mumbai", ChartTimezone::Mumbai),
        ("Asia/Kolkata", ChartTimezone::Mumbai),
    ] {
        assert!(
            cities
                .iter()
                .any(|row| row.zone == zone && row.matches(&normalize(search))),
            "{search}"
        );
    }
    assert!(cities.iter().any(|row| row.matches("kathmandu +05:45")));
    assert_eq!(offset_text(-12_600), "UTC−03:30");
}

fn key(key: Key) -> egui::Event {
    egui::Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers: Modifiers::NONE,
    }
}

fn bar(ui: &mut Ui, current: &Cell<ChartTimezone>) {
    ui.with_layout(egui::Layout::bottom_up(egui::Align::RIGHT), |ui| {
        let grid = Grid::UsExtended;
        let button = trigger(ui, current.get(), grid, JULY);
        if let Some(zone) = popup(ui, &button, current.get(), Some(grid), JULY) {
            current.set(zone);
        }
    });
}

/// Screen sets up its two-times zoom on the first frame. Let the trigger reach its
/// final location before using its accessibility or painted-text bounds for a click.
fn settle(screen: &mut Clicker, body: &mut impl FnMut(&mut Ui)) {
    for _ in 0..3 {
        screen.frame(vec![], body);
    }
}

#[test]
fn bottom_clock_and_appearance_share_the_search_and_escape_cancels() {
    let current = Cell::new(ChartTimezone::NewYork);
    let mut screen = Clicker::new(egui::vec2(760., 500.));
    let mut clock = |ui: &mut Ui| bar(ui, &current);
    settle(&mut screen, &mut clock);
    screen.click("Chart time zone", &mut clock);
    assert!(screen.popup_open());
    screen.click_text("Exchange", &mut clock);
    assert_eq!(current.get(), ChartTimezone::Exchange);
    screen.click("Chart time zone", &mut clock);
    screen.frame(vec![egui::Event::Text("not a city".into())], &mut clock);
    assert!(screen.words().iter().any(|text| text == "No matches"));
    screen.frame(vec![key(Key::Enter)], &mut clock);
    assert!(screen.popup_open());
    screen.frame(vec![key(Key::Escape)], &mut clock);
    assert!(!screen.popup_open());
    assert_eq!(current.get(), ChartTimezone::Exchange);
    let mut appearance = |ui: &mut Ui| {
        if let Some(zone) = super::super::appearance::timezone(ui, current.get()) {
            current.set(zone);
        }
    };
    settle(&mut screen, &mut appearance);
    screen.click_text("Exchange", &mut appearance);
    screen.frame(vec![egui::Event::Text("Kathmandu".into())], &mut appearance);
    screen.frame(vec![key(Key::Enter)], &mut appearance);
    assert_eq!(current.get().iana_name(), Some("Asia/Kathmandu"));
    let store = Store::open_in_memory().unwrap();
    store.set_chart_timezone(current.get()).unwrap();
    assert_eq!(store.chart_timezone(), current.get());
}

#[test]
#[ignore = "clock popup and time zone search, deterministic fixtures"]
fn gallery_of_chart_time_zones() {
    if gallery_dir().is_none() {
        return;
    }
    let current = Cell::new(ChartTimezone::NewYork);
    let mut screen = Clicker::new(egui::vec2(420., 430.));
    let mut clock = |ui: &mut Ui| bar(ui, &current);
    settle(&mut screen, &mut clock);
    screen.click("Chart time zone", &mut clock);
    assert!(screen.popup_open());
    screen.save("chart-clock", &mut clock);
    screen.frame(vec![egui::Event::Text("America".into())], &mut clock);
    screen.frame(vec![], &mut clock);
    screen.save("chart-clock-filtered", &mut clock);
    let mut screen = Clicker::new(egui::vec2(680., 510.));
    let mut appearance = |ui: &mut Ui| {
        super::super::appearance::timezone(ui, current.get());
    };
    settle(&mut screen, &mut appearance);
    screen.click_text("New York", &mut appearance);
    assert!(screen.popup_open());
    screen.save("chart-clock-appearance", &mut appearance);
}
