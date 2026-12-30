//! End-to-end checks of `request.footprint()`: each test compiles a small original script and runs
//! it over 5-minute chart bars whose 1-minute intrabars a fake provider serves, then reads the
//! variables the last bar left behind.

use std::collections::HashMap;

use crate::compiler::program::SymbolInfo;
use crate::compiler::{self, NoLibraries};
use crate::runtime::session::{RunError, Session};
use crate::runtime::support::{SecurityDataProvider, SecurityKey};
use crate::runtime::value::RuntimeValue;
use crate::syntax::token::Limits;
use local_charts_market_core::Kline;

const MINUTE: i64 = 60_000;

fn candle(open_time: i64, open: f64, high: f64, low: f64, close: f64, volume: f64) -> Kline {
    Kline {
        open_time,
        close_time: open_time + MINUTE - 1,
        open,
        high,
        low,
        close,
        volume,
    }
}

/// Chart bars `spacing` minutes long, from time 0.
fn chart(count: usize, spacing: i64) -> Vec<Kline> {
    (0..count)
        .map(|index| {
            let open_time = index as i64 * spacing * MINUTE;
            let mut bar = candle(open_time, 100.0, 105.0, 100.0, 105.0, 50.0);
            bar.close_time = open_time + spacing * MINUTE - 1;
            bar
        })
        .collect()
}

/// Five 1-minute intrabars per 5-minute bar, each filling one whole row of height 1: 100-101 up to
/// 104-105. All buy, except the second, which closed down and so is 10 sold on 101-102.
fn intrabars(count: usize) -> Vec<Kline> {
    let mut candles = Vec::new();
    for bar in 0..count as i64 {
        for step in 0..5 {
            let open_time = (bar * 5 + step) * MINUTE;
            let low = 100.0 + step as f64;
            candles.push(if step == 1 {
                candle(open_time, low + 1.0, low + 1.0, low, low, 10.0)
            } else {
                candle(open_time, low, low + 1.0, low, low + 1.0, 10.0)
            });
        }
    }
    candles
}

struct Intrabars(Vec<Kline>);

impl SecurityDataProvider for Intrabars {
    fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
        (key.interval == 60.0 && key.symbol.is_empty()).then(|| self.0.clone())
    }
}

fn session(body: &str, mintick: f64, provider: Option<Vec<Kline>>) -> Session {
    let source = format!("//@version=6\nindicator(\"T\")\n{body}");
    let program = compiler::compile(&source, Limits::default(), &NoLibraries);
    assert!(program.is_valid(), "{:?}", program.diagnostics);
    Session::new(
        program,
        HashMap::new(),
        Limits::default(),
        Some(mintick),
        SymbolInfo::default(),
        provider.map(|candles| Box::new(Intrabars(candles)) as Box<dyn SecurityDataProvider>),
        None,
    )
}

/// `body` run over three 5-minute bars with the fixture's intrabars.
fn run(body: &str) -> Session {
    let mut session = session(body, 1.0, Some(intrabars(3)));
    if let Err(error) = session.evaluate(&chart(3, 5)) {
        panic!("{error:?}");
    }
    session
}

fn value(session: &Session, name: &str) -> RuntimeValue {
    session
        .working
        .variables
        .get(name)
        .cloned()
        .unwrap_or_else(|| panic!("no variable {name}"))
}

fn float(session: &Session, name: &str) -> f64 {
    value(session, name)
        .number()
        .unwrap_or_else(|| panic!("{name} is {:?}", value(session, name)))
}

fn failure(mut session: Session, bars: &[Kline]) -> String {
    match session.evaluate(bars) {
        Err(RunError::Script(diagnostic)) => format!("{} {}", diagnostic.code, diagnostic.message),
        other => panic!("expected a script error, got {:?}", other.map(|_| ())),
    }
}

#[test]
fn the_bar_totals_are_the_intrabars_split_by_direction() {
    let session = run("footprint fp = request.footprint(1)\n\
         buy = na(fp) ? na : fp.buy_volume()\n\
         sell = na(fp) ? na : fp.sell_volume()\n\
         total = na(fp) ? na : fp.total_volume()\n\
         delta = na(fp) ? na : fp.delta()\n\
         plot(close)");
    assert_eq!(float(&session, "buy"), 40.0);
    assert_eq!(float(&session, "sell"), 10.0);
    assert_eq!(float(&session, "total"), 50.0);
    assert_eq!(float(&session, "delta"), 30.0);
}

#[test]
fn function_syntax_and_method_syntax_agree() {
    let session = run("footprint fp = request.footprint(1)\n\
         method_delta = fp.delta()\n\
         function_delta = footprint.delta(fp)\n\
         method_up = fp.poc().up_price()\n\
         function_up = volume_row.up_price(footprint.poc(fp))\n\
         plot(close)");
    assert_eq!(float(&session, "method_delta"), 30.0);
    assert_eq!(float(&session, "function_delta"), 30.0);
    assert_eq!(float(&session, "method_up"), 103.0);
    assert_eq!(float(&session, "function_up"), 103.0);
}

#[test]
fn the_poc_and_value_area_rows_are_volume_rows() {
    let session = run("footprint fp = request.footprint(1, 70)\n\
         volume_row poc = fp.poc()\n\
         volume_row vah = fp.vah()\n\
         volume_row val = fp.val()\n\
         poc_down = poc.down_price()\n\
         poc_total = poc.total_volume()\n\
         vah_up = vah.up_price()\n\
         val_down = val.down_price()\n\
         plot(close)");
    // Every row holds 10, so the point of control is the middle one, and 70 % of 50 takes all five.
    assert_eq!(float(&session, "poc_down"), 102.0);
    assert_eq!(float(&session, "poc_total"), 10.0);
    assert_eq!(float(&session, "vah_up"), 105.0);
    assert_eq!(float(&session, "val_down"), 100.0);
}

#[test]
fn the_rows_are_an_array_from_the_lowest_price_up() {
    let session = run("footprint fp = request.footprint(1)\n\
         array<volume_row> rows = fp.rows()\n\
         count = rows.size()\n\
         first_down = rows.first().down_price()\n\
         sold_in_second = rows.get(1).sell_volume()\n\
         sold = 0.0\n\
         for row in rows\n\
         \x20   sold += row.sell_volume()\n\
         plot(close)");
    assert_eq!(float(&session, "count"), 5.0);
    assert_eq!(float(&session, "first_down"), 100.0);
    assert_eq!(float(&session, "sold_in_second"), 10.0);
    assert_eq!(float(&session, "sold"), 10.0);
}

#[test]
fn a_row_is_found_by_a_price_inside_it_and_na_outside() {
    let session = run("footprint fp = request.footprint(1)\n\
         inside = fp.get_row_by_price(103.5).down_price()\n\
         outside = na(fp.get_row_by_price(99.0))\n\
         plot(close)");
    assert_eq!(float(&session, "inside"), 103.0);
    assert_eq!(value(&session, "outside"), RuntimeValue::Bool(true));
}

#[test]
fn imbalances_follow_the_percentage_argument() {
    let source = |percent: &str| {
        format!(
            "footprint fp = request.footprint(1, 70, {percent})\n\
             array<volume_row> rows = fp.rows()\n\
             buy_at_2 = rows.get(2).has_buy_imbalance()\n\
             sell_at_1 = rows.get(1).has_sell_imbalance()\n\
             buy_at_0 = rows.get(0).has_buy_imbalance()\n\
             plot(close)"
        )
    };
    // Row 1 sold 10 and row 2 bought 10 against it, so each is an imbalance at 100 %, not at 300 %.
    let level = run(&source("imbalance_percent = 100"));
    assert_eq!(value(&level, "buy_at_2"), RuntimeValue::Bool(true));
    assert_eq!(value(&level, "sell_at_1"), RuntimeValue::Bool(true));
    assert_eq!(value(&level, "buy_at_0"), RuntimeValue::Bool(false));
    let default = run(&source("300"));
    assert_eq!(value(&default, "buy_at_2"), RuntimeValue::Bool(false));
    assert_eq!(value(&default, "sell_at_1"), RuntimeValue::Bool(false));
}

#[test]
fn a_footprint_can_be_named_in_declarations_functions_and_methods() {
    let session = run("var footprint held = na\n\
         footprint fp = request.footprint(1)\n\
         held := fp\n\
         total_of(footprint f) =>\n\
         \x20   f.total_volume()\n\
         method top(volume_row this) =>\n\
         \x20   this.up_price()\n\
         method stats(footprint this) =>\n\
         \x20   this.buy_volume()\n\
         from_function = total_of(held)\n\
         from_method = fp.poc().top()\n\
         from_footprint_method = fp.stats()\n\
         plot(close)");
    assert_eq!(float(&session, "from_function"), 50.0);
    assert_eq!(float(&session, "from_method"), 103.0);
    assert_eq!(float(&session, "from_footprint_method"), 40.0);
}

#[test]
fn an_earlier_bars_footprint_is_reached_with_history() {
    let session = run("footprint fp = request.footprint(1)\n\
         footprint before = fp[1]\n\
         known = not na(before)\n\
         before_total = na(before) ? na : before.total_volume()\n\
         plot(close)");
    assert_eq!(value(&session, "known"), RuntimeValue::Bool(true));
    assert_eq!(float(&session, "before_total"), 50.0);
}

#[test]
fn a_bar_without_intrabars_has_no_footprint() {
    // The provider has candles for the first bar only.
    let mut missing = session(
        "footprint fp = request.footprint(1)\n\
         none = na(fp)\n\
         plot(close)",
        1.0,
        Some(intrabars(1)),
    );
    missing.evaluate(&chart(3, 5)).unwrap();
    assert_eq!(value(&missing, "none"), RuntimeValue::Bool(true));
    // No provider at all.
    let mut nothing = session(
        "footprint fp = request.footprint(1)\n\
         none = na(fp)\n\
         plot(close)",
        1.0,
        None,
    );
    nothing.evaluate(&chart(3, 5)).unwrap();
    assert_eq!(value(&nothing, "none"), RuntimeValue::Bool(true));
}

#[test]
fn a_one_minute_chart_has_no_footprint() {
    let mut one_minute = session(
        "footprint fp = request.footprint(1)\n\
         none = na(fp)\n\
         plot(close)",
        1.0,
        Some(intrabars(3)),
    );
    one_minute.evaluate(&chart(15, 1)).unwrap();
    assert_eq!(value(&one_minute, "none"), RuntimeValue::Bool(true));
}

#[test]
fn rows_a_tick_tall_on_a_wide_bar_are_no_footprint() {
    // 5 of range at a tick of 0.001 is five thousand rows.
    let mut wide = session(
        "footprint fp = request.footprint(1)\n\
         none = na(fp)\n\
         plot(close)",
        0.001,
        Some(intrabars(3)),
    );
    wide.evaluate(&chart(3, 5)).unwrap();
    assert_eq!(value(&wide, "none"), RuntimeValue::Bool(true));
}

#[test]
fn a_script_may_repeat_its_request_but_not_change_it() {
    let same = run("a = request.footprint(1, 70)\n\
         b = request.footprint(1, 70)\n\
         both = not na(a) and not na(b)\n\
         plot(close)");
    assert_eq!(value(&same, "both"), RuntimeValue::Bool(true));
    let different = session(
        "a = request.footprint(1)\n\
         b = request.footprint(2)\n\
         plot(close)",
        1.0,
        Some(intrabars(3)),
    );
    let message = failure(different, &chart(3, 5));
    assert!(message.starts_with("PINE4033"), "{message}");
}

#[test]
fn bad_arguments_are_errors() {
    for (arguments, code) in [
        ("0", "PINE4035"),
        ("1.5", "PINE4035"),
        ("na", "PINE4035"),
        ("1, 0", "PINE4035"),
        ("1, 101", "PINE4035"),
        ("1, 70, 0", "PINE4035"),
    ] {
        let script = session(
            &format!("fp = request.footprint({arguments})\nplot(close)"),
            1.0,
            Some(intrabars(3)),
        );
        let message = failure(script, &chart(3, 5));
        assert!(message.starts_with(code), "{arguments}: {message}");
    }
}

#[test]
fn a_footprint_function_needs_an_id_that_is_not_na() {
    let script = session(
        "footprint fp = na\n\
         x = footprint.delta(fp)\n\
         plot(close)",
        1.0,
        Some(intrabars(3)),
    );
    let message = failure(script, &chart(3, 5));
    assert!(message.starts_with("PINE4036"), "{message}");
}

#[test]
fn a_request_inside_another_request_is_an_error() {
    let script = session(
        "x = request.security(syminfo.tickerid, \"5\", request.footprint(1))\n\
         plot(close)",
        1.0,
        Some(intrabars(3)),
    );
    let message = failure(script, &chart(3, 5));
    assert!(message.starts_with("PINE4034"), "{message}");
}

#[test]
fn the_request_compiles_with_one_warning_about_its_limits() {
    let source = "//@version=6\nindicator(\"T\")\nfootprint fp = request.footprint(1)\nplot(close)";
    let program = compiler::compile(source, Limits::default(), &NoLibraries);
    assert!(program.is_valid(), "{:?}", program.diagnostics);
    let codes: Vec<&str> = program
        .diagnostics
        .iter()
        .map(|diagnostic| diagnostic.code.as_str())
        .collect();
    assert_eq!(codes, ["PINE7001"], "{:?}", program.diagnostics);
    assert!(
        program.diagnostics[0].message.contains("1-minute"),
        "{}",
        program.diagnostics[0].message
    );
}

/// Scripts in the shape TradingView's documentation shows (written fresh here) compile with no
/// error: the labels, boxes and linefills they draw are the engine's own.
#[test]
fn scripts_in_the_documented_shapes_compile() {
    let summary = "//@version=6\n\
        indicator(\"Footprint summary\", overlay = true, max_labels_count = 50)\n\
        int ticksInput = input.int(100, \"Ticks per row\", minval = 1)\n\
        int vaInput = input.int(70, \"Value area %\", minval = 1)\n\
        footprint reqFootprint = request.footprint(ticksInput, vaInput)\n\
        if barstate.islast and not na(reqFootprint)\n\
        \x20   float buyVol = reqFootprint.buy_volume()\n\
        \x20   float sellVol = reqFootprint.sell_volume()\n\
        \x20   float delta = reqFootprint.delta()\n\
        \x20   volume_row poc = reqFootprint.poc()\n\
        \x20   volume_row vah = reqFootprint.vah()\n\
        \x20   volume_row val = reqFootprint.val()\n\
        \x20   color tint = delta >= 0 ? color.teal : color.maroon\n\
        \x20   label.new(bar_index, high, \"Buy: \" + str.tostring(buyVol, format.volume) + \"\\nPOC: \" + str.tostring(poc.up_price()), color = tint, textcolor = color.white)\n\
        \x20   linefill.new(line.new(bar_index, vah.up_price(), bar_index - 1, vah.up_price()), line.new(bar_index, val.down_price(), bar_index - 1, val.down_price()), color.new(color.orange, 80))\n\
        plot(not na(reqFootprint) ? reqFootprint.total_volume() : na, \"Total\", display = display.data_window)\n";
    let rows = "//@version=6\n\
        indicator(\"Footprint rows\", max_boxes_count = 500)\n\
        int imbalanceInput = input.int(300, \"Imbalance %\", 1)\n\
        footprint reqFootprint = request.footprint(100, imbalance_percent = imbalanceInput)\n\
        if barstate.islast and not na(reqFootprint)\n\
        \x20   array<volume_row> volumeRowsArray = reqFootprint.rows()\n\
        \x20   for row in volumeRowsArray\n\
        \x20       bool buyImbalance = row.has_buy_imbalance()\n\
        \x20       bool sellImbalance = row.has_sell_imbalance()\n\
        \x20       float upPrice = row.up_price()\n\
        \x20       float dnPrice = row.down_price()\n\
        \x20       box.new(bar_index, upPrice, bar_index + 1, dnPrice, #787b8650, 1, text = str.tostring(row.delta()))\n\
        plot(close)\n";
    for (source, draws_labels) in [(summary, true), (rows, false)] {
        let program = compiler::compile(source, Limits::default(), &NoLibraries);
        assert!(program.is_valid(), "{:?}", program.diagnostics);
        let errors: Vec<_> = program
            .diagnostics
            .iter()
            .filter(|diagnostic| {
                diagnostic.severity == crate::syntax::token::DiagnosticSeverity::Error
            })
            .collect();
        assert!(errors.is_empty(), "{errors:?}");
        // And they run: one row 100 ticks tall holds the whole bar.
        let mut running = Session::new(
            program,
            HashMap::new(),
            Limits::default(),
            Some(0.01),
            SymbolInfo::default(),
            Some(Box::new(Intrabars(intrabars(3)))),
            None,
        );
        if let Err(error) = running.evaluate(&chart(3, 5)) {
            panic!("{error:?}");
        }
        let output = running.output();
        if draws_labels {
            assert!(!output.labels.is_empty());
        } else {
            assert!(!output.boxes.is_empty());
        }
    }
}

/// A provider whose candles can grow after the first request, like a live market.
#[derive(Clone)]
struct Growing(std::sync::Arc<std::sync::Mutex<Vec<Kline>>>);

impl SecurityDataProvider for Growing {
    fn candles(&self, key: &SecurityKey) -> Option<Vec<Kline>> {
        (key.interval == 60.0).then(|| self.0.lock().unwrap().clone())
    }
}

/// The last value of the plot of the footprint's total volume, `-1` where it is `na`.
fn total_after(
    controller: &mut crate::runtime::execution::ExecutionController,
    bars: &[Kline],
    now_ms: i64,
) -> Option<f64> {
    let update = controller.update(bars, None, now_ms);
    assert!(update.error.is_none(), "{:?}", update.error);
    update.output.plots[0].values.iter().next_back().flatten()
}

fn controller(
    provider: impl SecurityDataProvider + 'static,
) -> crate::runtime::execution::ExecutionController {
    crate::runtime::execution::ExecutionController::new(
        "//@version=6\nindicator(\"T\")\n\
         footprint fp = request.footprint(1)\n\
         plot(na(fp) ? -1.0 : fp.total_volume())",
        HashMap::new(),
        SymbolInfo::default(),
        None,
        Limits::default(),
        &NoLibraries,
        Some(Box::new(provider)),
        None,
    )
    .unwrap()
}

#[test]
fn a_bar_that_opens_after_the_first_request_gets_its_footprint() {
    let candles = std::sync::Arc::new(std::sync::Mutex::new(intrabars(3)));
    let mut controller = controller(Growing(candles.clone()));
    let closed = i64::MAX / 2;
    assert_eq!(
        total_after(&mut controller, &chart(3, 5), closed),
        Some(50.0)
    );
    // A fourth bar closes, and its candles arrive with it.
    *candles.lock().unwrap() = intrabars(4);
    assert_eq!(
        total_after(&mut controller, &chart(4, 5), closed),
        Some(50.0)
    );
}

/// Answers as far as the chart reaches, as the app's provider does during a bar replay.
struct UpToTheChart;

impl SecurityDataProvider for UpToTheChart {
    fn candles(&self, _key: &SecurityKey) -> Option<Vec<Kline>> {
        None
    }

    fn candles_over(
        &self,
        key: &SecurityKey,
        chart: crate::runtime::support::ChartSpan,
    ) -> Option<Vec<Kline>> {
        (key.interval == 60.0).then(|| {
            let mut candles = intrabars(8);
            candles.retain(|candle| candle.open_time < chart.end_ms);
            candles
        })
    }
}

#[test]
fn every_bar_added_one_at_a_time_gets_its_footprint() {
    let mut controller = controller(UpToTheChart);
    let closed = i64::MAX / 2;
    for count in 3..=6 {
        assert_eq!(
            total_after(&mut controller, &chart(count, 5), closed),
            Some(50.0),
            "{count} bars"
        );
    }
}

/// One traded unit in every candle there is by the chart's end.
struct Steady;

impl SecurityDataProvider for Steady {
    fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
        None
    }

    fn candles_over(
        &self,
        key: &SecurityKey,
        chart: crate::runtime::support::ChartSpan,
    ) -> Option<Vec<Kline>> {
        let step = key.interval as usize * 1_000;
        let opens = (chart.start_ms..chart.end_ms).step_by(step);
        Some(
            opens
                .map(|open| candle(open, 100.0, 101.0, 100.0, 101.0, 1.0))
                .collect(),
        )
    }
}

/// A month's footprint holds all of its own trades and none of the next one's: February is not 30
/// days long, and January's last day is its own.
#[test]
fn a_months_footprint_is_of_that_month() {
    use local_charts_market_core::calendar::days_from_civil;
    const DAY: i64 = 1_440 * MINUTE;
    for (year, february) in [(2023, 28.0), (2024, 29.0)] {
        let open = |month| days_from_civil(year, month, 1) * DAY;
        let bars: Vec<Kline> = (1..=4)
            .map(|month| Kline {
                close_time: open(month + 1) - 1,
                ..candle(open(month), 100.0, 101.0, 100.0, 101.0, 1.0)
            })
            .collect();
        let mut controller = controller(Steady);
        let update = controller.update(&bars, None, i64::MAX / 2);
        assert!(update.error.is_none(), "{:?}", update.error);
        let days: Vec<_> = update.output.plots[0]
            .values
            .iter()
            .map(|candles| candles.map(|count| count / 288.0))
            .collect();
        assert_eq!(days, [31.0, february, 31.0, 30.0].map(Some), "{year}");
    }
}

#[test]
fn the_forming_bar_gets_the_intrabars_so_far() {
    let candles = std::sync::Arc::new(std::sync::Mutex::new(intrabars(3)));
    let mut controller = controller(Growing(candles.clone()));
    assert_eq!(
        total_after(&mut controller, &chart(3, 5), i64::MAX / 2),
        Some(50.0)
    );
    // The fourth bar has run for three minutes of five: three of its intrabars are in.
    *candles.lock().unwrap() = intrabars(4)[..18].to_vec();
    let three_minutes_in = (15 + 3) * MINUTE;
    assert_eq!(
        total_after(&mut controller, &chart(4, 5), three_minutes_in),
        Some(30.0)
    );
}

#[test]
fn older_history_loaded_later_gets_footprints_too() {
    // The chart first holds bars 1 and 2; then bar 0 is prepended.
    let candles = std::sync::Arc::new(std::sync::Mutex::new(intrabars(3)[5..].to_vec()));
    let mut controller = crate::runtime::execution::ExecutionController::new(
        "//@version=6\nindicator(\"T\")\n\
         footprint fp = request.footprint(1)\n\
         plot(na(fp) ? -1.0 : fp.total_volume())",
        HashMap::new(),
        SymbolInfo::default(),
        None,
        Limits::default(),
        &NoLibraries,
        Some(Box::new(Growing(candles.clone()))),
        None,
    )
    .unwrap();
    let closed = i64::MAX / 2;
    let bars = chart(3, 5);
    let update = controller.update(&bars[1..], None, closed);
    assert_eq!(
        update.output.plots[0].values.to_vec(),
        [Some(50.0), Some(50.0)]
    );
    *candles.lock().unwrap() = intrabars(3);
    let update = controller.update(&bars, None, closed);
    assert_eq!(
        update.output.plots[0].values.to_vec(),
        [Some(50.0), Some(50.0), Some(50.0)]
    );
}

#[test]
fn lane_f_probe_a_confirmed_only_footprint_refreshes_the_live_tail_of_the_history_load() {
    let candles = std::sync::Arc::new(std::sync::Mutex::new(intrabars(4)[..19].to_vec()));
    let mut ctrl = crate::runtime::execution::ExecutionController::new(
        "//@version=6\nindicator(\"T\")\n\
         footprint fp = barstate.isconfirmed ? request.footprint(1) : na\n\
         plot(na(fp) ? -1.0 : fp.total_volume())",
        HashMap::new(),
        SymbolInfo::default(),
        None,
        Limits::default(),
        &NoLibraries,
        Some(Box::new(Growing(candles.clone()))),
        None,
    )
    .unwrap();
    let bars = chart(4, 5);
    let end = bars[3].close_time + 1;
    // The three historical calls share a series that also includes the forming fourth bar.
    assert_eq!(total_after(&mut ctrl, &bars, end - 10_000), Some(-1.0));
    *candles.lock().unwrap() = intrabars(4);
    assert_eq!(
        total_after(&mut ctrl, &bars, end),
        Some(50.0),
        "a script that waits for confirmation must see all five intrabars"
    );
}

#[test]
fn forming_bar_close_within_live_refresh_refetches_complete_footprint() {
    for same_ohlcv_on_close in [true, false] {
        let candles = std::sync::Arc::new(std::sync::Mutex::new(intrabars(3)));
        let mut ctrl = crate::runtime::execution::ExecutionController::new(
            "//@version=6\nindicator(\"T\")\n\
             footprint fp = request.footprint(1)\n\
             plot(na(fp) ? -1.0 : fp.total_volume())\n\
             plot(na(fp[1]) ? -1.0 : fp[1].total_volume())",
            HashMap::new(),
            SymbolInfo::default(),
            None,
            Limits::default(),
            &NoLibraries,
            Some(Box::new(Growing(candles.clone()))),
            None,
        )
        .unwrap();
        let closed = i64::MAX / 2;
        let bars3 = chart(3, 5);
        let u = ctrl.update(&bars3, None, closed);
        assert_eq!(
            u.output.plots[0].values.iter().next_back().flatten(),
            Some(50.0)
        );

        // Forming 4th bar (15m..20m), 10 seconds before close, with only 4 of 5 intrabars (total 40).
        *candles.lock().unwrap() = intrabars(4)[..19].to_vec();
        let mut bars4 = chart(4, 5);
        let pre_close = bars4[3].close_time - 10_000;
        let u = ctrl.update(&bars4, None, pre_close);
        assert_eq!(
            u.output.plots[0].values.iter().next_back().flatten(),
            Some(40.0),
            "forming bar should read partial 40.0"
        );

        // Immediately (< 30s LIVE_REFRESH) the 5th intrabar arrives and the bar closes.
        *candles.lock().unwrap() = intrabars(4);
        if !same_ohlcv_on_close {
            bars4[3].close += 0.25;
        }
        let at_close = bars4[3].close_time + 1;
        let u = ctrl.update(&bars4, None, at_close);
        assert_eq!(
            u.output.plots[0].values.iter().next_back().flatten(),
            Some(50.0),
            "confirmed close must refetch complete 50.0 (same_ohlcv={same_ohlcv_on_close})"
        );

        // On the next bar, fp[1] must also see the confirmed 50.0, not the stale pre-close 40.0.
        *candles.lock().unwrap() = intrabars(5);
        let bars5 = chart(5, 5);
        let u = ctrl.update(&bars5, None, closed);
        assert_eq!(
            u.output.plots[1].values.iter().next_back().flatten(),
            Some(50.0),
            "fp[1] after close must hold 50.0 (same_ohlcv={same_ohlcv_on_close})"
        );
    }
}

#[test]
fn us_extended_days_daily_footprint_uses_session_bounds() {
    use local_charts_market_core::calendar::days_from_civil;
    use local_charts_market_core::market::bucket::Grid;
    const DAY: i64 = 1_440 * MINUTE;
    const HOUR: i64 = 60 * MINUTE;

    // 2026-12-07 (Mon) and 2026-12-08 (Tue) in EST (UTC-5):
    // UsExtendedDays trades 21:00 NY prev evening (02:00Z) .. 20:00 NY (01:00Z next day).
    let dec7 = days_from_civil(2026, 12, 7) * DAY;
    let dec8 = days_from_civil(2026, 12, 8) * DAY;
    let dec9 = days_from_civil(2026, 12, 9) * DAY;

    let bars = vec![
        Kline {
            open_time: dec7,
            close_time: dec8 - 1,
            open: 100.0,
            high: 101.0,
            low: 100.0,
            close: 101.0,
            volume: 17.0,
        },
        Kline {
            open_time: dec8,
            close_time: dec9 - 1,
            open: 100.0,
            high: 101.0,
            low: 100.0,
            close: 101.0,
            volume: 24.0,
        },
    ];

    struct ExtendedIntrabars(Vec<Kline>);
    impl SecurityDataProvider for ExtendedIntrabars {
        fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
            None
        }
        fn candles_over(
            &self,
            _: &SecurityKey,
            chart: crate::runtime::support::ChartSpan,
        ) -> Option<Vec<Kline>> {
            Some(
                self.0
                    .iter()
                    .filter(|c| c.open_time >= chart.start_ms && c.open_time < chart.end_ms)
                    .cloned()
                    .collect(),
            )
        }
    }

    let intrabar_candles = vec![
        // Dec 6 21:00 EST = Dec 7 02:00Z -> belongs to Dec 7
        candle(dec7 + 2 * HOUR, 100.0, 101.0, 100.0, 101.0, 10.0),
        // Dec 7 19:00 EST = Dec 8 00:00Z -> belongs to Dec 7 (NOT Dec 8!)
        candle(dec8, 100.0, 101.0, 100.0, 101.0, 7.0),
        // Dec 7 21:00 EST = Dec 8 02:00Z -> belongs to Dec 8
        candle(dec8 + 2 * HOUR, 100.0, 101.0, 100.0, 101.0, 11.0),
        // Dec 8 19:00 EST = Dec 9 00:00Z -> belongs to Dec 8 (tests candles_over end_ms >= 01:00Z)
        candle(dec9, 100.0, 101.0, 100.0, 101.0, 13.0),
    ];

    let mut info = SymbolInfo::default();
    info.grid = Grid::UsExtendedDays;
    let mut ctrl = crate::runtime::execution::ExecutionController::new(
        "//@version=6\nindicator(\"T\")\n\
         footprint fp = request.footprint(1)\n\
         plot(na(fp) ? -1.0 : fp.total_volume())",
        HashMap::new(),
        info,
        None,
        Limits::default(),
        &NoLibraries,
        Some(Box::new(ExtendedIntrabars(intrabar_candles))),
        None,
    )
    .unwrap();
    let update = ctrl.update(&bars, None, i64::MAX / 2);
    assert!(update.error.is_none(), "{:?}", update.error);
    assert_eq!(
        update.output.plots[0].values.to_vec(),
        vec![Some(17.0), Some(24.0)],
        "Dec 7 must include Dec 8 00:00Z (10+7=17) and Dec 8 must include Dec 9 00:00Z (11+13=24)"
    );
}
