//! Run this test alone with --ignored --nocapture --test-threads=1. Cards
//! render generated candles in this process. No market or gateway is involved.
use super::*;
use crate::model::{IndicatorConfig, Tool, chart::price_scale::PriceScaleMode};
use crate::ui::{ReplayChartFrame, chart::card::ChartCard, drawing::layer::DrawingFrame};
use local_charts_market_core::{DataSource, InstrumentId, Kline, Timeframe};
use std::time::{Duration, Instant};

// Windows Diagnostics reports private commit, rounded to MiB. Linux gives
// resident private pages instead. Compare like counters on one machine.
#[cfg(windows)]
fn private_kib() -> Option<u64> {
    let sample = crate::service::system::resources::Meter::default().sample()?;
    Some(sample.private_mib as u64 * 1024)
}

#[cfg(not(windows))]
fn private_kib() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/self/smaps_rollup").ok()?;
    Some(
        text.lines()
            .filter(|s| s.starts_with("Private_"))
            .filter_map(|s| s.split_whitespace().nth(1)?.parse::<u64>().ok())
            .sum(),
    )
}

fn cpu_ns() -> Option<u64> {
    std::fs::read_to_string("/proc/thread-self/schedstat")
        .ok()?
        .split_whitespace()
        .next()?
        .parse()
        .ok()
}

fn slot(index: usize) -> Rect {
    Rect::from_min_size(
        egui::pos2((index % 4) as f32 * SMALL.x, (index / 4) as f32 * SMALL.y),
        SMALL,
    )
}

struct Desk {
    ctx: egui::Context,
    cards: Vec<ChartCard>,
    candles: Arc<Vec<Kline>>,
    charts: Duration,
    news: Duration,
}

impl Desk {
    fn new() -> Self {
        let ctx = egui::Context::default();
        theme::install_offscreen(&ctx);
        let cards = (0..11)
            .map(|_| {
                let mut card = ChartCard::default();
                card.set_timeframe(Timeframe::HOUR_1);
                card
            })
            .collect();
        let start = (NOW.div_euclid(3_600_000) - 599) * 3_600_000;
        let candles = (0..600)
            .map(|bar| {
                let price = 85. + (bar as f64 / 8.).sin() * 5. + bar as f64 / 10.;
                Kline {
                    open_time: start + bar * 3_600_000,
                    close_time: start + (bar + 1) * 3_600_000 - 1,
                    open: price,
                    high: price + 1.,
                    low: price - 1.,
                    close: price + 0.5,
                    volume: 100. + bar as f64,
                }
            })
            .collect();
        Self {
            ctx,
            cards,
            candles: Arc::new(candles),
            charts: Duration::ZERO,
            news: Duration::ZERO,
        }
    }

    fn page(&self) -> Snapshot {
        let mut snap = sample(MAX_HEADLINES);
        snap.context.symbol.as_mut().unwrap().us_ticker = Some("NWIN".into());
        for (row, candle) in Arc::make_mut(&mut snap.page.rows)
            .iter_mut()
            .zip(self.candles.iter().rev().skip(30))
        {
            row.cursor.published = Some(candle.open_time);
        }
        snap
    }

    fn frame(&mut self, mut panel: Option<(&mut View, &Snapshot)>) -> egui::FullOutput {
        let raw = egui::RawInput {
            screen_rect: Some(Rect::from_min_size(
                egui::Pos2::ZERO,
                vec2(SMALL.x * 4., SMALL.y * 3.),
            )),
            ..Default::default()
        };
        self.charts = Duration::ZERO;
        self.news = Duration::ZERO;
        let mut frame = self.ctx.run_ui(raw, |ui| {
            let start = Instant::now();
            for (i, card) in self.cards.iter_mut().enumerate() {
                let mut area = ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(slot(i)));
                area.set_clip_rect(slot(i));
                let mut drawing = DrawingFrame::new(&[], Tool::Cursor, None, 1)
                    .with_view(Timeframe::HOUR_1, false);
                card.body(
                    &mut area,
                    if i == 0 { "NWIN" } else { "ABC" },
                    &self.candles,
                    None,
                    None,
                    PriceScaleMode::Regular,
                    if i == 0 {
                        DataSource::Yahoo
                    } else {
                        DataSource::Binance
                    },
                    &IndicatorConfig::default(),
                    None,
                    i as u64 + 1,
                    &mut drawing,
                    &mut ReplayChartFrame::default(),
                );
            }
            self.charts += start.elapsed();
            if let Some((view, snap)) = panel.as_mut() {
                let start = Instant::now();
                let prices = Prices::new(
                    InstrumentId::new(DataSource::Yahoo, "NWIN"),
                    Topic::Us("NWIN".into()),
                    &self.candles,
                    Timeframe::HOUR_1,
                    NOW,
                    NOW,
                    false,
                );
                assert!(
                    view.show_with_prices(&mut pane(ui, slot(11), "news"), snap, prices.as_ref())
                        .is_empty()
                );
                self.news += start.elapsed();
            }
        });
        // This measures UI work before texture upload or GPU presentation.
        frame.textures_delta.clear();
        frame
    }

    fn measure(&mut self, mut panel: Option<(&mut View, &Snapshot)>) {
        let begin = Instant::now();
        let cpu = cpu_ns();
        let mut costs = Vec::with_capacity(100);
        for _ in 0..100 {
            self.frame(panel.as_mut().map(|(view, snap)| (&mut **view, *snap)));
            costs.push((self.charts, self.news));
        }
        costs.sort_unstable_by_key(|p| p.0);
        eprintln!("11 charts median {:?}, max {:?}", costs[49].0, costs[99].0);
        costs.sort_unstable_by_key(|p| p.1);
        eprintln!("News median {:?}, max {:?}", costs[49].1, costs[99].1);
        let cpu = cpu
            .zip(cpu_ns())
            .map(|(a, b)| Duration::from_nanos(b - a) / 100);
        eprintln!(
            "11 charts, news={}, per frame wall {:?}, UI CPU {cpu:?}",
            panel.is_some(),
            begin.elapsed() / 100
        );
        #[cfg(windows)]
        self.process_usage(panel);
    }

    // Diagnostics samples at most once a second. Use a separate pass so
    // measuring process CPU cannot change the 100 frame timings above.
    #[cfg(windows)]
    fn process_usage(&mut self, mut panel: Option<(&mut View, &Snapshot)>) {
        use crate::service::system::resources::{INTERVAL, Meter};
        let mut meter = Meter::default();
        if meter.sample().is_none() {
            return;
        }
        let start = Instant::now();
        let mut frames = 0;
        while start.elapsed() < INTERVAL {
            self.frame(panel.as_mut().map(|(view, snap)| (&mut **view, *snap)));
            frames += 1;
        }
        if let Some(usage) = meter.sample()
            && let Some(cpu) = usage.cpu
        {
            eprintln!(
                "Windows News={} {frames} frames, process CPU {cpu:.2}%, working set {} MiB, private commit {} MiB",
                panel.is_some(),
                usage.ram_mib,
                usage.private_mib
            );
        }
    }
}

#[test]
#[ignore = "measures the News slot beside eleven offline charts"]
fn measure_news_in_a_twelve_slot_desk() {
    let mut desk = Desk::new();
    for _ in 0..6 {
        desk.frame(None);
    }
    desk.measure(None);
    let before = private_kib();
    let begin = Instant::now();
    let mut view = View::new(12);
    let mut snap = desk.page();
    let frame = desk.frame(Some((&mut view, &snap)));
    let open = begin.elapsed();
    assert!(
        Screen::words(&frame)
            .iter()
            .any(|s| s == &*snap.page.rows[0].title)
    );
    assert!(
        Screen::words(&frame)
            .iter()
            .any(|word| word == "Since publication")
    );
    drop(frame);
    desk.measure(Some((&mut view, &snap)));
    let opened = private_kib();
    let mut times = Vec::new();
    let mut news = Vec::new();
    let mut largest = 0;
    for _ in 0..100 {
        let kept = view.sleep(&snap);
        assert_eq!(
            Arc::strong_count(&desk.candles),
            1,
            "no prices retained on sleep"
        );
        largest = largest.max(kept.retained_bytes());
        let start = Instant::now();
        view = View::wake(12, kept);
        let frame = desk.frame(Some((&mut view, &snap)));
        let duration = start.elapsed();
        if duration >= Duration::from_millis(100) {
            eprintln!(
                "slow wake {} total {duration:?}, charts {:?}, News {:?}",
                times.len(),
                desk.charts,
                desk.news
            );
        }
        times.push(duration);
        news.push(desk.news);
        assert!(Screen::words(&frame).iter().any(|s| s.contains("Snapshot")));
        let frame = desk.frame(Some((&mut view, &snap)));
        assert!(!Screen::words(&frame).iter().any(|s| s.contains("Snapshot")));
    }
    times.sort_unstable();
    news.sort_unstable();
    eprintln!("News wake UI median {:?}, max {:?}", news[49], news[99]);
    let after = private_kib();
    let kept = view.sleep(&snap);
    snap.page = Page::default();
    drop(snap);
    for _ in 0..5 {
        desk.frame(None);
    }
    let asleep = private_kib();
    drop(kept);
    eprintln!(
        "open {open:?}, 100 wakes median {:?} p95 {:?} max {:?}, largest Kept {largest} bytes",
        times[49], times[94], times[99]
    );
    eprintln!(
        "private KiB before {before:?}, open {opened:?}, after 100 {after:?}, asleep {asleep:?}, closed {:?}",
        private_kib()
    );
    assert!(largest <= 256 * 1024);
    assert!(open < Duration::from_millis(100));
    assert!(times[99] < Duration::from_millis(100));
}

#[test]
#[ignore = "checks retention across 500 page replacements and 100 closes beside eleven charts"]
fn measure_news_retention() {
    let mut desk = Desk::new();
    for _ in 0..6 {
        desk.frame(None);
    }
    let mut retained = 0;
    for cycle in 0_u64..100 {
        let mut view = View::new(12);
        let mut snap = desk.page();
        let mut shown = Arc::downgrade(&snap.page.rows[0].title);
        for page in 0..5 {
            // Simulate new publications on every pass, keeping the view id.
            snap.revision = cycle * 5 + page + 1;
            Arc::make_mut(&mut snap.page.rows)[0].title =
                format!("Market report {}", snap.revision).into();
            shown = Arc::downgrade(&snap.page.rows[0].title);
            let offscreen = Arc::downgrade(&snap.page.rows[MAX_HEADLINES - 1].title);
            let old_page = Arc::downgrade(&snap.page.rows);
            desk.frame(Some((&mut view, &snap)));
            let kept = view.sleep(&snap);
            retained = retained.max(kept.retained_bytes());
            snap = desk.page();
            assert!(old_page.upgrade().is_none() && offscreen.upgrade().is_none());
            assert!(shown.upgrade().is_some());
            view = View::wake(12, kept);
            desk.frame(Some((&mut view, &snap)));
        }
        drop(view);
        drop(snap);
        desk.frame(None);
        assert!(shown.upgrade().is_none());
        if cycle.is_multiple_of(10) || cycle == 99 {
            eprintln!(
                "after {} closes, private KiB {:?}, largest Kept {retained}",
                cycle + 1,
                private_kib()
            );
        }
    }
    assert!(retained <= 256 * 1024);
}
