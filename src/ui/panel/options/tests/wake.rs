use super::*;

#[test]
fn sleeping_keeps_only_the_drawn_rows_and_wakes_with_their_time_and_contracts() {
    let s = fixture();
    let mut page = OptionChain::default();
    page.selection.sync(&s);
    page.selection.first = Some(20);
    page.selection.sides = Sides::Puts;
    let mut screen = Screen::new(vec2(320., 220.));
    screen.run(Vec::new(), |_| {});
    show(&mut page, &mut screen, &s);
    let before = page.wants().clone();
    let kept = page.sleep(&s);
    assert_eq!(kept.frame.quotes.len(), before.quotes.len());
    assert!(kept.frame.quotes.len() < s.quotes.len());
    assert_eq!(kept.frame.confirmed_ms, s.confirmed_ms);
    let mut page = OptionChain::wake(kept);
    let loading = Snapshot::loading(s.underlying.clone(), s.today, NOW + 90_000, s.generation);
    let frame = show(&mut page, &mut screen, &loading);
    assert!(
        Screen::words(&frame).contains(&tr!("Snapshot · {time}", time = clock(s.confirmed_ms)))
    );
    assert_eq!(page.wants().quotes[0], before.quotes[0]);
    assert!(
        page.wants()
            .quotes
            .iter()
            .all(|c| before.quotes.contains(c))
    );
    show(&mut page, &mut screen, &s);
    assert_eq!(page.wants(), &before);
    let kept = page.sleep(&s);
    let mut page = OptionChain::wake(kept);
    let other = Snapshot::loading(
        s.underlying.clone(),
        s.today,
        NOW + 100_000,
        s.generation + 1,
    );
    let frame = show(&mut page, &mut screen, &other);
    assert!(
        !Screen::words(&frame).contains(&tr!("Snapshot · {time}", time = clock(s.confirmed_ms)))
    );
    assert!(page.wants().quotes.is_empty());
}

#[test]
#[ignore = "times a hundred first-frame restores in a warm renderer"]
fn wake_budget() {
    use std::time::{Duration, Instant};
    for size in [vec2(320., 220.), vec2(650., 420.), vec2(1190., 640.)] {
        let s = fixture();
        let loading = Snapshot::loading(s.underlying.clone(), s.today, NOW + 10_000, s.generation);
        let mut page = OptionChain::default();
        page.selection.strikes = None;
        let mut screen = Screen::new(size);
        screen.run(vec![], |_| {});
        show(&mut page, &mut screen, &s);
        let initial = page.wants().clone();
        let mut elapsed = vec![];
        for _ in 0..100 {
            let kept = page.sleep(&s);
            assert_eq!(kept.frame.quotes.len(), initial.quotes.len());
            let t = Instant::now();
            page = OptionChain::wake(kept);
            let output = show(&mut page, &mut screen, &loading);
            let prims = screen
                .ctx
                .tessellate(output.shapes, output.pixels_per_point);
            elapsed.push(t.elapsed());
            assert!(!prims.is_empty());
            assert_eq!(page.wants().quotes[0], initial.quotes[0]);
            show(&mut page, &mut screen, &s);
            assert_eq!(page.wants(), &initial);
        }
        elapsed.sort_unstable();
        eprintln!(
            "{size:?} · {} contracts · 100 wakes · median {:?} · p95 {:?} · max {:?}",
            initial.quotes.len(),
            elapsed[49],
            elapsed[94],
            elapsed[99]
        );
        assert!(elapsed[99] < Duration::from_millis(100));
    }
}

#[test]
fn a_reloading_chain_yields_to_current_details_and_never_asks_for_a_removed_expiry() {
    for case in [
        "details",
        "removed",
        "expired",
        "before-catalog",
        "empty",
        "read-only",
    ] {
        let s = fixture();
        let mut screen = Screen::new(vec2(650., 420.));
        screen.run(vec![], |_| {});
        let mut page = OptionChain::default();
        show(&mut page, &mut screen, &s);
        page = OptionChain::wake(page.sleep(&s));
        let mut next = s.clone();
        next.state = State::Loading;
        next.confirmed_ms = None;
        next.quotes.clear();
        next.chains.clear();
        match case {
            "details" => next.chains.push(s.chains[0].clone()),
            "read-only" => next.state = State::ReadOnly("API".into()),
            "removed" => next.expiries = s.expiries[1..].to_vec().into(),
            "before-catalog" => {
                next.today = next.expiries[0].day + 1;
                next.catalog_ms = None;
                next.expiries = Catalog::default();
            }
            "expired" => next.today = next.expiries[0].day + 1,
            _ => next.expiries = Catalog::default(),
        }
        let frame = show(&mut page, &mut screen, &next);
        let words = Screen::words(&frame);
        assert!(
            !words.contains(&tr!("Snapshot · {time}", time = clock(s.confirmed_ms))),
            "{case}"
        );
        assert!(
            !words.contains(&price(s.quotes[&31].data[Column::Ask].unwrap().value)),
            "{case}"
        );
        assert_eq!(
            page.wants().expiry.as_ref(),
            next.available().next(),
            "{case}"
        );
        assert_eq!(page.wants().quotes.is_empty(), case != "details", "{case}");
        assert_eq!(words.contains(&price(100.)), case == "details", "{case}");
    }
}

#[test]
fn waking_restores_the_drawer_and_requests_even_its_offscreen_legs() {
    let s = fixture();
    let mut page = strategy(&s, Strategy::IronCondor);
    let mut screen = Screen::new(vec2(320., 220.));
    screen.run(vec![], |_| {});
    show(&mut page, &mut screen, &s);
    let before = page.wants().clone();
    assert_eq!(before.focused, 4);
    let loading = Snapshot::loading(s.underlying.clone(), s.today, NOW + 10000, s.generation);
    for _ in 0..2 {
        page = OptionChain::wake(page.sleep(&s));
        let frame = show(&mut page, &mut screen, &loading);
        assert_eq!(page.wants().focused, 4);
        assert_eq!(page.wants().quotes, before.quotes);
        assert!(Screen::words(&frame).contains(&words::strategy(Strategy::IronCondor).to_string()));
        let frame = show(&mut page, &mut screen, &s);
        assert!(Screen::words(&frame).contains(&words::strategy(Strategy::IronCondor).to_string()));
    }
    let mut masked = s.clone();
    masked.masked = true;
    show(&mut page, &mut screen, &masked);
    assert_eq!(page.wants().focused, 0);
    assert_eq!(page.selection.basket.legs().len(), 4);
    let kept = page.sleep(&masked);
    assert!(kept.frame.positions.is_empty());
    assert_eq!(kept.frame.quotes.len(), 1);
    page = OptionChain::wake(kept);
    screen.size = vec2(320., 130.);
    show(&mut page, &mut screen, &s);
    assert_eq!(page.wants().focused, 0);
}

#[test]
fn a_sleep_cannot_rearm_an_unavailable_combo() {
    let mut s = fixture();
    let mut page = strategy(&s, Strategy::Vertical);
    let mut screen = Screen::new(vec2(900., 480.));
    screen.run(vec![], |_| {});
    s.spot = None;
    page.builder
        .choose(&mut page.selection, &s, Strategy::Straddle);
    let mut view = viewer(vec2(900., 480.));
    show(&mut page, &mut screen, &s);
    page = OptionChain::wake(page.sleep(&s));
    let mut frame = |ui: &mut Ui| assert!(page.show(ui, &s).is_empty());
    view.frame(vec![], &mut frame);
    view.click_text(tr!("Review combo"), &mut frame);
}
