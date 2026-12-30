use super::*;

fn range(open: f64, high: f64, low: f64, close: f64) -> Bar {
    Bar {
        start_ms: 60_000,
        end_ms: 119_999,
        open,
        high,
        low,
        close,
    }
}

#[test]
fn two_flat_quotes_hide_a_round_trip() {
    let bar = range(5., 12., 4., 5.);
    assert_eq!(Side::between(bar.open, 10., bar.close, 10.), None);
    let hits: Vec<_> = bar.crossings(None, 10., 10.).collect();
    assert_eq!(
        hits,
        [
            Hit {
                side: Side::Up,
                price: 12.,
                level: 10.
            },
            Hit {
                side: Side::Down,
                price: 5.,
                level: 10.
            },
        ]
    );
    // A second upwards crossing could only be proved with the order of the wicks.
    let ambiguous = range(5., 12., 4., 11.);
    assert_eq!(ambiguous.crossings(None, 10., 10.).count(), 1);
}

#[test]
fn candle_must_fit_wholly_inside_the_watch_and_have_traded_prices() {
    let bar = range(5., 12., 4., 5.);
    assert!(bar.complete(60_000, 119_999));
    assert!(!bar.complete(60_001, 119_999));
    assert!(!bar.complete(0, 119_998));
    for bad in [
        range(f64::NAN, 12., 4., 5.),
        range(5., f64::INFINITY, 4., 5.),
        range(5., 12., 6., 7.),
        range(5., 6., 4., 7.),
        Bar { end_ms: 20, ..bar },
    ] {
        assert!(!bad.complete(0, i64::MAX));
    }
}

#[test]
fn a_sloped_channel_needs_an_unambiguous_wick() {
    let line = Line {
        start_ms: 0,
        start: 5.,
        end_ms: 60_000,
        end: 9.,
        offset: 1.,
    };
    assert_eq!(line.at(30_000), Some(8.));
    assert_eq!(line.at(120_000), Some(14.));
    assert_eq!(Line { end_ms: 0, ..line }.at(0), None);
    let bar = range(5., 12., 4., 5.);
    assert_eq!(bar.crossings(None, 10., 14.).count(), 0);
    assert_eq!(bar.crossings(None, 10., 12.).count(), 1);
    assert_eq!(bar.crossings(None, 10., 11.).count(), 2);
}

#[test]
fn claims_survive_a_gap_and_only_discharge_the_right_crossing_once() {
    let bar = range(5., 12., 4., 5.);
    let mut progress = Progress::default();
    progress.claims.push(Claim {
        after_ms: 0,
        at_ms: 180_000,
        side: Side::Up,
    });
    assert!(!progress.consume(bar, Side::Down));
    assert!(progress.consume(bar, Side::Up));
    assert!(!progress.consume(bar, Side::Up));
    progress.claims.push(Claim {
        after_ms: 120_000,
        at_ms: 180_000,
        side: Side::Up,
    });
    assert!(!progress.consume(bar, Side::Up));
    progress.settle(bar);
    assert_eq!(progress.claims.len(), 1);
    progress.fired(100, Some(0));
    assert!(!progress.due(1_000, Some(0), 0));
    assert!(!progress.due(99, None, 1));
    assert!(!progress.due(109, Some(1), 10));
    assert!(progress.due(110, Some(1), 10));
}

/// Unlike the implementation, observe every trade. Enumerate all short paths
/// around the level including equality. No OHLC claim may overstate either
/// direction, irrespective of order, touches or repeated identical prices.
#[test]
fn no_invented_crossings_for_any_seven_trade_path() {
    for mut code in 0..5usize.pow(7) {
        let prices: [f64; 7] = std::array::from_fn(|_| {
            let value = (code % 5) as f64;
            code /= 5;
            value
        });
        let mut actual = [0, 0];
        for pair in prices.windows(2) {
            actual[0] += usize::from(pair[0] < 2. && pair[1] >= 2.);
            actual[1] += usize::from(pair[0] > 2. && pair[1] <= 2.);
        }
        let bar = range(
            prices[1],
            prices[1..].iter().copied().fold(0., f64::max),
            prices[1..].iter().copied().fold(4., f64::min),
            prices[6],
        );
        for hit in bar.crossings(Some((prices[0], 2.)), 2., 2.) {
            let i = usize::from(hit.side == Side::Down);
            assert!(actual[i] > 0, "{prices:?} {hit:?}");
            actual[i] -= 1;
        }
    }
}
