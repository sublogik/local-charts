//! Moving a slider must not allocate: the page does it on every pointer move.
use local_charts_screen_core::{Direction, Factor::*, Listing, Screen, Table, Weight};
use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    // Per thread, so the test harness's own threads are not counted.
    static ALLOCATIONS: Cell<usize> = const { Cell::new(0) };
}

struct Count;
#[global_allocator]
static ALLOCATOR: Count = Count;

// SAFETY: every call goes to System with its original layout. The counter needs no allocation.
unsafe impl GlobalAlloc for Count {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let _ = ALLOCATIONS.try_with(|n| n.set(n.get() + 1));
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, p: *mut u8, layout: Layout) {
        unsafe { System.dealloc(p, layout) }
    }
}

#[test]
fn slider_moves_ranks_sorts_and_selection_never_allocate() {
    let n = 3000;
    let mut table = Table::new(
        (0..n)
            .map(|id| Listing {
                id,
                sector: (id % 7) as u16,
                ..Listing::default()
            })
            .collect(),
    )
    .unwrap();
    // Few distinct values, so every rank has ties, and some missing ones.
    for (factor, step, values) in [(Last, 7, 40), (Change, 11, 5), (Gap, 13, 900)] {
        let column = (0..n)
            .map(|i| match i * step % 50 {
                0 => f32::NAN,
                _ => (i * step % values + 1) as f32,
            })
            .collect();
        table.add(factor, 1, column).unwrap();
    }
    let mut screen = Screen::new(&table);
    screen
        .set_ranking(&[
            Weight::new(Last, 1.),
            Weight::new(Change, 2.),
            Weight::new(Gap, 3.),
        ])
        .unwrap();

    let before = ALLOCATIONS.get();
    let mut seen = 0;
    for step in 0..30u16 {
        let mut bins = [0; 40];
        screen.set_universe(|l| l.sector != step % 7);
        screen.set_range(Last, Some(f32::from(step)..=39.)).unwrap();
        screen
            .set_range(Gap, (step % 2 == 0).then_some(1.0..=800.0))
            .unwrap();
        let (ranked, mut stats) = screen.rank_with_distribution(Last, &mut bins).unwrap();
        seen += ranked.len();
        assert!(stats.quantile(0.3).is_some());
        assert!(screen.distribution(Gap, &mut bins).unwrap().count > 0);
        assert!(!screen.rank().unwrap().is_empty());
        assert!(!screen.sorted(Change, Direction::Lower).unwrap().is_empty());
        screen.select_matches();
        screen.select(usize::from(step), true).unwrap();
        screen.clear_selection();
    }
    assert_eq!(ALLOCATIONS.get() - before, 0);
    assert!(seen > 0);
    // The counter works on this thread.
    drop(std::hint::black_box(vec![1u8]));
    assert_eq!(ALLOCATIONS.get() - before, 1);
}
