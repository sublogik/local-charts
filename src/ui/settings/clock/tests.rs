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

#[test]
fn fixed_zone_picker_pins_only_utc_above_the_separator() {
    let ctx = egui::Context::default();
    let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(600.0, 700.0));
    let mut time = 0.0;
    let mut run = |events: Vec<egui::Event>| {
        time += 0.1;
        let raw = egui::RawInput {
            screen_rect: Some(screen),
            time: Some(time),
            events,
            ..Default::default()
        };
        let mut out = ctx.run_ui(raw, |ui| {
            let _ = fixed_zone(ui, ChartTimezone::Utc);
        });
        out.textures_delta.clear();
        out.shapes
    };
    let at = egui::pos2(80.0, 14.0);
    run(vec![egui::Event::PointerMoved(at)]);
    run(vec![egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: true,
        modifiers: Modifiers::NONE,
    }]);
    run(vec![egui::Event::PointerButton {
        pos: at,
        button: egui::PointerButton::Primary,
        pressed: false,
        modifiers: Modifiers::NONE,
    }]);
    let shapes = run(Vec::new());
    let mut separator_y = None;
    let mut texts = Vec::new();
    for clipped in &shapes {
        match &clipped.shape {
            egui::Shape::Text(text) => {
                texts.push((text.pos.y, text.galley.text().to_owned()));
            }
            egui::Shape::LineSegment { points, .. }
                if (points[0].y - points[1].y).abs() < 0.5
                    && (points[1].x - points[0].x).abs() > 40.0 =>
            {
                separator_y = Some(points[0].y);
            }
            _ => {}
        }
    }
    let sep = separator_y.expect("menu separator line");
    let pinned_rows: Vec<_> = texts
        .into_iter()
        .filter(|(y, text)| *y < sep && !text.contains("Search") && !text.starts_with("UTC+0"))
        .collect();
    assert!(
        !pinned_rows
            .iter()
            .any(|(_, text)| text.contains("Midway") || text.contains("Niue")),
        "cities must not sit above the pinned separator in fixed mode: {pinned_rows:?}"
    );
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
