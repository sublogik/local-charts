use super::*;
use crate::market::bucket::Grid;

fn tf(text: &str) -> Timeframe {
    Timeframe::parse(text).unwrap()
}

/// Lengths a user may pick, short to long, odd ones among them.
const TABLE: [&str; 24] = [
    "1m", "2m", "3m", "5m", "7m", "13m", "22m", "30m", "45m", "1h", "3h", "10h", "24h", "1D", "2D",
    "3D", "5D", "1W", "2W", "1M", "2M", "3M", "6M", "1Y",
];

const CANDLE_SOURCES: [DataSource; 12] = [
    DataSource::Binance,
    DataSource::Coinbase,
    DataSource::Okx,
    DataSource::Kraken,
    DataSource::Bybit,
    DataSource::Gate,
    DataSource::Mexc,
    DataSource::Alpaca,
    DataSource::DexScreener,
    DataSource::Oanda,
    DataSource::Tiingo,
    DataSource::Deriv,
];

#[test]
fn every_native_is_its_own_base_and_lists_are_shortest_first() {
    for source in CANDLE_SOURCES {
        let natives = source.natives();
        assert!(
            natives.windows(2).all(|pair| pair[0] < pair[1]),
            "{source:?}"
        );
        for native in natives {
            assert_eq!(
                Grid::Utc.fold_base(*native, natives),
                Some(*native),
                "{source:?} {native}"
            );
        }
    }
}

#[test]
fn okx_folds_what_it_cuts_off_the_utc_grid_and_the_year() {
    let base = |text: &str| {
        DataSource::Okx
            .plan(tf(text))
            .map(|plan| plan.base().label())
    };
    // Its own 2D and 3D are counted from days that are not ours, so days are folded.
    assert_eq!(base("2D").as_deref(), Some("1D"));
    assert_eq!(base("3D").as_deref(), Some("1D"));
    // It has no 8-hour bar, and no year.
    assert_eq!(base("8h").as_deref(), Some("4h"));
    assert_eq!(base("1Y").as_deref(), Some("3M"));
    assert_eq!(base("22m").as_deref(), Some("1m"));
    for text in TABLE {
        assert!(DataSource::Okx.serves(tf(text)), "{text}");
    }
}

#[test]
fn bybit_has_every_bar_on_our_grid_and_folds_quarters_and_years_from_months() {
    let base = |text: &str| {
        DataSource::Bybit
            .plan(tf(text))
            .map(|plan| plan.base().label())
    };
    for text in ["3M", "1Y", "2M", "6M"] {
        assert_eq!(base(text).as_deref(), Some("1M"), "{text}");
    }
    assert_eq!(base("12h").as_deref(), Some("12h"));
    assert_eq!(base("8h").as_deref(), Some("4h"));
    assert_eq!(base("3D").as_deref(), Some("1D"));
    assert_eq!(base("2W").as_deref(), Some("1W"));
    for text in TABLE {
        assert!(DataSource::Bybit.serves(tf(text)), "{text}");
    }
}

#[test]
fn kraken_folds_its_thursday_weeks_and_everything_above_a_day_from_days() {
    let base = |text: &str| {
        DataSource::Kraken
            .plan(tf(text))
            .map(|plan| plan.base().label())
    };
    for text in ["1W", "2W", "1M", "3M", "1Y", "3D"] {
        assert_eq!(base(text).as_deref(), Some("1D"), "{text}");
    }
    assert_eq!(base("3m").as_deref(), Some("1m"));
    assert_eq!(base("2h").as_deref(), Some("1h"));
    assert_eq!(base("6h").as_deref(), Some("1h"));
    assert_eq!(base("8h").as_deref(), Some("4h"));
    assert_eq!(base("12h").as_deref(), Some("4h"));
    for text in TABLE {
        assert!(DataSource::Kraken.serves(tf(text)), "{text}");
    }
}

#[test]
fn mexc_has_its_ten_bars_and_folds_the_rest() {
    let base = |text: &str| {
        DataSource::Mexc
            .plan(tf(text))
            .map(|plan| plan.base().label())
    };
    // It has no 3-minute, 2-hour, 6-hour or 12-hour bar.
    assert_eq!(base("3m").as_deref(), Some("1m"));
    assert_eq!(base("2h").as_deref(), Some("1h"));
    assert_eq!(base("6h").as_deref(), Some("1h"));
    assert_eq!(base("12h").as_deref(), Some("4h"));
    assert_eq!(base("8h").as_deref(), Some("8h"));
    for text in ["3M", "1Y", "6M"] {
        assert_eq!(base(text).as_deref(), Some("1M"), "{text}");
    }
    for text in TABLE {
        assert!(DataSource::Mexc.serves(tf(text)), "{text}");
    }
}

#[test]
fn gate_has_every_documented_bar_on_our_grid_and_folds_the_rest() {
    let base = |text: &str| {
        DataSource::Gate
            .plan(tf(text))
            .map(|plan| plan.base().label())
    };
    // It answers 3m, 2h, 6h and 12h as well, but does not document them.
    assert_eq!(base("3m").as_deref(), Some("1m"));
    assert_eq!(base("2h").as_deref(), Some("1h"));
    assert_eq!(base("6h").as_deref(), Some("1h"));
    assert_eq!(base("12h").as_deref(), Some("4h"));
    for text in ["3M", "1Y", "6M"] {
        assert_eq!(base(text).as_deref(), Some("1M"), "{text}");
    }
    assert_eq!(base("8h").as_deref(), Some("8h"));
    for text in TABLE {
        assert!(DataSource::Gate.serves(tf(text)), "{text}");
    }
}

#[test]
fn a_source_without_candles_has_no_natives() {
    for source in [
        DataSource::CoinGecko,
        DataSource::Polymarket,
        DataSource::Kalshi,
        DataSource::CoinMarketCap,
    ] {
        assert!(source.natives().is_empty(), "{source:?}");
        assert_eq!(source.plan(Timeframe::HOUR_1), None, "{source:?}");
    }
}

#[test]
fn binance_has_the_documented_intervals_without_its_own_three_days() {
    let labels: Vec<String> = DataSource::Binance
        .natives()
        .iter()
        .map(|t| t.label())
        .collect();
    assert_eq!(
        labels,
        [
            "1s", "1m", "3m", "5m", "15m", "30m", "1h", "2h", "4h", "6h", "8h", "12h", "1D", "1W",
            "1M"
        ]
    );
    // Its 3d bars start on a day that is not a multiple of three since 1970, so 3D is a fold of 1D.
    assert_eq!(
        DataSource::Binance.plan(tf("3D")).unwrap().base(),
        Timeframe::DAY_1
    );
}

#[test]
fn coinbase_has_its_six_granularities() {
    let seconds: Vec<i64> = DataSource::Coinbase
        .natives()
        .iter()
        .map(|t| t.nominal_ms() / 1_000)
        .collect();
    assert_eq!(seconds, [60, 300, 900, 3_600, 21_600, 86_400]);
}

#[test]
fn alpaca_serves_only_what_divides_the_hour_and_the_day_week_and_month() {
    let labels: Vec<String> = DataSource::Alpaca
        .natives()
        .iter()
        .map(|t| t.label())
        .collect();
    assert_eq!(labels, ["1m", "5m", "15m", "30m", "1h", "1D", "1W", "1M"]);
    // Alpaca has 3Hour and 4Min bars; those are not on our grid, so they are folded. A stock's
    // hours are cut from the 09:30 open, which its clock-hour bars are not: they fold from the
    // half hours.
    assert_eq!(
        DataSource::Alpaca.plan(tf("3h")).unwrap().base(),
        Timeframe::new(30, TimeUnit::Minute).unwrap()
    );
    assert_eq!(
        DataSource::Alpaca.plan(tf("4m")).unwrap().base(),
        Timeframe::MINUTE_1
    );
}

#[test]
fn geckoterminal_has_its_seven_aggregates() {
    let labels: Vec<String> = DataSource::DexScreener
        .natives()
        .iter()
        .map(|t| t.label())
        .collect();
    assert_eq!(labels, ["1m", "5m", "15m", "1h", "4h", "12h", "1D"]);
}

#[test]
fn a_candle_source_serves_every_length_it_can_fold_from_its_candles() {
    for source in CANDLE_SOURCES {
        for text in TABLE {
            let timeframe = tf(text);
            assert_eq!(
                source.serves(timeframe),
                source.plan(timeframe).is_some(),
                "{source:?} {text}"
            );
            // A source with minute candles folds every one of these from them.
            if source.natives().contains(&Timeframe::MINUTE_1) {
                assert!(source.serves(timeframe), "{source:?} {text}");
            }
        }
    }
}

#[test]
fn utc_forex_bars_keep_their_clock_but_trading_stops_at_the_new_york_close() {
    let at = |text| crate::calendar::parse_iso8601(text).unwrap();
    let session = SessionMode::Regular;
    let friday = at("2026-12-04T22:00:00Z");
    let sunday = at("2026-12-06T22:00:00Z");
    for (source, pair, metal) in [
        (DataSource::Oanda, "EUR_USD", "XAU_USD"),
        (DataSource::TwelveData, "EUR/USD", "XAU/USD"),
    ] {
        for name in [pair, metal] {
            assert_eq!(source.market_grid(name), Grid::Utc);
            assert!(source.trades_at(name, session, friday - 1));
            assert!(!source.trades_at(name, session, friday));
            assert!(!source.trades_at(name, session, sunday - 1));
            assert!(source.trades_at(name, session, sunday + 3_600_000));
            assert!(!source.trades_at(name, session, at("2026-07-10T21:00:00Z")));
            assert_eq!(
                source.bar_end_ms(
                    name,
                    tf("4h"),
                    session,
                    at("2026-12-04T20:00:00Z"),
                    at("2026-12-05T00:00:00Z")
                ),
                friday
            );
        }
        assert!(source.trades_at(pair, session, sunday));
        assert!(!source.trades_at(metal, session, sunday));
        let pause = at("2026-12-02T22:30:00Z");
        assert!(source.trades_at(pair, session, pause));
        assert!(!source.trades_at(metal, session, pause));
    }
    assert!(DataSource::TwelveData.trades_at("BTC/USD", session, friday));
    assert!(!DataSource::Formula.trades_at("OANDA:EUR_USD*2", session, friday));
}

#[test]
fn tiingo_charts_half_hours_and_everything_they_fold_into_on_the_forex_day() {
    let tiingo = DataSource::Tiingo;
    assert_eq!(tiingo.grid(), Grid::Forex);
    for text in ["30m", "1h", "4h", "1D", "1W", "1M"] {
        let plan = tiingo.plan(tf(text)).expect(text);
        assert_eq!(plan.base(), Timeframe::MINUTE_30, "{text}");
        assert_eq!(plan.grid(), Grid::Forex, "{text}");
    }
    for text in ["1m", "5m", "15m", "45m"] {
        assert!(!tiingo.serves(tf(text)), "{text}");
    }
}

#[test]
fn coingecko_serves_what_its_samples_can_build() {
    for (text, served) in [
        ("1m", false),
        ("2m", false),
        ("7m", false),
        ("22m", false),
        ("5m", true),
        ("10m", true),
        ("30m", true),
        ("1h", true),
        ("3h", true),
        ("1D", true),
        ("1W", true),
        ("1M", true),
        ("1Y", true),
    ] {
        assert_eq!(DataSource::CoinGecko.serves(tf(text)), served, "{text}");
    }
}

#[test]
fn lines_follow_any_timeframe() {
    for source in [
        DataSource::Polymarket,
        DataSource::Kalshi,
        DataSource::CoinMarketCap,
    ] {
        for text in TABLE {
            assert!(source.serves(tf(text)), "{source:?} {text}");
        }
    }
}

#[test]
fn only_geckoterminals_and_biquotes_history_can_end_within_a_page() {
    for source in DataSource::ALL {
        if matches!(source, DataSource::DexScreener | DataSource::Biquote) {
            continue;
        }
        for text in TABLE {
            assert!(
                source.history_outlasts_a_page(tf(text)),
                "{source:?} {text}"
            );
        }
    }
}

#[test]
fn geckoterminal_pages_back_while_a_page_of_its_base_candles_is_short_of_180_days() {
    // A page is a thousand base candles: 41 days of hours, 166 of four hours, 500 of twelve.
    for (text, pages) in [
        ("1m", true),
        ("5m", true),
        ("15m", true),
        ("22m", true),
        ("1h", true),
        ("3h", true),
        ("4h", true),
        ("8h", true),
        ("12h", false),
        ("24h", false),
        ("1D", false),
        ("1W", false),
        ("1M", false),
    ] {
        assert_eq!(
            DataSource::DexScreener.history_outlasts_a_page(tf(text)),
            pages,
            "{text}"
        );
    }
}

#[test]
fn only_binance_okx_gate_and_oanda_serve_seconds_and_gate_only_those_of_ten() {
    let serving = |text: &str| -> Vec<DataSource> {
        CANDLE_SOURCES
            .into_iter()
            .filter(|source| source.serves(tf(text)))
            .collect()
    };
    // No one has a one-second bar.
    assert_eq!(serving("1s"), [DataSource::Binance, DataSource::Okx]);
    // Oanda cuts five-second bars, so it also folds the 45s from them.
    for text in ["5s", "15s", "45s"] {
        assert_eq!(
            serving(text),
            [DataSource::Binance, DataSource::Okx, DataSource::Oanda],
            "{text}"
        );
    }
    for text in ["10s", "30s"] {
        assert_eq!(
            serving(text),
            [
                DataSource::Binance,
                DataSource::Okx,
                DataSource::Gate,
                DataSource::Oanda
            ],
            "{text}"
        );
    }
    // Gate's candle is ten seconds: nothing shorter, nothing that is not a multiple of it.
    assert_eq!(DataSource::Gate.plan(tf("30s")).unwrap().base(), tf("10s"));
    assert_eq!(
        DataSource::Binance.plan(tf("45s")).unwrap().base(),
        tf("1s")
    );
    for source in [
        DataSource::CoinGecko,
        DataSource::Polymarket,
        DataSource::Kalshi,
    ] {
        assert!(!source.serves(tf("30s")), "{source:?}");
    }
    assert!(DataSource::Polymarket.serves(tf("1m")));
}

#[test]
fn a_session_a_stocks_provider_lacks_is_alpacas() {
    use crate::market::session::SessionMode;
    let own = DataSource::Yahoo.session_market("AAPL", SessionMode::Extended);
    assert_eq!(own, Some((DataSource::Yahoo, "AAPL".to_owned())));
    let night = DataSource::Yahoo.session_market("BRK-B", SessionMode::Hours24);
    assert_eq!(night, Some((DataSource::Alpaca, "BRK.B".to_owned())));
    assert_eq!(DataSource::Yahoo.session_choices("AAPL").len(), 4);
    assert!(DataSource::Binance.session_choices("BTCUSDT").is_empty());
    // A preferred share has no known name at Alpaca, so no night.
    assert_eq!(DataSource::Yahoo.session_choices("BAC-PL").len(), 2);
}

#[test]
fn only_a_us_share_of_interactive_brokers_has_days_of_extended_hours() {
    use crate::VenueSymbol;
    use crate::market::bucket::Grid;
    use crate::market::session::SessionMode::{Extended, ExtendedDays, Hours23, Hours24, Regular};
    let ibkr = DataSource::Ibkr;
    assert_eq!(ibkr.day_sessions("AAPL"), [Regular, ExtendedDays]);
    for (source, symbol) in [
        (ibkr, "AAPL261218C00200000"),
        (ibkr, "000660@KSE.KRW.12345"),
        (ibkr, "ES@CME.USD.CONTFUT.1"),
        (DataSource::Yahoo, "AAPL"),
        (DataSource::Alpaca, "AAPL"),
        (DataSource::Binance, "BTCUSDT"),
    ] {
        assert!(
            source.day_sessions(symbol).is_empty(),
            "{source:?} {symbol}"
        );
        let market = VenueSymbol::new(source, symbol).in_session(ExtendedDays);
        assert_eq!(market, VenueSymbol::new(source, symbol));
    }
    // Asked for by name, for days and longer. No other choice of hours reaches them.
    let share = VenueSymbol::new(ibkr, "AAPL");
    let whole = share.clone().in_session(ExtendedDays);
    for length in ["1d", "1w", "1M"].map(tf) {
        assert_eq!(whole.clone().for_timeframe(length), whole);
        assert_eq!(whole.grid(), Grid::UsExtendedDays);
        assert_eq!(whole.plan(length).unwrap().base(), Timeframe::DAY_1);
        for hours in [Regular, Extended, Hours23, Hours24] {
            let named = share.clone().in_session(hours).for_timeframe(length);
            assert_eq!(named, share);
        }
    }
    assert_eq!(whole.for_timeframe(tf("1h")).session(), Hours23);
    // They end with the post market, at 17:00 on a half day (Christmas Eve 2026).
    let day_end = |date| ibkr.bar_end_ms("AAPL", tf("1d"), ExtendedDays, date, date + 86_400_000);
    assert_eq!(day_end(20_810 * 86_400_000), 1_798_074_000_000);
    assert_eq!(day_end(20_811 * 86_400_000), 1_798_149_600_000);
}

#[test]
fn a_saved_24h_preference_keeps_massive_exchange_hours_without_switching_feeds() {
    use crate::VenueSymbol;
    use crate::market::session::SessionMode::{Hours23, Hours24, Regular};
    let massive = DataSource::Massive;
    let symbol = VenueSymbol::new(massive, "AAPL").in_session(Hours24);
    assert_eq!(symbol.source(), massive);
    assert_eq!(symbol.session(), Hours23);
    assert!(!massive.sessions("AAPL").contains(&Hours24));
    assert_eq!(massive.session_shown("AAPL", tf("1h"), Hours24), Hours23);
    assert_eq!(massive.session_shown("AAPL", tf("1d"), Hours24), Regular);
    assert_eq!(
        massive.session_market("AAPL", Hours23),
        Some((massive, "AAPL".to_owned()))
    );
    // Only an explicit menu choice labelled Alpaca may change the provider.
    assert_eq!(
        massive.session_market("AAPL", Hours24),
        Some((DataSource::Alpaca, "AAPL".to_owned()))
    );
}

#[test]
fn a_night_a_stocks_provider_lacks_still_shows_its_extended_hours() {
    use crate::market::session::SessionMode;
    let yahoo = DataSource::Yahoo;
    for night in [SessionMode::Hours24, SessionMode::Hours23] {
        let shown = yahoo.session_shown("AAPL", tf("1h"), night);
        assert_eq!(shown, SessionMode::Extended, "{night:?}");
        assert_eq!(
            yahoo.session_shown("AAPL", tf("1d"), night),
            SessionMode::Regular
        );
        // A market with no hours to choose between keeps the ones it has.
        assert_eq!(
            DataSource::Binance.session_held("BTCUSDT", night),
            SessionMode::Regular
        );
    }
    assert_eq!(
        yahoo.session_held("AAPL", SessionMode::Regular),
        SessionMode::Regular
    );
}

#[test]
fn a_future_or_pair_on_an_all_day_grid_folds_its_hours_from_yahoos_hour() {
    use crate::VenueSymbol;
    for text in [
        "NQ=F", "ES=F", "GC=F", "CL=F", "ZN=F", "EURUSD=X", "GBPJPY=X",
    ] {
        let symbol = VenueSymbol::new(DataSource::Yahoo, text);
        for length in ["1h", "2h", "3h", "4h", "6h", "12h"] {
            let plan = symbol.plan(tf(length)).unwrap();
            assert_eq!(plan.base(), tf("1h"), "{text} {length}");
        }
        // A length no hour nests in still folds from the half hours, and the minutes from
        // themselves.
        assert_eq!(symbol.plan(tf("90m")).unwrap().base(), tf("30m"), "{text}");
        assert_eq!(symbol.plan(tf("30m")).unwrap().base(), tf("30m"), "{text}");
        assert_eq!(symbol.plan(tf("1D")).unwrap().base(), tf("1D"), "{text}");
    }
}

/// The hour is Yahoo's for a share on the regular session (its hours run from 09:30, as the
/// session grid cuts them, measured 2026-12-14) and for a future or pair (the whole hour). The
/// grains' shut at quarter hours: their hours and 4h stay folded from half hours.
#[test]
fn a_share_on_the_regular_session_folds_its_hours_from_yahoos_hour() {
    use crate::VenueSymbol;
    for text in ["AAPL", "SPY", "BRK-B", "GLDM"] {
        let symbol = VenueSymbol::new(DataSource::Yahoo, text);
        for length in ["1h", "2h", "3h", "4h"] {
            let plan = symbol.plan(tf(length)).unwrap();
            assert_eq!(plan.base(), tf("1h"), "{text} {length}");
            assert_eq!(plan.grid(), Grid::UsEquities, "{text}");
        }
        // What no hour nests in, and the minutes, come from the half hours and themselves.
        assert_eq!(symbol.plan(tf("90m")).unwrap().base(), tf("30m"), "{text}");
        assert_eq!(symbol.plan(tf("30m")).unwrap().base(), tf("30m"), "{text}");
        assert_eq!(symbol.plan(tf("1D")).unwrap().base(), tf("1D"), "{text}");
    }
}

/// Every market whose hours Yahoo cuts otherwise, or was not measured, keeps folding them from
/// half hours: the extended hours (its hour is the clock's before the open and after the close, and
/// the 09:30 one between), the grains, an index, a Toronto or European listing and a contract.
#[test]
fn every_other_hour_still_folds_from_half_hours() {
    use crate::VenueSymbol;
    use crate::market::session::SessionMode;
    for text in [
        "ZC=F", "ZS=F", "ZW=F", "^GSPC", "^VIX", "RY.TO", "VWCE.DE", "IWDA.AS",
    ] {
        let symbol = VenueSymbol::new(DataSource::Yahoo, text);
        for length in ["1h", "4h"] {
            let base = symbol.plan(tf(length)).unwrap().base();
            assert!(base < tf("1h"), "{text} {length}: {base}");
        }
    }
    // A share's extended hours (04:00 to 20:00) put a whole hour on the grid, but Yahoo's own
    // hour there is not that grid's: Yahoo has none of the night, so the sessions it lacks show
    // the regular grid and the extended one folds.
    for mode in [
        SessionMode::Regular,
        SessionMode::Extended,
        SessionMode::Hours24,
        SessionMode::Hours23,
    ] {
        let symbol = VenueSymbol::new(DataSource::Yahoo, "AAPL").in_session(mode);
        let plan = symbol.plan(tf("4h")).unwrap();
        let wanted = if symbol.grid() == Grid::UsEquities {
            tf("1h")
        } else {
            tf("30m")
        };
        assert_eq!(plan.base(), wanted, "{mode:?} {:?}", symbol.grid());
    }
    assert_eq!(
        VenueSymbol::new(DataSource::Yahoo, "AAPL")
            .in_session(SessionMode::Extended)
            .plan(tf("1h"))
            .unwrap()
            .base(),
        tf("30m")
    );
    // Alpaca's hour is cut on the clock, which is not where the regular session's hours are
    // (09:30): they fold from its half hours. Its extended grids open on the hour, so it nests there.
    let regular = VenueSymbol::new(DataSource::Alpaca, "AAPL");
    for length in ["1h", "4h"] {
        assert_eq!(
            regular.plan(tf(length)).unwrap().base(),
            tf("30m"),
            "{length}"
        );
    }
    let extended = regular.in_session(SessionMode::Extended);
    assert_eq!(extended.plan(tf("4h")).unwrap().base(), tf("1h"));
    // An option contract has no hour either.
    let option = VenueSymbol::new(DataSource::Yahoo, "AAPL261218C00200000");
    assert_eq!(option.plan(tf("4h")).unwrap().base(), tf("1m"));
}

#[test]
fn a_deriv_basket_shuts_at_weekends_and_every_other_synthetic_index_never_does() {
    let deriv = DataSource::Deriv;
    for market in crate::market::deriv::SYNTHETIC_INDICES {
        let basket = market.code.starts_with("WLD");
        assert_eq!(market.shuts_weekends, basket, "{}", market.code);
        assert_eq!(
            deriv.counts_down_bars_of(market.code),
            !basket,
            "{}",
            market.code
        );
        assert_eq!(deriv.bar_clock(market.code).is_none(), basket);
    }
    let formula = DataSource::Formula;
    assert!(formula.counts_down_bars_of("DERIV:R_75*DERIV:R_10"));
    assert!(!formula.counts_down_bars_of("DERIV:R_75*DERIV:WLDAUD"));
}

/// A day of 21:00 to 20:00 is stamped at the UTC midnight of its date, and its last hour in winter
/// is after the next one.
#[test]
fn an_extended_day_is_over_at_its_last_trade_and_not_at_a_utc_midnight() {
    use crate::market::session::SessionMode::ExtendedDays;
    use crate::market::session::local_instant;
    const DAY_MS: i64 = 86_400_000;
    let grid = ExtendedDays.grid();
    // Whether the candle that holds `date` is over at that many minutes past its midnight.
    let is_over = |length: &str, date: i64, minutes: i64| {
        let open = grid.bucket_start_ms(tf(length), date * DAY_MS);
        let close = grid.next_bucket_start_ms(tf(length), open) - 1;
        let now = local_instant(date, minutes * 60_000);
        close <= DataSource::Ibkr.market_time_ms("AAPL", ExtendedDays, now)
    };
    // A Monday in winter, one in summer (20:00 is midnight UTC), the half day before Christmas,
    // and New Year's Eve, which ends a month.
    let (winter, summer, half_day, month_end) = (20_801, 20_619, 20_811, 20_818);
    for (length, date, end) in [
        ("1d", winter, 20 * 60),
        ("1d", summer, 20 * 60),
        ("1d", half_day, 17 * 60),
        ("1d", month_end, 20 * 60),
        ("1M", month_end, 20 * 60),
    ] {
        for before in [-24 * 60, -90, -30, -1] {
            assert!(
                !is_over(length, date, end + before),
                "{length} {date} {before}"
            );
        }
        for after in [0, 30, 60, 90, 180, 24 * 60, 40 * 60] {
            assert!(
                is_over(length, date, end + after),
                "{length} {date} {after}"
            );
        }
    }
}
