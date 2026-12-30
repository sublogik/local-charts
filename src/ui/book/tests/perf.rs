use super::*;
use std::time::Instant;

fn percentile(times: &mut [u128], percent: usize) -> u128 {
    times.sort_unstable();
    times[(times.len() - 1) * percent / 100]
}

#[test]
#[ignore = "measures 100 sleep/wake cycles with a full tape"]
fn measure_book_wakes() {
    let mut f = Fixture::new();
    f.append(PRINT_LIMIT);
    let live = f.view();
    let empty = Market::new(f.market.contract.clone());
    let mut waking = f.view();
    waking.state = State::Loading;
    waking.market = &empty;
    for page in PAGES {
        let mut r = Rig::new(page, LARGE);
        let start = Instant::now();
        r.still(&live);
        let opening = start.elapsed().as_micros();
        r.settle(&live);
        let mut first = Vec::new();
        let mut second = Vec::new();
        let mut idle = Vec::new();
        let mut kept = None;
        for _ in 0..100 {
            let bytes = r.sleep_wake();
            assert!(bytes <= 256 * 1024);
            assert_eq!(*kept.get_or_insert(bytes), bytes);
            let start = Instant::now();
            let out = r.still(&waking);
            first.push(start.elapsed().as_micros());
            assert!(Screen::words(&out).iter().any(|w| w.contains("Snapshot")));
            let start = Instant::now();
            r.still(&live);
            second.push(start.elapsed().as_micros());
            let start = Instant::now();
            r.still(&live);
            idle.push(start.elapsed().as_micros());
            assert_eq!(r.panel.cells.misses, 0);
        }
        println!(
            "{page:?} 100 wakes, {} B kept, opening {opening} µs, wake p95/max {}/{} µs, ready p95 {} µs, steady p95 {} µs",
            kept.unwrap(),
            percentile(&mut first, 95),
            percentile(&mut first, 100),
            percentile(&mut second, 95),
            percentile(&mut idle, 95)
        );
    }
}

#[test]
#[ignore = "measures a dozen compact panels in one egui frame"]
fn measure_twelve_books() {
    let mut f = Fixture::new();
    f.append(PRINT_LIMIT);
    let mut screen = Screen::new(vec2(1280., 660.));
    let mut panels: Vec<_> = (0..12)
        .map(|i| Panel::new(i as u64, PAGES[i % 3]))
        .collect();
    for moving in [false, true] {
        let mut times = vec![];
        for frame in 0..110 {
            if moving {
                f.append(1);
            }
            let start = Instant::now();
            screen.run(vec![], |ui| {
                for (i, panel) in panels.iter_mut().enumerate() {
                    let pos = pos2((i % 4) as f32 * SMALL_SLOT.x, (i / 4) as f32 * SMALL_SLOT.y);
                    let mut slot = ui.new_child(
                        UiBuilder::new()
                            .id_salt(i)
                            .max_rect(Rect::from_min_size(pos, SMALL_SLOT)),
                    );
                    assert!(panel.show(&mut slot, &f.view()).is_empty());
                    if frame >= 10 && !moving {
                        assert_eq!(panel.cells.misses, 0);
                    }
                }
            });
            if frame >= 10 {
                times.push(start.elapsed().as_micros());
            }
        }
        println!(
            "12 slots, advancing={moving}, frame p50/p95/max {}/{}/{} µs",
            percentile(&mut times, 50),
            percentile(&mut times, 95),
            percentile(&mut times, 100)
        );
    }
}
#[test]
#[ignore = "compares steady frames with twelve chart cards with and without three moving book panels"]
fn measure_books_beside_twelve_charts() {
    use crate::model::{IndicatorConfig, Tool};
    use crate::ui::chart::card::ChartCard;
    use crate::ui::drawing::layer::DrawingFrame;
    use local_charts_market_core::{DataSource, Kline};

    let mut screen = Screen::new(vec2(1280., 880.));
    let mut f = Fixture::new();
    f.append(PRINT_LIMIT);
    let mut panels: Vec<_> = PAGES
        .into_iter()
        .enumerate()
        .map(|(i, p)| Panel::new(50 + i as u64, p))
        .collect();
    let mut cards: Vec<_> = (0..12).map(|_| ChartCard::default()).collect();
    let candles: Vec<_> = (0..5000)
        .map(|i| {
            let close = 273. + (i as f64 * 0.13).sin();
            let open_time = NOW - (5000 - i) * 86_400_000;
            Kline {
                open_time,
                close_time: open_time + 86_400_000 - 1,
                open: close - 0.03,
                close,
                high: close + 0.07,
                low: close - 0.15,
                volume: 100. + (i % 9) as f64,
            }
        })
        .collect();
    let indicators = IndicatorConfig::default();
    let mut baseline = vec![];
    let mut combined = vec![];
    let mut views = vec![];
    for frame in 0..220 {
        let with_books = frame % 2 == 1;
        if with_books {
            f.append(1);
        }
        let mut panel_time = 0;
        let start = Instant::now();
        screen.run(vec![], |ui| {
            for (i, card) in cards.iter_mut().enumerate() {
                let pos = pos2((i % 4) as f32 * SMALL_SLOT.x, (i / 4) as f32 * SMALL_SLOT.y);
                let rect = Rect::from_min_size(pos, SMALL_SLOT);
                let mut slot = ui.new_child(UiBuilder::new().id_salt(i).max_rect(rect));
                slot.shrink_clip_rect(rect);
                card.body(
                    &mut slot,
                    "XYZ",
                    &candles,
                    None,
                    None,
                    Default::default(),
                    DataSource::Ibkr,
                    &indicators,
                    None,
                    i as u64 + 1,
                    &mut DrawingFrame::new(&[], Tool::Cursor, None, 1),
                    &mut Default::default(),
                );
            }
            if with_books {
                let begin = Instant::now();
                for (i, panel) in panels.iter_mut().enumerate() {
                    let pos = pos2(i as f32 * SMALL_SLOT.x, 3. * SMALL_SLOT.y);
                    let mut slot = ui.new_child(
                        UiBuilder::new()
                            .id_salt(50 + i)
                            .max_rect(Rect::from_min_size(pos, SMALL_SLOT)),
                    );
                    assert!(panel.show(&mut slot, &f.view()).is_empty());
                }
                panel_time = begin.elapsed().as_micros();
            }
        });
        if frame >= 20 {
            if with_books {
                combined.push(start.elapsed().as_micros());
                views.push(panel_time);
            } else {
                baseline.push(start.elapsed().as_micros());
            }
        }
    }
    for (name, times) in [
        ("12 charts", baseline),
        ("12 charts and books", combined),
        ("3 advancing books", views),
    ] {
        let mut times = times;
        println!(
            "{name}, 100 frames p50/p95/max {}/{}/{} µs",
            percentile(&mut times, 50),
            percentile(&mut times, 95),
            percentile(&mut times, 100)
        );
    }
}
