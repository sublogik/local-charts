use super::record::{self, carry_unknown};
use super::sleep::{CHART_WARM, KEPT_LIMIT, KEPT_TOTAL, Kept, Larder, Turn, WARM, Wakefulness};
use super::slot::{Arrangement, Content, Slot, SlotLink};
use super::{Panel, PanelKind};
use local_charts_chart_core::grid::ChartColumn;
use serde_json::json;
use std::time::{Duration, Instant};

fn panel(id: u64, kind: PanelKind) -> Content {
    Content::Panel(Panel::new(id, kind))
}

#[test]
fn every_kind_reads_back_as_itself_and_an_unknown_one_keeps_its_name() {
    for key in [
        "positions",
        "orders",
        "trades",
        "balances",
        "order_ticket",
        "option_chain",
        "order_chains",
        "book_trader",
        "depth",
        "time_and_sales",
        "news",
        "futures",
        "performance",
        "watchlist",
        "screener",
        "benchmarks",
    ] {
        let kind = PanelKind::from(key.to_owned());
        assert!(!matches!(kind, PanelKind::Unknown(_)), "{key}");
        assert_eq!(kind.key(), key);
    }
    let row = json!({
        "id": 4, "kind": "hologram", "settings": {"depth": [1, 2]}, "glow": true
    });
    let read: Panel = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(read.kind, PanelKind::Unknown("hologram".into()));
    assert_eq!(serde_json::to_value(read).unwrap(), row);
}

#[test]
fn only_kinds_with_a_view_are_offered() {
    let offered: Vec<_> = PanelKind::OFFERED.iter().map(PanelKind::key).collect();
    assert_eq!(
        offered,
        [
            "watchlist",
            "screener",
            "performance",
            "news",
            "option_chain",
            "order_chains",
            "benchmarks",
            "positions",
            "orders",
            "trades",
            "balances",
            "depth",
            "time_and_sales",
            "futures",
        ]
    );
    assert!(!PanelKind::BookTrader.is_offered());
}

#[test]
fn an_arrangement_reads_back_with_what_it_does_not_know() {
    let row = json!({
        "slots": [{
            "id": 9, "active": 11, "link": {"group": 12}, "pinned": true,
            "tabs": [{"chart": 1}, {"panel": {"id": 11, "kind": "watchlist", "settings": {"list": 3}}}]
        }],
        "groups": {"12": {"symbol": true, "interval": true, "time": false, "dateRange": false}},
        "theme": "x"
    });
    let read: Arrangement = serde_json::from_value(row.clone()).unwrap();
    assert_eq!(read.link_of(1), SlotLink::Group(12));
    assert!(read.toggles(12).interval && !read.toggles(3).interval);
    assert_eq!(
        read.next_group(),
        1,
        "a group left behind gives its number back"
    );
    assert_eq!(serde_json::to_value(read).unwrap(), row);
}

#[test]
fn a_chart_that_is_alone_again_stands_in_the_grid_by_itself() {
    let before = vec![ChartColumn::new(50, vec![1]), ChartColumn::new(51, vec![2])];
    let mut columns = before.clone();
    let mut slots = Arrangement::default();
    slots
        .slot_at(&mut columns, 1, || 60)
        .tabs
        .push(panel(61, PanelKind::Watchlist));
    assert_eq!(columns[0].chart_ids(), [60]);
    assert_eq!(slots.shown_at(60), Content::Chart(1));
    assert_eq!(slots.shown_at(2), Content::Chart(2));
    slots.settle(&mut columns);
    assert_eq!(columns[0].chart_ids(), [60], "a stack stays a slot");

    slots.take(61).unwrap();
    slots.settle(&mut columns);
    assert_eq!(columns, before);
    assert!(slots.is_plain());

    // A link of its own is more than an old layout can say.
    slots.slot_at(&mut columns, 1, || 62).link = SlotLink::Group(2);
    slots.settle(&mut columns);
    assert!(!slots.is_plain());
}

#[test]
fn taking_the_front_content_shows_the_next_and_the_last_one_takes_the_slot_along() {
    let mut slot = Slot::new(9, Content::Chart(1));
    slot.tabs.push(panel(2, PanelKind::Screener));
    slot.tabs.push(panel(3, PanelKind::Watchlist));
    slot.active = 2;
    let mut slots = Arrangement {
        slots: vec![slot],
        ..Default::default()
    };
    assert!(slots.is_behind(1) && !slots.is_behind(2));
    assert_eq!(slots.take(2).unwrap().1, None);
    assert_eq!(slots.slot(9).unwrap().active, 3);
    assert_eq!(slots.take(3).unwrap().1, None);
    assert_eq!(slots.take(1).unwrap().1, Some(9));
    assert!(slots.take(1).is_none());
}

#[test]
fn repair_drops_dead_charts_and_never_a_panel() {
    let mut slots = Arrangement {
        slots: vec![
            Slot {
                active: 7,
                tabs: vec![Content::Chart(7), panel(3, PanelKind::Unknown("x".into()))],
                ..Slot::new(9, Content::Chart(7))
            },
            Slot::new(10, Content::Chart(8)),
        ],
        ..Default::default()
    };
    assert_eq!(slots.repair(&[1]), [1, 9]);
    assert_eq!(slots.slots.len(), 1);
    assert_eq!(slots.slots[0].active, 3);
}

#[test]
fn what_an_older_version_does_not_know_is_carried_over_a_save() {
    let old = json!({
        "id": 1, "new_field": 5, "known": 1,
        "charts": [{"id": 1, "glow": 2, "symbol": "A"}, {"id": 2, "glow": 3}],
        "panels": {"slots": [{"id": 4, "tabs": [{"panel": {"id": 6, "extra": 1}}]}]}
    });
    let known = json!({
        "id": 1, "known": 1, "charts": [{"id": 1, "symbol": "A"}, {"id": 2}],
        "panels": {"slots": [{"id": 4, "tabs": [{"panel": {"id": 6}}]}]}
    });
    // Chart 2 was closed, `known` cleared on purpose, and chart 1 moved behind a new one.
    let mut new = json!({
        "id": 1, "charts": [{"id": 3}, {"id": 1, "symbol": "B"}],
        "panels": {"slots": [{"id": 4, "tabs": [{"panel": {"id": 6}}]}]}
    });
    carry_unknown(&old, &known, &mut new);
    assert_eq!(
        new,
        json!({
            "id": 1, "new_field": 5,
            "charts": [{"id": 3}, {"id": 1, "symbol": "B", "glow": 2}],
            "panels": {"slots": [{"id": 4, "tabs": [{"panel": {"id": 6, "extra": 1}}]}]}
        })
    );
}

#[test]
fn a_row_of_a_newer_version_is_not_read() {
    let layout =
        json!({"id": 1, "name": "A", "timeframe": "Hour", "created_at_ms": 0, "charts": []});
    let mut row = record::converted(1, layout);
    assert!(record::decode(&row).is_some_and(|view| view.panels.is_some()));
    row["version"] = json!(record::VERSION + 1);
    assert!(record::decode(&row).is_none());
    row.as_object_mut().unwrap().remove("version");
    assert!(!record::readable(&row));
}

// MARK: Sleep

/// The promises of the design (`docs/panels.md`): changing one is a decision, not a slip.
#[test]
fn the_default_limits_are_the_promised_ones() {
    assert_eq!(WARM, Duration::from_secs(30));
    assert_eq!(CHART_WARM, Duration::from_secs(600));
    assert_eq!((KEPT_LIMIT, KEPT_TOTAL), (256 * 1024, 8 * 1024 * 1024));
}

#[test]
fn a_hidden_view_lets_go_of_requests_at_once_and_of_data_later() {
    let start = Instant::now();
    let after = |seconds| start + Duration::from_secs(seconds);
    let mut view = Wakefulness::default();
    assert_eq!(view.step(true, start, WARM), Turn::Stay);
    assert_eq!(view.step(false, start, WARM), Turn::Release);
    assert_eq!(view.due(after(10), WARM), Some(Duration::from_secs(20)));
    assert_eq!(view.step(false, after(29), WARM), Turn::Stay);
    assert_eq!(
        view.step(true, after(29), WARM),
        Turn::Wake { asleep: false }
    );
    assert_eq!(view.step(false, after(40), WARM), Turn::Release);
    assert_eq!(view.step(false, after(70), WARM), Turn::Sleep);
    assert_eq!(view.due(after(70), WARM), None);
    assert_eq!(view.step(false, after(99), WARM), Turn::Stay);
    assert_eq!(
        view.step(true, after(100), WARM),
        Turn::Wake { asleep: true }
    );
    assert_eq!(view, Wakefulness::Live);
}

fn kept(rows: usize, width: usize) -> Kept {
    Kept {
        rows: vec![vec!["x".repeat(width)]; rows],
        scroll: 12.0,
        ..Default::default()
    }
}

#[test]
fn a_view_keeps_no_more_than_its_share() {
    let mut larder = Larder::default();
    larder.put((1, 1), kept(1_000, 1_000));
    let small = larder.take((1, 1)).expect("kept");
    assert!(small.size() <= KEPT_LIMIT && small.rows.len() > 200);
    assert_eq!(small.scroll, 12.0);
    assert_eq!(larder.size(), 0);
}

#[test]
fn full_the_larder_drops_what_fell_asleep_first() {
    let mut larder = Larder::default();
    for view in 0..100 {
        larder.put((1, view), kept(1_000, 1_000));
        assert!(larder.size() <= KEPT_TOTAL);
    }
    assert!(larder.take((1, 0)).is_none());
    assert!(larder.take((1, 99)).is_some());
    let held = larder.count();
    // The same view again replaces what it kept.
    larder.put((1, 98), kept(1, 1));
    assert_eq!(larder.count(), held);
}

#[test]
fn a_table_far_too_long_is_cut_at_once_and_from_the_bottom() {
    let row = |n: usize| vec![format!("ROW{n:06}"), "1.00".into(), "+1.00%".into()];
    let kept = Kept {
        rows: (0..100_000).map(row).collect(),
        ..Kept::default()
    };
    let mut larder = Larder::default();
    let start = std::time::Instant::now();
    larder.put((1, 1), kept);
    // Counting what is left again for each row dropped took minutes.
    assert!(start.elapsed() < std::time::Duration::from_secs(5));
    let kept = larder.take((1, 1)).unwrap();
    assert!(kept.size() <= KEPT_LIMIT && kept.size() > KEPT_LIMIT - 1024);
    assert_eq!(kept.rows[0], row(0));
}
