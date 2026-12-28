use super::*;
use crate::Kline;
use crate::calendar::days_from_civil;
use crate::market::session::{PRE_MARKET_MS, close_ms, is_trading_day, local_instant, open_ms};

const DAY: i64 = 86_400_000;
const STEP: i64 = 900_000;

#[test]
fn twelve_windows_use_real_period_ends_including_an_unfinished_month_and_week() {
    let first = days_from_civil(2007, 1, 1);
    let last = days_from_civil(2026, 3, 18);
    let bars = (first..=last)
        .filter(|&day| is_trading_day(day))
        .map(|day| bar(day * DAY, DAY, (day - first + 100) as f64, 500.0))
        .collect::<Vec<_>>();
    let averages = MovingAverages::from_daily(&bars).unwrap();
    let mut weeks = std::collections::BTreeMap::new();
    let mut months = std::collections::BTreeMap::new();
    for b in &bars {
        let d = b.open_time / DAY;
        let (year, month, _) = crate::calendar::civil_from_days(d);
        weeks.insert((d - last + 2).div_euclid(7), b.close);
        months.insert((year, month), b.close);
    }
    for (i, n) in PERIODS.into_iter().enumerate() {
        let sum = |it: Vec<f64>| it.iter().rev().take(n).sum::<f64>() / n as f64;
        assert_eq!(
            averages.levels[i],
            Some(sum(bars.iter().map(|k| k.close).collect()))
        );
        assert_eq!(
            averages.levels[i + 4],
            Some(sum(weeks.values().copied().collect()))
        );
        assert_eq!(
            averages.levels[i + 8],
            Some(sum(months.values().copied().collect()))
        );
    }
    let mut revised = bars.clone();
    revised.last_mut().unwrap().close += 100.0;
    let marked = averages.marked(last, averages.close + 100.0).unwrap();
    let fresh = MovingAverages::from_daily(&revised).unwrap();
    for i in 0..12 {
        assert!((fresh.levels[i].unwrap() - marked.levels[i].unwrap()).abs() < 1e-9);
    }
    assert_eq!(averages.marked(last + 1, averages.close), None);
}

#[test]
fn distance_ranks_unrounded_magnitudes_and_preserves_signed_values() {
    let mut m = MovingAverages {
        close: 100.0,
        day: 1,
        levels: [None; 12],
    };
    m.levels[1] = Some(90.0);
    m.levels[6] = Some(111.0);
    assert_eq!(m.closest(ALL_MAS, false).unwrap().index, 6);
    assert_eq!(m.closest(ALL_MAS, true).unwrap().index, 1);
    assert_eq!(m.closest(2, false).unwrap().dollars, 10.0);
    assert_eq!(m.distance(6).unwrap().dollars, -11.0);
    assert!(m.distance(6).unwrap().percent < 0.0);
    assert!(m.closest(1, true).is_none());
    m.levels[11] = Some(99.9998);
    assert_eq!(m.closest(ALL_MAS, false).unwrap().index, 11);
    m.levels[3] = Some(100.0);
    assert_eq!(m.closest(ALL_MAS, false).unwrap().percent, 0.0);
}

#[test]
fn short_history_keeps_long_windows_blank_and_trend_is_from_the_same_bars() {
    let data = history();
    let m = Metrics::calculate(&data, 6).unwrap();
    assert!(m.averages.levels[3].is_some());
    assert!(m.averages.levels[5].is_some());
    assert!(m.averages.levels[6..].iter().all(Option::is_none));
    assert_eq!(m.trend.unwrap()[29], m.price);
    let short = &data[..19];
    assert!(Metrics::calculate(short, 1).unwrap().trend.is_none());
    assert_eq!(
        MovingAverages::from_daily(short)
            .unwrap()
            .closest(ALL_MAS, false),
        None
    );
    assert!(MovingAverages::from_daily(&[data[0].clone(), data[0].clone()]).is_none());
}

fn bar(time: i64, width: i64, price: f64, volume: f64) -> Kline {
    Kline {
        open_time: time,
        close_time: time + width - 1,
        open: price,
        close: price,
        high: price * 1.0625,
        low: price,
        volume,
    }
}

fn history() -> Vec<Kline> {
    let first = days_from_civil(2025, 1, 2);
    let last = days_from_civil(2026, 3, 31);
    (first..=last)
        .filter(|&d| is_trading_day(d))
        .map(|day| {
            let price = if day == last { 45.0 } else { 20.0 };
            bar(day * DAY, DAY, price, 1_000_000.0)
        })
        .collect()
}

#[test]
fn technical_filters_compute_only_enabled_values_and_never_fill_missing_periods() {
    let mut data = history();
    for (i, b) in data.iter_mut().enumerate() {
        let v = 30. + (i as f64 / 4.).sin() * 4. + i as f64 * 0.01;
        b.open = v - 0.5;
        b.close = v;
        b.high = v + 1.;
        b.low = v - 1.;
        b.volume = (i + 50) as f64 * 1000.;
    }
    let p = Preset::Liquid;
    let mut f = p.defaults();
    assert!(
        Metrics::for_screen(&data, p, &f)
            .unwrap()
            .additional
            .is_empty()
    );
    for id in Metric::ALL.into_iter().filter(|id| id.extra()) {
        assert!(f.set(p, id, Some(id.suggested(p))));
    }
    let m = Metrics::for_screen(&data, p, &f).unwrap();
    for id in Metric::ALL.into_iter().filter(|id| id.extra()) {
        assert!(
            m.additional.get(&id).is_some_and(|v| v.is_finite()),
            "{id:?}"
        );
    }
    let last = data.last().unwrap();
    let simple = data.iter().rev().take(20).map(|b| b.close).sum::<f64>() / 20.;
    assert!((m.additional[&Metric::Sma] - simple).abs() < 1e-9);
    assert!((m.additional[&Metric::VsSma] - 100. * (last.close - simple) / simple).abs() < 1e-9);
    assert!(
        (m.additional[&Metric::MacdHist] - m.additional[&Metric::Macd]
            + m.additional[&Metric::MacdSignal])
            .abs()
            < 1e-9
    );
    let limited = Metrics::for_screen(&data[..7], p, &f).unwrap();
    assert!(!limited.additional.contains_key(&Metric::Sma));
    assert!(!limited.additional.contains_key(&Metric::Roc));
    assert!(!limited.additional.contains_key(&Metric::Macd));
    for (n, name) in PATTERNS.iter().enumerate() {
        f.set(
            p,
            Metric::Candle,
            Some(Rule {
                period: n as u16,
                ..Metric::Candle.suggested(p)
            }),
        );
        let candle = Metrics::for_screen(&data[0..8], p, &f).unwrap().additional[&Metric::Candle];
        assert!(candle == 1. || candle == 0.);

        // Every illustrated shape must pass the real detector, including
        // preceding trend bars for hammers. One fewer bar is unavailable.
        let samples = candle_example(n).unwrap();
        let mut bars = data[..samples.len()].to_vec();
        for (bar, &[open, high, low, close]) in bars.iter_mut().zip(samples) {
            assert!(low > 0 && low <= open.min(close) && open.max(close) <= high);
            bar.open = f64::from(open);
            bar.high = f64::from(high);
            bar.low = f64::from(low);
            bar.close = f64::from(close);
        }
        assert_eq!(
            technical::value(Metric::Candle, n, &bars, &m),
            Some(1.),
            "{name}"
        );
        assert_eq!(
            technical::value(Metric::Candle, n, &bars[1..], &m),
            None,
            "{name}"
        );
    }
    assert!(candle_example(PATTERNS.len()).is_none());
}

#[test]
fn candle_body_and_cross_direction_use_the_current_and_previous_bar() {
    let mut rows = history();
    let n = rows.len();
    rows[n - 2].open = 20.;
    rows[n - 2].high = 21.;
    rows[n - 2].low = 17.;
    rows[n - 2].close = 18.;
    rows[n - 1].open = 17.;
    rows[n - 1].low = 17.;
    rows[n - 1].high = 23.;
    rows[n - 1].close = 22.;
    let p = Preset::Liquid;
    let mut f = p.defaults();
    f.set(
        p,
        Metric::Candle,
        Some(Rule {
            period: 9,
            ..Metric::Candle.suggested(p)
        }),
    );
    f.set(p, Metric::CrossSma, Some(Metric::CrossSma.suggested(p)));
    let m = Metrics::for_screen(&rows, p, &f).unwrap();
    assert_eq!(m.additional[&Metric::Candle], 1.);
    assert_eq!(m.additional[&Metric::CrossSma], 1.);
    assert_eq!(
        Metrics::for_screen(&rows[..n - 1], p, &f)
            .unwrap()
            .additional[&Metric::CrossSma],
        -1.
    );
}

#[test]
fn weekly_and_monthly_filters_use_calendar_bars_and_keep_adr_daily() {
    let from = days_from_civil(2023, 1, 1);
    let last = days_from_civil(2026, 3, 18);
    let bars: Vec<_> = (from..=last)
        .filter(|&d| is_trading_day(d))
        .map(|day| {
            let price = 100. + (day - from) as f64 * 0.11;
            bar(day * DAY, DAY, price, 500.)
        })
        .collect();
    let p = Preset::Liquid;
    let mut f = p.defaults();
    let adr = Metric::Adr.suggested(p);
    assert!(!f.set(
        p,
        Metric::Adr,
        Some(Rule {
            interval: Interval::Week,
            ..adr
        })
    ));
    let mut rule = Metric::Sma.suggested(p);
    rule.interval = Interval::Week;
    f.set(p, Metric::Sma, Some(rule));
    f.set(
        p,
        Metric::VsSma,
        Some(Rule {
            interval: Interval::Month,
            ..Metric::VsSma.suggested(p)
        }),
    );
    f.set(
        p,
        Metric::Atr,
        Some(Rule {
            interval: Interval::Week,
            ..Metric::Atr.suggested(p)
        }),
    );
    f.set(
        p,
        Metric::Rsi,
        Some(Rule {
            interval: Interval::Month,
            ..Metric::Rsi.suggested(p)
        }),
    );
    f.set(
        p,
        Metric::AverageVolume,
        Some(Rule {
            period: 1,
            interval: Interval::Week,
            ..Metric::AverageVolume.suggested(p)
        }),
    );
    let daily = Metrics::calculate(&bars, 6).unwrap();
    let result = Metrics::for_screen(&bars, p, &f).unwrap();
    assert!((result.additional[&Metric::Sma] - daily.averages.levels[4].unwrap()).abs() < 1e-7);
    let monthly = daily.averages.levels[8].unwrap();
    assert!((result.additional[&Metric::VsSma] - 100. * (daily.price / monthly - 1.)).abs() < 1e-7);
    assert_ne!(
        result.additional[&Metric::Sma],
        daily.averages.levels[0].unwrap()
    );
    assert_eq!(result.adr, daily.adr);
    assert!(result.atr.unwrap() > daily.atr.unwrap());
    assert_eq!(result.rsi, Some(100.));
    assert_eq!(result.average, Some(2500.));
    assert_eq!(
        serde_json::from_str::<Filters>(&serde_json::to_string(&f).unwrap()).unwrap(),
        f
    );
    let old: Rule =
        serde_json::from_str(r#"{"comparison":"AtLeast","value":5,"upper":10,"period":20}"#)
            .unwrap();
    assert_eq!(old.interval, Interval::Day);
}
#[test]
fn editing_the_adr_period_changes_both_the_reported_value_and_membership() {
    let mut bars = history();
    let p = Preset::Liquid;
    let mut f = p.defaults();
    for row in bars.iter_mut().rev().take(5) {
        row.high = row.low * 1.2;
    }
    let rule = Rule {
        value: 15.,
        ..Metric::Adr.suggested(p)
    };
    assert!(f.set(p, Metric::Adr, Some(rule)));
    let slow = Metrics::for_screen(&bars, p, &f).unwrap();
    assert!(!f.matches(p, &slow, Cap::Millions(808.)));
    assert!(f.set(p, Metric::Adr, Some(Rule { period: 5, ..rule })));
    let fast = Metrics::for_screen(&bars, p, &f).unwrap();
    assert!((fast.adr.unwrap() - 20.).abs() < 1e-10);
    assert!(f.matches(p, &fast, Cap::Millions(808.)));
    assert!(!f.set(p, Metric::Adr, Some(Rule { period: 0, ..rule })));
    assert_eq!(f.period(p, Metric::Adr), 5);
    assert!(f.set(p, Metric::Adr, None));
    assert_eq!(f, p.defaults());
}

#[test]
fn missing_data_and_unproven_market_cap_ranges_never_match() {
    let p = Preset::Liquid;
    let mut f = p.defaults();
    let data = Metrics::calculate(&history(), 6).unwrap();
    let mut r = Metric::MarketCap.suggested(p);
    r.comparison = Comparison::Between;
    assert!(f.set(p, Metric::MarketCap, Some(r)));
    assert!(f.matches(p, &data, Cap::Millions(600.)));
    assert!(!f.matches(p, &data, Cap::AtLeast(300.)));
    assert!(!f.matches(p, &data, Cap::Unknown));
    assert!(f.set(p, Metric::PreChange, Some(Metric::PreChange.suggested(p))));
    assert!(!f.matches_extended(p, &Extended::default()));
    assert!(f.matches_extended(
        p,
        &Extended {
            pre_change: Some(3.),
            ..Default::default()
        }
    ));
    assert!(f.set(
        p,
        Metric::MaDistance,
        Some(Rule {
            period: 11,
            ..Metric::MaDistance.suggested(p)
        })
    ));
    assert!(!f.matches_average(p, &data));
}

#[test]
fn kk_periods_require_a_full_calendar_horizon_and_exact_cap_boundary() {
    let rows = history();
    for preset in [Preset::OneMonth, Preset::ThreeMonths, Preset::SixMonths] {
        let data = Metrics::calculate(&rows, preset.months()).unwrap();
        let filters = preset.defaults();
        assert_eq!(data.gain, Some(125.0));
        assert_eq!(data.adr, Some(6.25));
        assert_eq!(data.relative, Some(1.0));
        assert!(filters.matches(preset, &data, Cap::AtLeast(300.0)));
        assert!(!filters.matches(preset, &data, Cap::Millions(299.99)));
        assert!(!filters.matches(preset, &data, Cap::Unknown));
        let short = Metrics::calculate(&rows[rows.len() - 20..], preset.months()).unwrap();
        assert_eq!(short.gain, None);
        assert!(!filters.matches(preset, &short, Cap::AtLeast(300.0)));
    }
}

#[test]
fn month_end_uses_the_last_available_close_on_or_before_the_target() {
    let mut bars = history();
    let prior = days_from_civil(2026, 2, 27);
    let next = days_from_civil(2026, 3, 2);
    for b in &mut bars {
        if b.open_time == prior * DAY {
            *b = bar(b.open_time, DAY, 30.0, 10.0);
        }
        if b.open_time == next * DAY {
            *b = bar(b.open_time, DAY, 60.0, 10.0);
        }
    }
    let m = Metrics::calculate(&bars, 1).unwrap();
    assert_eq!(m.gain, Some(50.0));
    assert!(m.below_high.is_some_and(|d| (29.0..30.0).contains(&d)));
    assert_eq!(Metrics::calculate(&bars, 3).unwrap().gain, Some(125.0));
}

#[test]
fn exact_thresholds_are_not_rounded_into_matches() {
    let mut m = Metrics::calculate(&history(), 6).unwrap();
    let f = Preset::SixMonths.defaults();
    let passes = |m: &Metrics| f.matches(Preset::SixMonths, m, Cap::Millions(300.0));
    m.price = 2.0;
    m.adr = Some(5.0);
    m.below_high = Some(30.0);
    assert!(!passes(&m), "turnover must exceed 2 million");
    m.volume += 1.0;
    assert!(passes(&m));
    m.gain = Some(100.0);
    assert!(!passes(&m));
    m.gain = Some(101.0);
    m.below_high = Some(30.01);
    assert!(!passes(&m));
    m.below_high = Some(29.0);
    m.adr = Some(4.99999);
    assert!(!passes(&m));
}

#[test]
fn technical_screens_use_prior_volume_and_prior_high() {
    let mut rows = history();
    rows.last_mut().unwrap().volume *= 2.5;
    let mut m = Metrics::calculate(&rows, 6).unwrap();
    assert_eq!(m.average, Some(1_000_000.0));
    assert_eq!(m.relative, Some(2.5));
    assert_eq!(m.rsi, Some(100.0));
    let passes = |p: Preset, m: &Metrics| p.defaults().matches(p, m, Cap::AtLeast(300.0));
    for preset in [
        Preset::Gap,
        Preset::Breakout,
        Preset::Volume,
        Preset::Liquid,
    ] {
        assert!(passes(preset, &m), "{preset:?}");
    }
    for preset in [Preset::Tight, Preset::Pullback, Preset::Oversold] {
        assert!(!passes(preset, &m));
    }
    m.range5 = Some(7.0);
    m.rsi = Some(28.0);
    m.ma20 = Some(45.2);
    m.ma20_past = Some(43.5);
    m.ma50 = Some(39.0);
    for preset in [Preset::Tight, Preset::Pullback, Preset::Oversold] {
        assert!(passes(preset, &m));
    }
}

#[test]
fn pre_and_post_market_do_not_enter_relative_volume_at_time() {
    let m = Metrics::calculate(&history(), 6).unwrap();
    let mut bars = Vec::new();
    for d in (m.day - 24..=m.day).filter(|&day| is_trading_day(day)) {
        let start = open_ms(d);
        bars.push(bar(start - STEP, STEP, 22.0, 32.0));
        bars.push(bar(start, STEP, 25.0, if d == m.day { 20.0 } else { 10.0 }));
        bars.push(bar(start + STEP, STEP, 26.0, 2_000.0));
        bars.push(bar(start + STEP * 26, STEP, 26.0, 82.0));
    }
    let at_open = Extended::calculate(&bars, &m, open_ms(m.day) + STEP + 50);
    assert_eq!(at_open.relative_at_time, Some(2.0));
    assert_eq!(at_open.pre_volume, Some(32.0));
    assert_eq!(at_open.pre_change, Some(10.0));
    assert_eq!(at_open.post_volume, None);
    let later = Extended::calculate(&bars, &m, open_ms(m.day) + STEP * 35);
    assert_eq!(later.post_volume, Some(82.0));
}

#[test]
fn unknown_bars_and_bad_lists_are_never_silent_zeroes() {
    assert!(Metrics::calculate(&[], 1).is_none());
    let mut bars = history();
    bars[2].volume = f64::NAN;
    assert!(Metrics::calculate(&bars, 3).is_none());
    let list = parse_list(" nvda, NVDA; Brk.B:750000\nAMD").unwrap();
    assert_eq!(list.len(), 3);
    assert_eq!(list[1].cap, Cap::Millions(750_000.0));
    assert!(parse_list("OMP:NaN").is_err());
    assert!(parse_list("a/b").is_err());
}

#[test]
fn returns_cover_seven_calendar_periods_without_borrowing_an_earlier_issue_price() {
    let last = days_from_civil(2024, 2, 29);
    let dates = [
        days_from_civil(2019, 2, 28),
        days_from_civil(2021, 2, 26),
        days_from_civil(2023, 2, 28),
        days_from_civil(2023, 8, 29),
        days_from_civil(2023, 11, 29),
        days_from_civil(2024, 1, 29),
        days_from_civil(2024, 2, 22),
        last,
    ];
    let rows = dates
        .iter()
        .enumerate()
        .map(|(i, d)| bar(d * DAY, DAY, (10 + i) as f64, 1_000_000.))
        .collect::<Vec<_>>();
    let full = Performance::from_daily(&rows);
    assert_eq!(
        Performance::LABELS,
        ["1W", "1M", "3M", "6M", "1Y", "3Y", "5Y"]
    );
    for i in 0..7 {
        let anchor = (16 - i) as f64;
        assert_eq!(full.value(i, 17.), Some((17. - anchor) * 100. / anchor));
    }
    let mut recent = Performance::from_daily(&rows[3..]);
    assert_eq!(recent.value(4, 17.), None);
    assert_eq!(recent.value(6, 17.), None);
    recent.merge(full);
    assert_eq!(recent, full);
    assert_eq!(full.value(6, 20.), Some(100.));
}
#[test]
fn distinct_periods_survive_edits_deletion_roundtrip_and_missing_values() {
    let p = Preset::Liquid;
    let mut f = p.defaults();
    let id = Metric::Return;
    let base = Rule {
        period: 1,
        interval: Interval::Week,
        value: -100.,
        ..id.suggested(p)
    };
    let month = Rule {
        interval: Interval::Day,
        ..base
    };
    let longer = Rule {
        period: 60,
        ..month
    };
    assert!(f.edit(p, id, None, Some(base)));
    assert!(f.edit(p, id, None, Some(month)));
    assert!(f.edit(p, id, None, Some(longer)));
    assert!(!f.edit(p, id, None, Some(month)));
    assert!(!f.edit(p, id, Some(longer.field(id)), Some(month)));
    let restored: Filters = serde_json::from_str(&serde_json::to_string(&f).unwrap()).unwrap();
    assert_eq!(restored, f);
    let m = Metrics::for_screen(&history(), p, &f).unwrap();
    let cap = Cap::Millions(500.);
    assert!(m.gain.is_some());
    assert!(id.reading(&m, cap, month).is_some());
    assert_eq!(id.reading(&m, cap, longer), None);
    assert!(f.matches_short_history(p, &m, cap));
    assert!(!f.matches_daily(p, &m, cap));
    assert!(f.edit(p, id, Some(base.field(id)), None));
    assert_eq!(f.rule(p, id), Some(month));
    assert!(f.edit(p, id, Some(longer.field(id)), None));
    let reduced = Metrics::for_screen(&history(), p, &f).unwrap();
    assert!(f.matches(p, &reduced, cap));
    assert!(f.edit(p, id, Some(month.field(id)), None));
    assert_eq!(f, p.defaults());
}
#[test]
fn loading_longer_history_keeps_daily_values_and_separates_all_repeated_averages() {
    let p = Preset::Liquid;
    let mut f = p.defaults();
    let first = days_from_civil(2002, 1, 1);
    let rows = (first..first + 8000)
        .filter(|&d| is_trading_day(d))
        .map(|d| bar(d * DAY, DAY, 100. + ((d - first) % 101) as f64, 1_000_000.))
        .collect::<Vec<_>>();
    for id in [
        Metric::Sma,
        Metric::Rsi,
        Metric::Adr,
        Metric::Atr,
        Metric::Ema,
    ] {
        for interval in [Interval::Day, Interval::Week, Interval::Month] {
            for period in [20, 50] {
                let rule = Rule {
                    interval,
                    period,
                    ..id.suggested(p)
                };
                if id == Metric::Adr && interval != Interval::Day {
                    assert!(!f.edit(p, id, None, Some(rule)));
                    continue;
                }
                assert!(f.edit(p, id, None, Some(rule)));
            }
        }
    }
    let mut data = Metrics::for_screen(&rows[rows.len() - 275..], p, &f).unwrap();
    let daily_rsi = data.rsi;
    let daily_ema = data.additional[&Metric::Ema];
    data.extend_history(&rows, p, &f).unwrap();
    assert_eq!(data.rsi, daily_rsi);
    assert_eq!(data.additional[&Metric::Ema], daily_ema);
    for (id, rule) in f.active(p).filter(|(id, _)| *id == Metric::Sma) {
        let i = match rule.interval {
            Interval::Day => 0,
            Interval::Week => 4,
            Interval::Month => 8,
        } + usize::from(rule.period == 50);
        let got = id.reading(&data, Cap::Unknown, rule).unwrap();
        assert!(
            (got - data.averages.levels[i].unwrap()).abs() < 1e-9,
            "{rule:?}"
        );
    }
    assert!(
        data.extend_history(&rows[..rows.len() - 1], p, &f)
            .is_none()
    );
}

fn daily_through(last: i64) -> Vec<Kline> {
    (last - 45..=last)
        .filter(|&d| is_trading_day(d))
        .map(|day| bar(day * DAY, DAY, 20.0, 1_000_000.0))
        .collect()
}

fn trading_days_ending(last: i64, count: usize) -> Vec<i64> {
    let mut days = Vec::with_capacity(count);
    let mut day = last;
    while days.len() < count {
        if is_trading_day(day) {
            days.push(day);
        }
        day -= 1;
    }
    days.reverse();
    days
}

#[test]
fn relative_volume_at_time_requires_complete_equivalent_slots() {
    let day = days_from_civil(2026, 3, 31);
    let m = Metrics::calculate(&daily_through(day), 1).unwrap();
    let days = trading_days_ending(day, 12); // 11 prior sessions + today
    let now = open_ms(day) + STEP * 4 + 60_000; // 10:31 ET -> 4 completed 15m slots

    let build =
        |skip: &dyn Fn(i64, usize) -> bool, vol: &dyn Fn(i64, usize) -> f64| -> Vec<Kline> {
            let mut bars = Vec::new();
            for &d in &days {
                let start = open_ms(d);
                for slot in 0..4 {
                    if !skip(d, slot) {
                        bars.push(bar(start + STEP * slot as i64, STEP, 20.0, vol(d, slot)));
                    }
                }
                // Still-forming 10:30 bar must never enter the 4-slot window.
                bars.push(bar(start + STEP * 4, STEP, 20.0, 50_000.0));
            }
            bars
        };

    // Clean baseline: 1.00x across 4 completed slots.
    let clean = build(&|_, _| false, &|_, _| 100.0);
    assert_eq!(
        Extended::calculate(&clean, &m, now).relative_at_time,
        Some(1.0)
    );

    // Missing latest completed bar today (slot 3) -> None, never 0.75x.
    let missing_today = build(&|d, s| d == day && s == 3, &|_, _| 100.0);
    assert_eq!(
        Extended::calculate(&missing_today, &m, now).relative_at_time,
        None
    );

    // Incomplete prior days (only 09:30 bar of 4 slots) -> None, never 4.00x.
    let sparse_priors = build(&|d, s| d != day && s > 0, &|_, _| 100.0);
    assert_eq!(
        Extended::calculate(&sparse_priors, &m, now).relative_at_time,
        None
    );

    // One incomplete prior day among 11 prior days is skipped; 10 complete priors still yield 1.00x.
    let yesterday = days[10];
    let one_bad_prior = build(&|d, s| d == yesterday && s == 2, &|_, _| 100.0);
    assert_eq!(
        Extended::calculate(&one_bad_prior, &m, now).relative_at_time,
        Some(1.0)
    );

    // Documented zero-volume bar is present and valid (300 / 400 = 0.75x).
    let zero_slot = build(&|_, _| false, &|d, s| {
        if d == day && s == 2 { 0.0 } else { 100.0 }
    });
    assert_eq!(
        Extended::calculate(&zero_slot, &m, now).relative_at_time,
        Some(0.75)
    );

    // Missing/unknown (NaN) volume bar makes today's slot incomplete -> None.
    let nan_slot = build(&|_, _| false, &|d, s| {
        if d == day && s == 2 { f64::NAN } else { 100.0 }
    });
    assert_eq!(
        Extended::calculate(&nan_slot, &m, now).relative_at_time,
        None
    );
}

#[test]
fn relative_volume_at_time_handles_half_days_and_dst_transitions() {
    // 1. Half day as today (2026-12-24 closes at 13:00 ET = 14 completed slots).
    let half_day = days_from_civil(2026, 12, 24);
    let m_half = Metrics::calculate(&daily_through(half_day), 1).unwrap();
    let half_days = trading_days_ending(half_day, 11);
    let mut bars = Vec::new();
    for &d in &half_days {
        let start = open_ms(d);
        for slot in 0..14 {
            let vol = if d == half_day { 150.0 } else { 100.0 };
            bars.push(bar(start + STEP * slot, STEP, 20.0, vol));
        }
        if d == half_day {
            bars.push(bar(close_ms(d), STEP, 20.5, 75.0));
        }
    }
    let after_early_close = Extended::calculate(&bars, &m_half, open_ms(half_day) + STEP * 18);
    assert_eq!(after_early_close.day, Some(half_day));
    assert_eq!(after_early_close.relative_at_time, Some(1.5));
    assert_eq!(after_early_close.post_volume, Some(75.0));

    // 2. Prior half day is skipped when today's window exceeds 3.5h (20 slots > 14 slots).
    let full_day = days_from_civil(2026, 12, 28);
    let m_full = Metrics::calculate(&daily_through(full_day), 1).unwrap();
    let twelve = trading_days_ending(full_day, 12); // includes 2026-12-24 + 10 full priors + today
    let mut full_bars = Vec::new();
    for &d in &twelve {
        let start = open_ms(d);
        let total_slots = (close_ms(d) - start) / STEP;
        for slot in 0..total_slots {
            full_bars.push(bar(start + STEP * slot, STEP, 20.0, 100.0));
        }
    }
    let at_1430 = open_ms(full_day) + STEP * 20;
    assert_eq!(
        Extended::calculate(&full_bars, &m_full, at_1430).relative_at_time,
        Some(1.0)
    );
    // Dropping the oldest full day leaves only 9 full prior days + 1 half day -> None.
    let oldest = twelve[0];
    full_bars.retain(|b| b.open_time >= open_ms(oldest + 1));
    assert_eq!(
        Extended::calculate(&full_bars, &m_full, at_1430).relative_at_time,
        None
    );

    // 3. DST spring-forward boundary (Monday 2026-03-09 EDT vs 10 prior EST sessions).
    let dst_monday = days_from_civil(2026, 3, 9);
    let m_dst = Metrics::calculate(&daily_through(dst_monday), 1).unwrap();
    let dst_days = trading_days_ending(dst_monday, 11);
    let mut dst_bars = Vec::new();
    for &d in &dst_days {
        let start = open_ms(d);
        let vol = if d == dst_monday { 200.0 } else { 100.0 };
        for slot in 0..4 {
            dst_bars.push(bar(start + STEP * slot, STEP, 20.0, vol));
        }
    }
    let dst_ext = Extended::calculate(&dst_bars, &m_dst, open_ms(dst_monday) + STEP * 4 + 1_000);
    assert_eq!(dst_ext.day, Some(dst_monday));
    assert_eq!(dst_ext.relative_at_time, Some(2.0));
}

#[test]
fn yesterday_premarket_never_passes_today_before_first_print() {
    let yesterday = days_from_civil(2026, 3, 30);
    let today = days_from_civil(2026, 3, 31);
    let metrics = Metrics::calculate(&daily_through(yesterday), 1).unwrap();

    let mut bars = vec![
        bar(open_ms(yesterday) - STEP, STEP, 21.0, 36_000.0),
        bar(open_ms(yesterday), STEP, 20.0, 100_000.0),
        bar(close_ms(yesterday), STEP, 20.5, 5_000.0),
    ];

    let preset = Preset::Liquid;
    let mut filters = preset.defaults();
    assert!(filters.set(
        preset,
        Metric::PreChange,
        Some(Metric::PreChange.suggested(preset))
    ));
    assert!(filters.set(
        preset,
        Metric::PreVolume,
        Some(Metric::PreVolume.suggested(preset))
    ));

    // At 09:15 ET on today with only yesterday's bars, today's premarket is missing.
    let at_0915 = open_ms(today) - STEP;
    let empty_today = Extended::calculate(&bars, &metrics, at_0915);
    assert_eq!(empty_today.day, None);
    assert_eq!(empty_today.pre_volume, None);
    assert_eq!(empty_today.pre_change, None);
    assert_eq!(empty_today.post_volume, None);
    assert_eq!(empty_today.relative_at_time, None);
    assert!(!filters.matches_extended(preset, &empty_today));

    // Exact 04:00 ET rollover also starts today's session cleanly.
    let pre_open = local_instant(today, PRE_MARKET_MS);
    assert_eq!(Extended::calculate(&bars, &metrics, pre_open).day, None);

    // Just before 04:00 ET, the most recent trading session is still yesterday.
    let before_pre = Extended::calculate(&bars, &metrics, pre_open - 1);
    assert_eq!(before_pre.day, Some(yesterday));
    assert_eq!(before_pre.pre_volume, Some(36_000.0));
    assert_eq!(before_pre.post_volume, Some(5_000.0));

    // Once today's first premarket bar prints at 09:15 ET, active premarket filters pass.
    bars.push(bar(open_ms(today) - STEP, STEP, 21.0, 15_000.0));
    let printed = Extended::calculate(&bars, &metrics, open_ms(today) - STEP + 60_000);
    assert_eq!(printed.day, Some(today));
    assert_eq!(printed.pre_volume, Some(15_000.0));
    assert_eq!(printed.pre_change, Some(5.0));
    assert_eq!(printed.post_volume, None);
    assert!(filters.matches_extended(preset, &printed));

    // Stale daily metrics (2 trading days old) never fabricate a premarket percentage.
    let stale_metrics =
        Metrics::calculate(&daily_through(days_from_civil(2026, 3, 27)), 1).unwrap();
    let stale_ext = Extended::calculate(&bars, &stale_metrics, open_ms(today) - STEP + 60_000);
    assert_eq!(stale_ext.day, Some(today));
    assert_eq!(stale_ext.pre_volume, Some(15_000.0));
    assert_eq!(stale_ext.pre_change, None);

    // Holidays and weekends keep the most recent completed trading session (2026-12-24),
    // and never fall back to an older day when that session is absent.
    let wed = days_from_civil(2026, 12, 23);
    let thu = days_from_civil(2026, 12, 24);
    let fri_holiday = days_from_civil(2026, 12, 25);
    let sat = days_from_civil(2026, 12, 26);
    let m_thu = Metrics::calculate(&daily_through(thu), 1).unwrap();
    let thu_bars = vec![
        bar(open_ms(thu) - STEP, STEP, 21.0, 12_000.0),
        bar(close_ms(thu), STEP, 21.5, 4_000.0),
    ];
    let on_holiday = Extended::calculate(&thu_bars, &m_thu, open_ms(fri_holiday) + 90 * 60_000);
    assert_eq!(on_holiday.day, Some(thu));
    assert_eq!(on_holiday.pre_volume, Some(12_000.0));
    assert_eq!(on_holiday.post_volume, Some(4_000.0));
    let on_weekend = Extended::calculate(&thu_bars, &m_thu, local_instant(sat, 12 * 3_600_000));
    assert_eq!(on_weekend.day, Some(thu));
    assert_eq!(on_weekend.pre_volume, Some(12_000.0));
    let wed_only = vec![bar(open_ms(wed) - STEP, STEP, 21.0, 12_000.0)];
    assert_eq!(
        Extended::calculate(&wed_only, &m_thu, local_instant(sat, 12 * 3_600_000)).day,
        None
    );
}

#[test]
fn growth_requires_a_statement_period_and_market_cap_floor_accepts_above() {
    let report = Metric::Report(0);
    let growth = Metric::Growth(0);
    assert!(report.valid(Rule {
        period: 0,
        ..report.suggested(Preset::Liquid)
    }));
    assert!(!growth.valid(Rule {
        period: 0,
        ..growth.suggested(Preset::Liquid)
    }));
    for period in 1..=4 {
        assert!(growth.valid(Rule {
            period,
            ..growth.suggested(Preset::Liquid)
        }));
    }
    assert!(!growth.valid(Rule {
        period: 5,
        ..growth.suggested(Preset::Liquid)
    }));

    let preset = Preset::Liquid;
    let mut filters = preset.defaults();
    let data = Metrics::calculate(&history(), 6).unwrap();
    let above_300 = Rule {
        comparison: Comparison::Above,
        value: 300.0,
        ..Metric::MarketCap.suggested(preset)
    };
    assert!(filters.set(preset, Metric::MarketCap, Some(above_300)));
    assert!(filters.matches(preset, &data, Cap::AtLeast(300.0)));
    assert!(!filters.matches(preset, &data, Cap::AtLeast(299.0)));
    let above_500 = Rule {
        value: 500.0,
        ..above_300
    };
    assert!(filters.set(preset, Metric::MarketCap, Some(above_500)));
    assert!(!filters.matches(preset, &data, Cap::AtLeast(300.0)));
}

#[test]
fn flat_bars_still_match_inside_bar_gap_up_and_gap_down() {
    assert_eq!(PATTERNS[13], "Inside bar");
    assert_eq!(PATTERNS[25], "Gap up");
    assert_eq!(PATTERNS[26], "Gap down");
    let m = Metrics::calculate(&history(), 1).unwrap();
    let prev = Kline {
        open_time: 0,
        close_time: DAY - 1,
        open: 12.0,
        high: 20.0,
        low: 10.0,
        close: 18.0,
        volume: 100.0,
    };
    let flat = |p: f64| {
        vec![
            prev.clone(),
            Kline {
                open_time: DAY,
                close_time: 2 * DAY - 1,
                open: p,
                high: p,
                low: p,
                close: p,
                volume: 100.0,
            },
        ]
    };
    assert_eq!(
        technical::value(Metric::Candle, 13, &flat(15.0), &m),
        Some(1.0)
    );
    assert_eq!(
        technical::value(Metric::Candle, 25, &flat(21.0), &m),
        Some(1.0)
    );
    assert_eq!(
        technical::value(Metric::Candle, 26, &flat(9.0), &m),
        Some(1.0)
    );
    assert_eq!(technical::value(Metric::Candle, 0, &flat(15.0), &m), None);
}

#[test]
fn short_history_skips_long_period_daily_studies_until_phase_two() {
    let preset = Preset::Liquid;
    let mut filters = preset.defaults();
    let cap = Cap::AtLeast(1_000.0);
    for period in [100, 120] {
        let rule = Rule {
            period,
            comparison: Comparison::AtLeast,
            value: 90.0,
            ..Metric::Tema.suggested(preset)
        };
        assert!(Metric::Tema.required_bars(period) > Metrics::SHORT_DAILY_BARS);
        assert!(filters.edit(preset, Metric::Tema, None, Some(rule)));
    }
    let rows = trading_days_ending(days_from_civil(2026, 6, 17), 800)
        .into_iter()
        .map(|day| bar(day * DAY, DAY, 100.0, 1_000_000.0))
        .collect::<Vec<_>>();
    let recent = &rows[rows.len() - Metrics::SHORT_DAILY_BARS..];
    let mut short = Metrics::for_screen(recent, preset, &filters).unwrap();
    assert!(filters.matches_short_history(preset, &short, cap));
    assert!(!filters.matches_daily(preset, &short, cap));
    short.extend_history(&rows, preset, &filters).unwrap();
    let full = Metrics::for_screen(&rows, preset, &filters).unwrap();
    assert!(filters.matches_daily(preset, &short, cap));
    for (id, rule) in filters.active(preset).filter(|(id, _)| *id == Metric::Tema) {
        assert_eq!(id.reading(&short, cap, rule), id.reading(&full, cap, rule));
    }
}

#[test]
fn ma_proximity_filters_unit_side_and_serde_roundtrip() {
    let preset = Preset::Liquid;
    let mut m = Metrics::calculate(&history(), 6).unwrap();
    m.averages = MovingAverages {
        day: m.day,
        close: 101.5,
        levels: [None; 12],
    };
    m.averages.levels[3] = Some(100.0);
    assert!(m.averages.within(
        3,
        2.0,
        MaProximity {
            unit: ProximityUnit::Dollars,
            side: ProximitySide::Above,
        }
    ));
    assert!(!m.averages.within(
        3,
        2.0,
        MaProximity {
            unit: ProximityUnit::Dollars,
            side: ProximitySide::Below,
        }
    ));

    let mut filters = preset.defaults();
    let rule = Rule {
        comparison: Comparison::AtMost,
        value: 2.0,
        period: 3,
        ..Metric::MaDistance.suggested(preset)
    };
    assert!(filters.set(preset, Metric::MaDistance, Some(rule)));
    let raw_default = serde_json::to_string(&filters).unwrap();
    assert!(!raw_default.contains("ma_proximity"));
    let legacy: Filters = serde_json::from_str(&raw_default).unwrap();
    assert_eq!(legacy.ma_proximity(3), MaProximity::default());
    assert!(legacy.matches_average(preset, &m));

    assert!(!filters.set_ma_proximity(12, MaProximity::default()));
    let mode = MaProximity {
        unit: ProximityUnit::Dollars,
        side: ProximitySide::Below,
    };
    assert!(filters.set_ma_proximity(3, mode));
    assert!(!filters.matches_average(preset, &m));
    let roundtrip: Filters =
        serde_json::from_str(&serde_json::to_string(&filters).unwrap()).unwrap();
    assert_eq!(roundtrip.ma_proximity(3), mode);
    assert!(filters.set(preset, Metric::MaDistance, None));
    assert_eq!(filters.ma_proximity(3), MaProximity::default());
}

#[test]
fn selected_mas_any_all_and_minimum_distinguish_missing_history_from_misses() {
    let p = Preset::Liquid;
    let mut f = p.defaults();
    let mut m = Metrics::calculate(&history(), 6).unwrap();
    let cap = Cap::Millions(800.);
    let mut levels = [None; 12];
    levels[3] = Some(112.10);
    levels[4] = Some(108.);
    levels[0] = Some(112.); // Exact but unchecked.
    m.averages = MovingAverages {
        day: m.day,
        close: 112.,
        levels,
    };
    assert!(!f.has_average_filter(p));
    let id = Metric::MaSelected;
    let mut group = MaSelection {
        mask: (1 << 3) | (1 << 4) | (1 << 11),
        ..Default::default()
    };
    assert!(f.set(p, id, Some(id.suggested(p))));
    assert!(f.set_ma_selection(group));
    assert!(f.has_average_filter(p) && f.needs_long_averages(p));
    assert!(f.matches_short_history(p, &m, cap) && f.matches_daily(p, &m, cap));
    assert_eq!(group.hits(&m.averages, 0.25), 1 << 3);
    assert!(f.matches(p, &m, cap));
    assert_eq!(f.average_verdict(p, &m), Some(true));
    group.requirement = MaRequirement::All;
    assert!(f.set_ma_selection(group));
    assert!(!f.matches_average(p, &m));
    assert_eq!(f.average_verdict(p, &m), Some(false)); // The weekly miss is decisive.
    group.requirement = MaRequirement::AtLeast(2);
    assert!(f.set_ma_selection(group));
    assert!(!f.matches_average(p, &m));
    assert_eq!(f.average_verdict(p, &m), None);
    m.averages.levels[11] = Some(111.75);
    assert!(f.matches_average(p, &m));
    group.proximity.unit = ProximityUnit::Dollars;
    group.proximity.side = ProximitySide::Above;
    assert!(f.set_ma_selection(group));
    assert_eq!(group.hits(&m.averages, 0.25), 1 << 11);
    assert!(!f.matches_average(p, &m));
    assert_eq!(f.average_verdict(p, &m), Some(false));
    group.proximity.side = ProximitySide::Below;
    assert_eq!(group.hits(&m.averages, 0.25), 1 << 3);
    group.mask = 1 << 3;
    group.requirement = MaRequirement::All;
    assert!(f.set_ma_selection(group));
    assert!(f.matches_average(p, &m) && !f.needs_long_averages(p));

    // Independent rules still combine with AND even if the group matches.
    let single = Metric::MaDistance;
    let r = single.suggested(p);
    assert!(f.edit(p, single, None, Some(r)));
    assert!(f.edit(p, single, None, Some(Rule { period: 4, ..r })));
    assert!(!f.matches_average(p, &m) && f.needs_long_averages(p));
    assert!(f.set_ma_proximity(4, group.proximity));
    assert!(f.edit(
        p,
        single,
        Some(Rule { period: 4, ..r }.field(single)),
        Some(Rule { period: 0, ..r })
    ));
    assert_eq!(f.ma_proximity(4), MaProximity::default());
    assert!(f.matches_average(p, &m) && !f.needs_long_averages(p));
}

#[test]
fn selected_mas_roundtrip_does_not_change_legacy_filters_and_invalid_groups_are_rejected() {
    let p = Preset::Liquid;
    let id = Metric::MaSelected;
    let mut f = p.defaults();
    let before = serde_json::to_string(&f).unwrap();
    assert!(!before.contains("ma_selection"));
    let rule = id.suggested(p);
    assert!(!f.set(
        p,
        id,
        Some(Rule {
            comparison: Comparison::Above,
            ..rule
        })
    ));
    assert!(f.edit(p, id, None, Some(rule)));
    let group = MaSelection {
        mask: (1 << 2) | (1 << 9),
        requirement: MaRequirement::AtLeast(2),
        proximity: MaProximity {
            unit: ProximityUnit::Dollars,
            side: ProximitySide::Below,
        },
    };
    assert!(f.set_ma_selection(group));
    assert!(f.valid(p));
    assert!(!f.edit(p, id, None, Some(rule)));
    for invalid in [
        MaSelection { mask: 0, ..group },
        MaSelection {
            mask: 0xffff,
            ..group
        },
        MaSelection {
            requirement: MaRequirement::AtLeast(0),
            ..group
        },
        MaSelection {
            requirement: MaRequirement::AtLeast(3),
            ..group
        },
    ] {
        assert!(!f.set_ma_selection(invalid));
        let mut imported = f.clone();
        imported.ma_selection = Some(invalid);
        assert!(!imported.valid(p));
    }
    let raw = serde_json::to_string(&f).unwrap();
    let mut restored: Filters = serde_json::from_str(&raw).unwrap();
    assert_eq!(restored, f);
    assert_eq!(restored.ma_selection(), Some(group));
    let key = rule.field(id);
    assert!(restored.edit(p, id, Some(key), Some(Rule { value: 1., ..rule })));
    assert_eq!(restored.ma_selection(), Some(group));
    assert!(restored.edit(p, id, Some(key), None));
    assert_eq!(serde_json::to_string(&restored).unwrap(), before);
}

#[test]
fn scan_verdict_separates_missing_data_from_failed_conditions_in_any_order() {
    let p = Preset::Liquid;
    let mut f = p.defaults();
    let mut m = Metrics::calculate(&history(), 6).unwrap();
    assert_eq!(f.price_verdict(p, &m, Cap::Unknown, true), None);
    m.price = 0.1;
    assert_eq!(f.price_verdict(p, &m, Cap::Unknown, true), Some(false));
    let pullback = Preset::Pullback;
    m.price = 100.;
    m.ma20 = Some(90.);
    m.ma20_past = Some(95.);
    m.ma50 = Some(91.);
    assert_eq!(
        pullback
            .defaults()
            .price_verdict(pullback, &m, Cap::Millions(800.), false),
        Some(false)
    );
    m.ma50 = None;
    assert_eq!(
        pullback
            .defaults()
            .price_verdict(pullback, &m, Cap::Millions(800.), false),
        None
    );
    for id in [Metric::PreVolume, Metric::PostVolume] {
        assert!(f.set(p, id, Some(id.suggested(p))));
    }
    let mut e = Extended::default();
    assert_eq!(f.extended_verdict(p, &e), None);
    e.pre_volume = Some(0.);
    assert_eq!(f.extended_verdict(p, &e), Some(false));
    e.pre_volume = Some(10_000_000.);
    assert_eq!(f.extended_verdict(p, &e), None);
    e.post_volume = Some(10_000_000.);
    assert_eq!(f.extended_verdict(p, &e), Some(true));

    let report = Metric::Report(0);
    let first = Rule {
        value: 1_000.,
        period: 1,
        ..report.suggested(p)
    };
    let second = Rule { period: 2, ..first };
    assert!(f.set(p, report, Some(first)));
    assert!(f.edit(p, report, None, Some(second)));
    m.instances.insert(second.field(report), None);
    m.additional.insert(report, 950.);
    assert_eq!(f.financial_verdict(p, &m), Some(false));
    m.additional.insert(report, 1_500.);
    assert_eq!(f.financial_verdict(p, &m), None);
    assert!(!f.matches_financials(p, &m));
    m.instances.insert(second.field(report), Some(1_250.));
    assert_eq!(f.financial_verdict(p, &m), Some(true));
    assert!(f.matches_financials(p, &m));
}

#[test]
fn selected_mas_exact_cent_limits_match_without_rounding_nearby_prices() {
    let p = Preset::Liquid;
    let mut m = Metrics::calculate(&history(), 6).unwrap();
    m.averages.levels[3] = Some(100.);
    let mut f = p.defaults();
    let id = Metric::MaDistance;
    let mut rule = Rule {
        value: 0.01,
        ..id.suggested(p)
    };
    for unit in [ProximityUnit::Dollars, ProximityUnit::Percent] {
        let mode = MaProximity {
            unit,
            side: ProximitySide::Any,
        };
        let group = MaSelection {
            mask: 1 << 3,
            proximity: mode,
            ..Default::default()
        };
        assert!(f.set_ma_proximity(3, mode));
        for close in [100.01, 99.99] {
            m.averages.close = close;
            assert_eq!(group.hits(&m.averages, 0.01), 1 << 3);
            for (comparison, expected) in [
                (Comparison::AtMost, true),
                (Comparison::AtLeast, true),
                (Comparison::Below, false),
                (Comparison::Above, false),
                (Comparison::Between, true),
            ] {
                rule.comparison = comparison;
                rule.upper = 0.01;
                assert!(f.set(p, id, Some(rule)));
                assert_eq!(f.matches_average(p, &m), expected);
            }
        }
        m.averages.close = 100.0100001;
        assert_eq!(group.hits(&m.averages, 0.01), 0);
        assert!(!f.matches_average(p, &m));
        m.averages.close = 100.0_f64.next_up();
        assert_eq!(group.hits(&m.averages, 0.), 0);
    }

    // A whole price series can also accumulate rounding errors before filtering.
    let mut bars = history();
    for (i, b) in bars.iter_mut().rev().enumerate() {
        let price = match i {
            0 => 100.02,
            1 => 100.00,
            _ => 100.01,
        };
        *b = bar(b.open_time, DAY, price, b.volume);
    }
    let averages = MovingAverages::from_daily(&bars).unwrap();
    let group = MaSelection {
        mask: 0b1111,
        requirement: MaRequirement::All,
        proximity: MaProximity {
            side: ProximitySide::Above,
            unit: ProximityUnit::Dollars,
        },
    };
    assert_eq!(group.hits(&averages, 0.01), group.mask);
    assert_eq!(group.hits(&averages, 0.009999), 0);
}
