use super::*;
use crate::ui::render_tests::{Clicker, Screen};

fn fill(id: &str) -> FillRow {
    FillRow {
        id: id.into(),
        time_ms: 1000,
        market: id.into(),
        side: Side::Buy,
        price: "10".into(),
        size: Decimal::ONE,
        fee: Decimal::ZERO,
        order: "order".into(),
    }
}

#[test]
fn the_fills_button_reads_each_cursor_once_except_for_a_retry() {
    use crate::host::paper::PaperHost;
    use crate::trading::paper::backend::PaperBackend;
    use std::cell::RefCell;
    use std::sync::{Arc, Mutex};

    let requests = RefCell::new(Vec::new());
    let read = |cursor: Option<String>| {
        let mut calls = requests.borrow_mut();
        calls.push(cursor);
        Answer::ready(match calls.len() {
            1 => Err("Unavailable".to_owned()),
            2 => Ok(Page {
                items: vec![fill("AAA")],
                next: Some("two".into()),
            }),
            3 => Err("Try again".to_owned()),
            4 => Ok(Page {
                items: vec![fill("AAA"), fill("BBB")],
                next: None,
            }),
            _ => panic!("read past the last page"),
        })
    };

    let store = Arc::new(Mutex::new(crate::store::Store::open_in_memory().unwrap()));
    let backend = PaperBackend::new(Arc::new(Mutex::new(PaperHost::load(store))));
    let bar = panel_header::sample_bar(
        crate::model::broker::venue::TradingVenue::Paper,
        crate::trading::model::VenueKind::Live,
        "Example",
    );
    let mut state = BrokerPanelState {
        tab: BrokerTab::Fills,
        ..Default::default()
    };
    let mut screen = Clicker::new(egui::vec2(960.0, 620.0));
    let mut draw = |ui: &mut egui::Ui| {
        egui::Panel::bottom(egui::Id::unique("fills"))
            .exact_size(280.0)
            .frame(egui::Frame::new().fill(kit::window()))
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing = egui::Vec2::ZERO;
                badge::rule(ui);
                header(ui, &mut state, &bar, &backend, &[], &mut Vec::new());
                kit::panel_divider(ui);
                stats_strip::show(ui, None);
                kit::panel_divider(ui);
                fills_tab(ui, &mut state, Some(read), vec![]);
            });
    };
    for _ in 0..4 {
        screen.frame(vec![], &mut draw);
    }
    let label = "Load older fills";
    screen.save("min-broker-empty", &mut draw);
    for step in 1..=4 {
        screen.click_text(label, &mut draw);
        screen.frame(vec![], &mut draw);
        assert_eq!(requests.borrow().len(), step);
        if step == 3 {
            screen.save("min-broker-retry", &mut draw);
            assert!(screen.words().contains(&"Try again".into()));
        }
    }
    assert_eq!(
        *requests.borrow(),
        [None, None, Some("two".into()), Some("two".into())]
    );
    assert_eq!(state.fills_more.items.len(), 2);
    let words = screen.words();
    assert!(words.contains(&"BBB".into()));
    assert!(!words.contains(&"Try again".into()));
    assert!(!words.contains(&label.to_owned()));
}

#[test]
fn pending_fills_keep_the_panel_awake() {
    let mut state = BrokerPanelState::default();
    state.fills_more.pending = Some(Answer::new(|| None));
    let mut screen = Screen::new(egui::vec2(960.0, 280.0));
    let mut frame = || {
        screen.run(vec![], |ui| {
            fills_tab(ui, &mut state, Some(|_| unreachable!()), vec![])
        })
    };
    for _ in 0..4 {
        frame();
    }
    assert!(
        frame().viewport_output[&egui::ViewportId::ROOT].repaint_delay < Duration::from_secs(1)
    );
}

#[test]
fn history_can_continue_past_an_empty_page_and_retry_a_failure() {
    let mut screen = Screen::new(egui::vec2(960.0, 280.0));
    let mut state = BrokerPanelState::default();
    for result in [
        Err("Not available".into()),
        Ok(Page {
            items: vec![],
            next: Some("two".into()),
        }),
        Err("Try later".into()),
        Ok(Page {
            items: vec![],
            next: None,
        }),
    ] {
        let more = !matches!(&result, Ok(Page { next: None, .. }));
        state.history.pending = Some(Answer::ready(result));
        let output = screen.run(vec![], |ui| history_tab(ui, &mut state, None));
        assert_eq!(
            Screen::words(&output).contains(&"Load more".to_owned()),
            more
        );
    }
}

#[test]
fn recent_fills_win_when_history_overlaps_and_times_disagree() {
    let mut screen = Screen::new(egui::vec2(960.0, 280.0));
    let mut state = BrokerPanelState::default();
    state.fills_more.pending = Some(Answer::ready(Ok(Page {
        items: vec![fill("BBB"), fill("AAA")],
        next: None,
    })));
    let mut updated = fill("AAA");
    updated.market = "NEW".into();
    updated.time_ms -= 1;
    let output = screen.run(vec![], |ui| {
        fills_tab(
            ui,
            &mut state,
            Some(|_| unreachable!()),
            vec![updated.clone()],
        )
    });
    let words = Screen::words(&output);
    assert!(words.contains(&"NEW".into()));
    assert!(!words.contains(&"AAA".into()));
}

#[test]
fn a_cycle_of_page_tokens_stops_and_a_refresh_gets_a_fresh_start() {
    let mut pages = Paged::default();
    for token in ["A", "B", "A"] {
        pages.pending = Some(Answer::ready(Ok(Page {
            items: vec![fill(token), fill(token)],
            next: Some(token.into()),
        })));
        pages.poll(|row| &row.id);
    }
    assert_eq!(pages.items.len(), 2);
    assert!(pages.cursor.is_none());
    pages.mark_stale();
    assert!(pages.begin_refresh());
    pages.pending = Some(Answer::ready(Ok(Page {
        items: vec![fill("NEW")],
        next: Some("A".into()),
    })));
    pages.poll(|row| &row.id);
    assert_eq!(pages.cursor.as_deref(), Some("A"));
    assert_eq!(pages.items.len(), 1);
    assert_eq!(pages.items[0].id, "NEW");
}
