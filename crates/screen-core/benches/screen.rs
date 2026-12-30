//! cargo bench --locked -p local-charts-screen-core --bench screen
use local_charts_screen_core::{
    Factor::{self, *},
    Listing, Screen, Table, Weight,
};
use std::alloc::{GlobalAlloc, Layout, System};
use std::hint::black_box;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};
use std::time::Instant;

struct Count;
static ALLOCS: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static ALLOCATOR: Count = Count;

// SAFETY: pass each allocation and its original layout through to System.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        ALLOCS.fetch_add(1, Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

fn measure(label: &str, mut run: impl FnMut(usize)) {
    let mut times = [0u128; 101];
    let before = ALLOCS.load(Relaxed);
    for (i, time) in times.iter_mut().enumerate() {
        let start = Instant::now();
        run(i);
        *time = start.elapsed().as_nanos();
    }
    let allocations = ALLOCS.load(Relaxed) - before;
    times.sort_unstable();
    println!(
        "  {label}: median {:.3} ms, p95 {:.3} ms, {allocations} allocations across {} calls",
        times[50] as f64 / 1e6,
        times[95] as f64 / 1e6,
        times.len()
    );
    assert_eq!(allocations, 0);
}

fn main() {
    for n in [10_000, 60_000] {
        let mut table = Table::new(
            (0..n)
                .map(|id| Listing {
                    id,
                    ..Listing::default()
                })
                .collect(),
        )
        .unwrap();
        let mut seed = 91u32;
        let tied = [
            Rsi,
            Trades,
            DaysToEarnings,
            DaysSinceIpo,
            PutCallRatio,
            OpenInterest,
        ];
        for &factor in &Factor::ALL[..80] {
            let values = (0..n)
                .map(|_| {
                    seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                    if seed % 50 == 0 {
                        f32::NAN
                    } else {
                        let x = (seed >> 8) as f32 / 167772.16;
                        // Whole numbers: thousands of equal readings.
                        if tied.contains(&factor) { x.floor() } else { x }
                    }
                })
                .collect();
            table.add(factor, 20000, values).unwrap();
        }
        println!(
            "{n} x 80: {} bytes of f32, {} bytes encoded",
            n * 80 * 4,
            table.encode().len()
        );
        let mut screen = Screen::new(&table);
        for factor in [Volume, PriceToBook, RevenueGrowth] {
            screen.set_range(factor, Some(1.0..=99.0)).unwrap();
        }
        measure("move + count + 40 bars", |i| {
            let mut bins = [0; 40];
            screen
                .set_range(Last, Some((i % 35) as f32..=100.))
                .unwrap();
            let dist = screen.distribution(Last, &mut bins).unwrap();
            black_box((bins, dist.count));
        });
        let factors = [
            PriceToEarnings,
            PriceToBook,
            PriceToCashFlow,
            RevenueGrowth,
            DividendYield,
            NetMargin,
        ];
        let weights = std::array::from_fn::<_, 6, _>(|i| Weight::new(factors[i], (i + 1) as f32));
        let start = Instant::now();
        screen.set_ranking(&weights).unwrap();
        println!(
            "  build 6 column indexes once: {:.3} ms",
            start.elapsed().as_secs_f64() * 1000.
        );
        // What a ranked screen does on a slider move, with every filter on.
        let ranked_move = |label: &str, screen: &mut Screen<'_>| {
            measure(label, |i| {
                let mut bins = [0; 40];
                screen
                    .set_range(Last, Some((i % 35) as f32..=100.))
                    .unwrap();
                let (rows, dist) = screen.rank_with_distribution(Last, &mut bins).unwrap();
                assert!(rows.len() < n as usize && rows.len() == dist.count);
                black_box((bins, rows.len()));
            });
        };
        ranked_move("filtered move + six-factor rank + bars", &mut screen);
        screen
            .set_ranking(&tied.map(|factor| Weight::new(factor, 1.)))
            .unwrap();
        ranked_move("the same with tied columns", &mut screen);
        screen.set_ranking(&weights).unwrap();
        for factor in [Volume, PriceToBook, RevenueGrowth, Last] {
            screen.set_range(factor, None).unwrap();
        }
        measure("full six-factor rank", |_| {
            let rows = screen.rank().unwrap();
            assert_eq!(rows.len(), n as usize);
            black_box(rows);
        });
    }
}
