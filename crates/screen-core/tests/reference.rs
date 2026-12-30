//! Deliberately row-oriented, no indexes or mask operations.
use local_charts_screen_core::{
    Direction::*,
    Factor::{self, *},
    Listing, Screen, Table,
};

struct Random(u32);
impl Random {
    fn next(&mut self, bound: u32) -> u32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) % bound
    }
}

const FACTORS: [Factor; 6] = [
    Change,
    Gap,
    ReturnOnEquity,
    NetMargin,
    EarningsGrowth,
    EpsGrowth,
];
fn data(rng: &mut Random, n: usize) -> Table<'static> {
    let mut t = Table::new(
        (0..n)
            .map(|row| Listing {
                id: (n - row) as u32,
                sector: rng.next(4) as u16,
                ..Listing::default()
            })
            .collect(),
    )
    .unwrap();
    for f in FACTORS {
        let values = (0..n)
            .map(|_| match rng.next(12) {
                0 => f32::NAN,
                1 => -0.,
                _ => rng.next(31) as f32 - 15.,
            })
            .collect();
        t.add(f, rng.next(50000) as i32, values).unwrap();
    }
    t
}

#[test]
fn mixed_moves_match_a_fresh_scan() {
    let mut rng = Random(951);
    for n in [0, 1, 2, 13, 63, 64, 65, 127, 128, 129, 535, 1025] {
        let table = data(&mut rng, n);
        let bytes = table.encode();
        let loaded = Table::decode(&bytes).unwrap();
        let mut screen = Screen::new(&loaded);
        let mut filters = [None; 6];
        let mut selected = vec![false; n];
        let get = |f, row: usize| table.column(f).unwrap().values[row];
        for step in 0..60 {
            let sector = rng.next(5) as u16;
            screen.set_universe(|l| sector == 4 || l.sector == sector);
            let i = rng.next(6) as usize;
            let low = rng.next(31) as f32 - 20.;
            let high = low + rng.next(30) as f32;
            filters[i] = (rng.next(3) != 0).then_some((low, high));
            screen
                .set_range(FACTORS[i], filters[i].map(|(a, b)| a..=b))
                .unwrap();
            let passes = |j: usize, row: usize| {
                filters[j].is_none_or(|(a, b)| {
                    let x = get(FACTORS[j], row);
                    a <= x && x <= b
                })
            };
            let mut rows: Vec<_> = (0..n)
                .filter(|&row| {
                    (sector == 4 || table.listings()[row].sector == sector)
                        && (0..6).all(|j| passes(j, row))
                })
                .collect();
            assert_eq!(screen.matches().rows().collect::<Vec<_>>(), rows);
            assert_eq!(screen.matches().count(), rows.len());
            for (j, f) in FACTORS.into_iter().enumerate() {
                let mask = screen.filter_mask(f);
                assert_eq!(mask.is_some(), filters[j].is_some());
                if let Some(mask) = mask {
                    assert_eq!(
                        mask.rows().collect::<Vec<_>>(),
                        (0..n).filter(|&r| passes(j, r)).collect::<Vec<_>>()
                    );
                }
            }

            if step % 9 == 0 {
                screen.select_matches();
                for (row, flag) in selected.iter_mut().enumerate() {
                    *flag = rows.contains(&row);
                }
            } else if step % 11 == 0 {
                screen.clear_selection();
                selected.fill(false);
            } else if n > 0 {
                let row = rng.next(n as u32) as usize;
                selected[row] = !selected[row];
                screen.select(row, selected[row]).unwrap();
            }
            let f = FACTORS[rng.next(6) as usize];
            let mut bins = vec![99; rng.next(30) as usize];
            let mut distribution = screen.distribution(f, &mut bins).unwrap();
            let mut all: Vec<_> = (0..n)
                .map(|r| get(f, r))
                .filter(|x| x.is_finite())
                .collect();
            all.sort_by(f32::total_cmp);
            let mut sample: Vec<_> = rows
                .iter()
                .map(|&r| get(f, r))
                .filter(|x| x.is_finite())
                .collect();
            sample.sort_by(f32::total_cmp);
            assert_eq!(distribution.count, rows.len());
            assert_eq!(distribution.missing, rows.len() - sample.len());
            assert_eq!(
                distribution.extent,
                all.first().zip(all.last()).map(|(&a, &b)| (a, b))
            );
            let mut expected = vec![0; bins.len()];
            if !bins.is_empty() {
                for &x in &sample {
                    let min = all[0];
                    let width = all.last().unwrap() - min;
                    let mut index = 0;
                    if width > 0. {
                        while index + 1 < bins.len()
                            && (x - min) * bins.len() as f32 >= width * (index + 1) as f32
                        {
                            index += 1;
                        }
                    }
                    expected[index] += 1;
                }
            }
            assert_eq!(bins, expected);
            for p in [0., 0.1, 0.25, 0.5, 0.75, 1., -1., 1.1, f64::NAN] {
                let expected = (!sample.is_empty() && (0.0..=1.0).contains(&p)).then(|| {
                    let pos = p * (sample.len() - 1) as f64;
                    let a = f64::from(sample[pos.floor() as usize]);
                    let b = f64::from(sample[pos.ceil() as usize]);
                    (a + (b - a) * pos.fract()) as f32
                });
                assert_eq!(distribution.quantile(p), expected);
            }
            for direction in [Higher, Lower] {
                let key = |row| {
                    let x = get(f, row);
                    if x.is_nan() {
                        f32::INFINITY
                    } else if direction == Higher {
                        -x
                    } else {
                        x
                    }
                };
                rows.sort_by(|&a, &b| key(a).partial_cmp(&key(b)).unwrap());
                assert_eq!(screen.sorted(f, direction).unwrap(), rows);
                assert_eq!(
                    screen.selection().rows().collect::<Vec<_>>(),
                    (0..n).filter(|&r| selected[r]).collect::<Vec<_>>()
                );
            }
        }
    }
}

use local_charts_screen_core::{Error, Weight};

#[test]
fn ranking_matches_pairwise_percentiles_after_filter_changes() {
    let mut rng = Random(1259);
    for n in [0, 1, 2, 3, 15, 64, 65, 137, 255] {
        let table = data(&mut rng, n);
        let mut screen = Screen::new(&table);
        let value = |f, row: usize| table.column(f).unwrap().values[row];
        for length in 1..=6 {
            let weights: Vec<_> = FACTORS[..length]
                .iter()
                .map(|&factor| Weight {
                    factor,
                    direction: if rng.next(2) == 0 { Higher } else { Lower },
                    weight: 1. + rng.next(5) as f32,
                })
                .collect();
            screen.set_ranking(&weights).unwrap();
            for low in [None, Some(-10.), Some(0.), Some(13.), Some(16.), None] {
                screen
                    .set_range(Gap, low.map(|x| x..=f32::INFINITY))
                    .unwrap();
                let rows: Vec<_> = (0..n)
                    .filter(|&r| low.is_none_or(|x| value(Gap, r) >= x))
                    .collect();
                let mut expected = Vec::new();
                for &row in &rows {
                    // Exact: a fraction of whole numbers, so equal means equal.
                    let mut total = 0i128;
                    let (mut sum, mut over) = (0i128, 1i128);
                    let mut missing = None;
                    for spec in &weights {
                        let x = value(spec.factor, row);
                        if x.is_nan() {
                            missing = Some(spec.factor);
                            break;
                        }
                        let mut doubled = 0i128;
                        let mut opponents = 0i128;
                        for &other in &rows {
                            let y = value(spec.factor, other);
                            if row == other || y.is_nan() {
                                continue;
                            }
                            opponents += 1;
                            if x == y {
                                doubled += 1;
                            } else if (x > y) == (spec.direction == Higher) {
                                doubled += 2;
                            }
                        }
                        let (part, whole) = if opponents == 0 {
                            (1, 2)
                        } else {
                            (doubled, 2 * opponents)
                        };
                        let weight = spec.weight as i128;
                        total += weight;
                        sum = sum * whole + weight * part * over;
                        over *= whole;
                    }
                    expected.push((
                        row,
                        missing.is_none().then_some((sum, over * total)),
                        missing,
                    ));
                }
                expected.sort_by(|a, b| match (a.1, b.1) {
                    (Some((a, over_a)), Some((b, over_b))) => (b * over_a).cmp(&(a * over_b)),
                    (a, b) => b.is_some().cmp(&a.is_some()),
                });
                let mut bins = [0; 7];
                let (result, mut dist) = screen.rank_with_distribution(Change, &mut bins).unwrap();
                assert_eq!(result.len(), expected.len());
                for (actual, (row, score, missing)) in result.iter().zip(expected) {
                    assert_eq!((actual.row, actual.missing), (row, missing));
                    assert_eq!(actual.score.is_some(), score.is_some());
                    if let (Some(actual), Some((sum, over))) = (actual.score, score) {
                        assert!((actual - sum as f64 / over as f64).abs() < 1e-14);
                    }
                }
                assert_eq!(dist.count, rows.len());
                let summary = (dist.count, dist.missing, dist.quantile(0.5));
                let mut other = [0; 7];
                let mut direct = screen.distribution(Change, &mut other).unwrap();
                assert_eq!(
                    (direct.count, direct.missing, direct.quantile(0.5)),
                    summary
                );
                assert_eq!(bins, other);
            }
        }
    }
}

#[test]
fn missing_multiples_are_named_after_complete_rows_even_at_zero_score() {
    let mut table = data(&mut Random(2), 5);
    table
        .add(PriceToEarnings, 0, vec![0., 3., -1., 1., 2.])
        .unwrap();
    table
        .add(PriceToBook, 0, vec![0., 3., 1., 2., f32::NAN])
        .unwrap();
    let mut screen = Screen::new(&table);
    assert_eq!(screen.rank().unwrap_err(), Error::NoRanking);
    let pe = Weight::new(PriceToEarnings, 1.);
    let pb = Weight::new(PriceToBook, 2.);
    screen.set_ranking(&[pe, pb]).unwrap();
    for bad in [0., -1., f32::NAN, f32::INFINITY] {
        assert_eq!(
            screen.set_ranking(&[Weight::new(Last, bad)]),
            Err(Error::Absent(Last))
        );
        assert_eq!(
            screen.set_ranking(&[Weight::new(Gap, bad)]),
            Err(Error::InvalidWeight(Gap))
        );
    }
    assert_eq!(
        screen.set_ranking(&[pe, pe]),
        Err(Error::DuplicateFactor(PriceToEarnings))
    );
    let result = screen.rank().unwrap();
    assert_eq!(
        result.iter().map(|v| v.row).collect::<Vec<_>>(),
        [3, 1, 0, 2, 4]
    );
    assert_eq!(result[1].score, Some(0.));
    assert_eq!(result[2].missing, Some(PriceToEarnings));
    assert_eq!(result[4].missing, Some(PriceToBook));
    assert!(result[2..].iter().all(|v| v.score.is_none()));
    screen.set_ranking(&[]).unwrap();
    assert_eq!(screen.rank().unwrap_err(), Error::NoRanking);
}

#[test]
fn equal_blended_scores_are_equal_and_keep_table_order_for_any_factor_order() {
    let mut t = Table::new(
        (0..11)
            .map(|id| Listing {
                id,
                ..Listing::default()
            })
            .collect(),
    )
    .unwrap();
    // Rows 0, 1 and 2 hold places 1, 2 and 3 of eleven, each in another order.
    let columns = [
        (Change, [3., 1., 2., 0., 4., 5., 6., 7., 8., 9., 10.]),
        (Gap, [2., 3., 1., 0., 4., 5., 6., 7., 8., 9., 10.]),
        (NetMargin, [1., 2., 3., 0., 4., 5., 6., 7., 8., 9., 10.]),
    ];
    for (factor, values) in columns {
        t.add(factor, 0, values.to_vec()).unwrap();
    }
    let mut screen = Screen::new(&t);
    let [a, b, c] = columns.map(|(factor, _)| factor);
    for order in [
        [a, b, c],
        [a, c, b],
        [b, a, c],
        [b, c, a],
        [c, a, b],
        [c, b, a],
    ] {
        screen
            .set_ranking(&order.map(|f| Weight::new(f, 1.)))
            .unwrap();
        let ranked = screen.rank().unwrap();
        let rows: Vec<_> = ranked.iter().map(|r| r.row).collect();
        assert_eq!(rows, [10, 9, 8, 7, 6, 5, 4, 0, 1, 2, 3], "{order:?}");
        assert_eq!(ranked[7].score, ranked[8].score);
        assert_eq!(ranked[8].score, ranked[9].score);
    }
}

#[test]
fn a_small_weight_breaks_a_tie_even_when_f32_cannot_show_the_difference() {
    let mut t = Table::new(vec![
        Listing::default(),
        Listing {
            id: 1,
            ..Listing::default()
        },
    ])
    .unwrap();
    t.add(Change, 0, vec![-0., 0.]).unwrap();
    t.add(Gap, 0, vec![0., 1.]).unwrap();
    let mut screen = Screen::new(&t);
    screen
        .set_ranking(&[Weight::new(Change, 1.), Weight::new(Gap, 1e-9)])
        .unwrap();
    let ranked = screen.rank().unwrap();
    let a = ranked[0].score.unwrap();
    let b = ranked[1].score.unwrap();
    assert_eq!(a as f32, b as f32);
    assert!(a > b);
    assert_eq!(ranked[0].row, 1);
}

#[test]
fn empty_and_constant_distributions_keep_missing_separate() {
    let mut t = data(&mut Random(3), 65);
    t.add(PriceToEarnings, 0, vec![f32::NAN; 65]).unwrap();
    t.add(Volume, 0, vec![0.; 65]).unwrap();
    let mut screen = Screen::new(&t);
    let mut bins = [1; 3];
    let mut stats = screen.distribution(PriceToEarnings, &mut bins).unwrap();
    assert_eq!((stats.count, stats.missing, stats.extent), (65, 65, None));
    assert_eq!(stats.quantile(0.5), None);
    assert_eq!(bins, [0; 3]);
    let mut stats = screen.distribution(Volume, &mut bins).unwrap();
    assert_eq!(stats.quantile(0.5), Some(0.));
    assert_eq!(bins, [65, 0, 0]);
    screen
        .set_range(PriceToEarnings, Some(f32::NEG_INFINITY..=f32::INFINITY))
        .unwrap();
    assert_eq!(screen.matches().count(), 0);
}
