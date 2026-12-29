//! Random live feeds for a chart left open: prices, closes by the clock, final values that come
//! late, reconnects, gaps, history paged in, a source that fails or changes its mind. What a script
//! shows, says and asks for on them is the same in every build of the engine
//! (`what_a_chart_left_open_gives`), whatever that build does to get there.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use super::random_scripts::{OneLibrary, generated};
use crate::compiler::program::SymbolInfo;
use crate::fixtures::limits;
use crate::runtime::execution::ExecutionController;
use crate::runtime::support::{ChartSpan, SecurityDataProvider, SecurityKey, SeriesDepth};
use crate::time::bucket;
use local_charts_bars::ChartKind;
use local_charts_market_core::market::bucket::Grid;
use local_charts_market_core::{Kline, Timeframe};

pub(super) struct Dice(u64);

impl Dice {
    pub(super) fn unit(&mut self) -> f64 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        ((self.0 ^ (self.0 >> 31)) >> 11) as f64 / (1u64 << 53) as f64
    }

    pub(super) fn below(&mut self, count: usize) -> usize {
        ((self.unit() * count as f64) as usize).min(count - 1)
    }

    pub(super) fn one_in(&mut self, count: usize) -> bool {
        self.below(count) == 0
    }

    pub(super) fn price(&mut self, near: f64) -> f64 {
        ((near * (1.0 + (self.unit() - 0.5) * 0.02)).max(1.0) * 100.0).round() / 100.0
    }
}

/// What the provider holds of the requested series, which both controllers read.
pub(super) struct World {
    pub(super) grid: Grid,
    pub(super) now: i64,
    /// Moves on when the source corrects an old candle.
    pub(super) edition: i64,
    /// Whether each ask starts a fixed number of candles before the chart's end, not at one place.
    pub(super) slides: bool,
    pub(super) fails: bool,
    /// Moves on when the source is to give nothing the next time it is asked for each series.
    pub(super) stutters: usize,
    /// How long ago its answers were read; None when it does not know.
    pub(super) age: Option<Duration>,
}

pub(super) struct Provider {
    pub(super) world: Arc<Mutex<World>>,
    pub(super) asked: Arc<Mutex<Vec<String>>>,
    /// The stutters each series has had.
    pub(super) stuttered: Mutex<HashMap<String, usize>>,
}

/// Where the bucket before the one opening at `open` does: `start` may date a moment of the night or
/// the weekend to the day after it.
fn earlier(open: i64, step: i64, start: impl Fn(i64) -> i64) -> i64 {
    let mut at = open;
    loop {
        at -= (step / 2).min(43_200_000);
        let found = start(at);
        if found < open {
            return found;
        }
    }
}

fn scatter(seed: i64) -> f64 {
    let mut dice = Dice(seed as u64 ^ 0x9E37_79B9_7F4A_7C15);
    dice.unit();
    dice.unit()
}

impl SecurityDataProvider for Provider {
    fn candles(&self, _: &SecurityKey) -> Option<Vec<Kline>> {
        None
    }

    fn candles_over(&self, key: &SecurityKey, chart: ChartSpan) -> Option<Vec<Kline>> {
        let world = self.world.lock().unwrap();
        let series = format!("{} {} {:?}", key.symbol, key.interval, key.depth);
        let mut stuttered = self.stuttered.lock().unwrap();
        let had = stuttered.entry(series.clone()).or_default();
        let stutters = std::mem::replace(had, world.stutters) != world.stutters;
        self.asked
            .lock()
            .unwrap()
            .push(format!("{series} {chart:?}"));
        if world.fails || stutters {
            return None;
        }
        let step = (key.interval * 1_000.0) as i64;
        let count = match key.depth {
            SeriesDepth::Newest(count) => count,
            SeriesDepth::Chart => 40 + ((chart.end_ms - chart.start_ms) / step) as usize,
        };
        let mut open = bucket::start(world.grid, chart.end_ms - 1, key.interval);
        let mut candles = Vec::new();
        while candles.len() < count {
            let end = bucket::end(world.grid, open, key.interval);
            let corrected = i64::from(scatter(open ^ 77) < 0.02) * world.edition;
            let forming = if end > world.now { world.now } else { 0 };
            let value = |part: i64| {
                100.0 + scatter(open / 1_000 + part * 7_919 + corrected * 104_729 + forming) * 10.0
            };
            candles.push(Kline {
                open_time: open,
                close_time: end - 1,
                open: value(1),
                high: 111.0 + value(2),
                low: value(3) - 50.0,
                close: value(4),
                volume: value(5),
            });
            open = earlier(open, step, |at| bucket::start(world.grid, at, key.interval));
        }
        candles.reverse();
        if !world.slides && key.depth == SeriesDepth::Chart {
            let first = bucket::start(world.grid, chart.start_ms - 30 * step, key.interval);
            candles.retain(|candle| candle.open_time >= first);
        }
        Some(candles)
    }

    fn grid(&self, _: &str) -> Grid {
        self.world.lock().unwrap().grid
    }

    fn answer_age(&self, _: &SecurityKey) -> Option<Duration> {
        self.world.lock().unwrap().age
    }
}

#[derive(Clone, Copy, Debug)]
pub(super) struct Market {
    pub(super) grid: Grid,
    pub(super) timeframe: Timeframe,
    /// Near where the feed starts.
    pub(super) start: i64,
    pub(super) constructed: bool,
    pub(super) no_volume: bool,
}

pub(super) struct Feed {
    pub(super) dice: Dice,
    pub(super) market: Market,
    pub(super) bars: Vec<Kline>,
    pub(super) now: i64,
    pub(super) view: Option<(i64, i64)>,
}

impl Feed {
    pub(super) fn new(seed: u64, market: Market, count: usize) -> Self {
        let mut feed = Self {
            dice: Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1),
            market,
            bars: Vec::new(),
            now: 0,
            view: None,
        };
        let mut opens = vec![market.start];
        while opens.len() < count {
            opens.push(feed.open_before(*opens.last().unwrap()));
        }
        opens.reverse();
        let mut near = 100.0;
        for open in opens {
            let bar = feed.bar(open, near);
            near = bar.close;
            feed.bars.push(bar);
        }
        let last = feed.bars.last().unwrap();
        feed.now = (last.open_time + last.close_time) / 2;
        feed
    }

    fn trades(&self, open: i64) -> bool {
        let day = self.market.timeframe == Timeframe::DAY_1;
        let grid = self.market.grid;
        grid.is_trading(if day { open + 60_000_000 } else { open })
            && (day || grid.bucket_start_ms(self.market.timeframe, open) == open)
    }

    fn open_before(&self, open: i64) -> i64 {
        let Market {
            grid, timeframe, ..
        } = self.market;
        let mut at = open;
        loop {
            at = earlier(at, timeframe.nominal_ms(), |at| {
                grid.bucket_start_ms(timeframe, at)
            });
            if self.trades(at) {
                return at;
            }
        }
    }

    fn open_after(&self, open: i64) -> i64 {
        let mut at = open;
        loop {
            let Market {
                grid, timeframe, ..
            } = self.market;
            let next = grid.next_bucket_start_ms(timeframe, at);
            // A session's close can lie inside a bucket, whose next opens there again.
            at = if next > at {
                next
            } else {
                at + timeframe.nominal_ms()
            };
            if self.trades(at) {
                return at;
            }
        }
    }

    fn bar(&mut self, open_time: i64, near: f64) -> Kline {
        let (open, close) = (self.dice.price(near), self.dice.price(near));
        Kline {
            open_time,
            close_time: self
                .market
                .grid
                .next_bucket_start_ms(self.market.timeframe, open_time)
                - 1,
            open,
            high: self.dice.price(near).max(open).max(close),
            low: self.dice.price(near).min(open).min(close),
            close,
            volume: if self.market.no_volume {
                f64::NAN
            } else {
                (self.dice.unit() * 1_000.0).round()
            },
        }
    }

    fn correct(&mut self, index: usize) {
        let before = self.bars[index].clone();
        let after = self.bar(before.open_time, before.close);
        self.bars[index] = match self.dice.below(3) {
            // What a real correction mostly is: the volume alone.
            0 => Kline {
                volume: after.volume,
                ..before
            },
            1 => Kline {
                close: after.close,
                high: before.high.max(after.close),
                low: before.low.min(after.close),
                ..before
            },
            _ => Kline {
                close_time: before.close_time,
                ..after
            },
        };
    }

    fn open_next(&mut self) {
        let last = self.bars.last().unwrap().clone();
        let mut open = self.open_after(last.open_time);
        if self.dice.one_in(12) {
            open = self.open_after(open);
        }
        let bar = self.bar(open, last.close);
        self.now = self.now.max(open + 1);
        self.bars.push(bar);
    }

    /// The next thing that happens to the chart.
    pub(super) fn step(&mut self, world: &Mutex<World>) {
        let count = self.bars.len();
        let length = self.market.timeframe.nominal_ms();
        match self.dice.below(24) {
            // A price on the forming bar.
            0..=6 => {
                self.now += (self.dice.unit() * 0.2 * length as f64) as i64;
                self.correct(count - 1);
            }
            // Its clock closes on the values it has.
            7..=10 => self.now = self.now.max(self.bars[count - 1].close_time + 1),
            // The next bar opens, with the final values of the last or before them.
            11..=14 => {
                if self.dice.one_in(2) {
                    self.correct(count - 1);
                }
                self.open_next();
            }
            // Final values come late, for one bar or several.
            15..=17 => {
                for _ in 0..=self.dice.below(3) {
                    let back = self.dice.below(5);
                    self.correct(self.bars.len() - 1 - back);
                }
            }
            18 => {
                for _ in 0..=self.dice.below(6) {
                    self.open_next();
                }
            }
            // A reconnect: the newest bars come again, some of them different or missing.
            19 => {
                let back = 2 + self.dice.below(10);
                if self.dice.one_in(2) {
                    self.bars.truncate(count - 1 - self.dice.below(3));
                } else {
                    self.correct(count - back);
                }
                self.now += (self.dice.unit() * 3.0 * length as f64) as i64;
            }
            // Older history is paged in, or the window cut.
            20 => {
                if self.dice.one_in(2) {
                    for _ in 0..5 {
                        let open = self.open_before(self.bars[0].open_time);
                        let near = self.bars[0].open;
                        let bar = self.bar(open, near);
                        self.bars.insert(0, bar);
                    }
                } else {
                    self.bars.drain(..2);
                }
            }
            21 => {
                let mut world = world.lock().unwrap();
                match self.dice.below(7) {
                    0 => world.fails = !world.fails,
                    1 => world.edition += 1,
                    3 => world.stutters += 1,
                    2 => {
                        world.age = [None, Some(0), Some(5_000), Some(90_000)][self.dice.below(4)]
                            .map(Duration::from_millis);
                    }
                    _ => world.fails = false,
                }
            }
            22 => match self.dice.below(6) {
                0 => {
                    for index in 0..count {
                        self.correct(index);
                    }
                }
                1 => {
                    let left = self.bars[self.dice.below(count)].open_time;
                    self.view = Some((left, self.bars[count - 1].open_time));
                }
                // The computer slept.
                _ => self.now += 20 * 60_000,
            },
            _ => {}
        }
        if self.market.constructed && self.dice.one_in(4) {
            // Bars built from the forming candle are taken back.
            let count = self.bars.len();
            self.bars.truncate(count - self.dice.below(3));
        }
        world.lock().unwrap().now = self.now;
    }
}

/// Scripts run on one random feed, each with a provider of its own on the same world.
pub(super) struct Rig {
    pub(super) feed: Feed,
    pub(super) world: Arc<Mutex<World>>,
    symbol: SymbolInfo,
    /// Whether a source that gave nothing is asked again by the next bar, also within a load.
    asks_at_once: bool,
}

/// What a controller's provider was asked, in order.
pub(super) type Asked = Arc<Mutex<Vec<String>>>;

impl Rig {
    pub(super) fn new(seed: u64) -> Self {
        let market = market(seed);
        let feed = Feed::new(seed, market, 30 + (seed % 3) as usize * 25);
        let mut symbol = SymbolInfo {
            ticker: "TEST".to_owned(),
            // On extended hours the ticker says so, and a request for its days is another symbol's.
            ticker_id: if seed.is_multiple_of(2) {
                "IBKR:TEST".to_owned()
            } else {
                local_charts_bars::session_choice::encode(
                    "IBKR:TEST",
                    local_charts_market_core::market::session::SessionMode::Hours24,
                )
            },
            kind: "stock".to_owned(),
            grid: market.grid,
            min_tick: (!seed.is_multiple_of(3)).then_some(0.01),
            ..SymbolInfo::default()
        };
        if market.constructed {
            symbol.chart = ChartKind::Renko;
        }
        let world = Arc::new(Mutex::new(World {
            grid: market.grid,
            now: feed.now,
            edition: 0,
            slides: seed.is_multiple_of(5),
            fails: false,
            stutters: usize::from(seed % 4 == 1),
            age: [None, Some(0), Some(5_000), Some(90_000)][seed as usize / 2 % 4]
                .map(Duration::from_millis),
        }));
        Self {
            feed,
            world,
            symbol,
            asks_at_once: seed % 4 == 1,
        }
    }

    pub(super) fn controller(&self, name: &str, source: &str) -> (ExecutionController, Asked) {
        let asked = Asked::default();
        let provider = Provider {
            world: Arc::clone(&self.world),
            asked: Arc::clone(&asked),
            stuttered: Mutex::default(),
        };
        let controller = ExecutionController::new(
            source,
            HashMap::new(),
            self.symbol.clone(),
            None,
            limits(),
            &OneLibrary,
            Some(Box::new(provider)),
            None,
        )
        .unwrap_or_else(|error| panic!("{name}: {error:?}"))
        .with_logs();
        let Market {
            timeframe,
            constructed,
            ..
        } = self.feed.market;
        let mut controller = if constructed {
            controller.with_bar_seconds(timeframe.nominal_ms() as f64 / 1_000.0)
        } else {
            controller.with_timeframe(timeframe)
        };
        controller.session_mut().seed_random(42);
        if self.asks_at_once {
            controller.retry_requests_at_once();
        }
        (controller, asked)
    }

    /// The next thing that happens to the chart.
    pub(super) fn step(&mut self) {
        self.feed.step(&self.world);
    }
}

/// What was asked since the last call, whatever the order.
pub(super) fn taken(asked: &Asked) -> Vec<String> {
    let mut asked = std::mem::take(&mut *asked.lock().unwrap());
    asked.sort();
    asked
}

/// `controller` as the chart's worker runs it.
pub(super) fn as_on_a_chart(controller: ExecutionController) -> ExecutionController {
    controller.with_recent_bars_kept()
}

/// Every part of an update, floats written so that two print alike only when they are the same.
pub(super) fn told(controller: &mut ExecutionController, feed: &Feed) -> (String, bool) {
    let update = controller.update(&feed.bars, feed.view, feed.now);
    let rebuilt = update.rebuilt;
    // An alert's message context carries the machine's clock.
    let mut told = String::new();
    for (index, part) in format!("{update:?}").split("now_ms: ").enumerate() {
        told.push_str(if index > 0 {
            part.trim_start_matches(|digit: char| digit.is_ascii_digit())
        } else {
            part
        });
    }
    (told, rebuilt)
}

pub(super) fn market(seed: u64) -> Market {
    let mut dice = Dice(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) ^ 0x5DEE_CE66);
    dice.unit();
    // Wednesday 2026-12-16 11:00 New York.
    const NOON: i64 = 1_797_436_800_000;
    const HOUR: i64 = 3_600_000;
    // Mid-session; just before 20:00, where a 24 hour chart changes venue and day; just before the
    // 13:00 close of the half day of 2026-12-24; before the weekend; before the month ends.
    let places = [
        NOON,
        NOON + 9 * HOUR - 300_000,
        NOON + 8 * 24 * HOUR + 2 * HOUR - 600_000,
        NOON + 2 * 24 * HOUR + 5 * HOUR - 600_000,
        NOON + 15 * 24 * HOUR + 9 * HOUR - 900_000,
    ];
    let timeframe = [
        Timeframe::MINUTE_1,
        Timeframe::MINUTE_15,
        Timeframe::HOUR_1,
        Timeframe::DAY_1,
    ][dice.below(4)];
    let grid = [
        Grid::Us24h,
        Grid::UsEquities,
        Grid::Utc,
        Grid::UsExtended,
        Grid::UsExtendedDays,
    ][dice.below(5)];
    Market {
        grid,
        timeframe,
        start: grid.bucket_start_ms(timeframe, places[dice.below(5)]),
        constructed: dice.one_in(10),
        no_volume: dice.one_in(10),
    }
}

pub(super) fn read_all(directory: &str) -> Vec<(String, String)> {
    let directory = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../..")
        .join(directory);
    let mut scripts: Vec<_> = std::fs::read_dir(&directory)
        .expect("scripts")
        .map(|entry| entry.expect("entry").path())
        .filter(|path| {
            path.extension()
                .is_some_and(|extension| extension == "pine")
        })
        .map(|path| {
            let name = path
                .file_stem()
                .expect("name")
                .to_string_lossy()
                .into_owned();
            (name, std::fs::read_to_string(&path).expect("script"))
        })
        .collect();
    scripts.sort();
    scripts
}

pub(super) fn desk() -> Vec<(String, String)> {
    let mut scripts = read_all("src/model/chart/ib_desk");
    let averages = scripts
        .iter()
        .position(|(name, _)| name == "averages")
        .expect("averages");
    let (_, averages) = scripts.remove(averages);
    for period in ["D", "W", "M"] {
        scripts.push((format!("sma {period}"), averages.replace("PERIOD", period)));
    }
    scripts
}

pub(super) fn shipped() -> Vec<(String, String)> {
    let mut scripts = desk();
    for directory in [
        "src/model/pine/bundled",
        "src/model/study_templates",
        "src/pine_studio/library/demos",
    ] {
        scripts.extend(read_all(directory));
    }
    scripts
}

/// One script for each thing a bar can leave behind or read besides its values.
pub(super) const KINDS: &[(&str, &str)] = &[
    ("varip", "indicator(\"T\")
type Seen
    varip int ticks = 0
    int bars = 0
varip int ticks = 0
varip list = array.new<float>()
var seen = Seen.new()
ticks += 1
seen.ticks += 1
seen.bars += 1
array.push(list, close)
if array.size(list) > 9
    array.shift(list)
plot(ticks)
plot(seen.ticks * 1000 + seen.bars)
plot(array.sum(list))"),
    ("barstate", "indicator(\"T\")
var int history = 0
var int live = 0
if barstate.ishistory
    history += 1
if barstate.isrealtime and barstate.isconfirmed
    live += 1
plot(history)
plot(live)
plot(barstate.islast ? 1 : barstate.islastconfirmedhistory ? 2 : barstate.isnew ? 3 : 4)
plot(barstate.isfirst ? close : na)"),
    ("alerts", "indicator(\"T\")
if close > open
    alert(\"up \" + str.tostring(close), alert.freq_once_per_bar)
alert(\"any\", alert.freq_all)
alert(\"closed \" + str.tostring(volume), alert.freq_once_per_bar_close)
alertcondition(close < open, \"down\", \"{{close}} {{volume}}\")
plot(close)"),
    ("logs", "indicator(\"T\")
if bar_index % 3 == 0
    log.info(\"{0} at {1}\", bar_index, close)
if barstate.isrealtime
    log.warning(\"tick\")
plot(close)"),
    ("log of the last bar", "indicator(\"T\")
if barstate.islast
    log.info(\"last {0}\", close)
plot(close)"),
    ("strategy", "strategy(\"T\", overlay = true, pyramiding = 2, commission_value = 0.1)
fast = ta.ema(close, 3)
slow = ta.ema(close, 8)
if ta.crossover(fast, slow)
    strategy.entry(\"L\", strategy.long)
if ta.crossunder(fast, slow)
    strategy.entry(\"S\", strategy.short)
strategy.exit(\"X\", \"L\", stop = close * 0.98, limit = close * 1.03)
plot(strategy.equity)
plot(strategy.position_size[1])
plot(strategy.closedtrades)"),
    ("strategy on every tick", "strategy(\"T\", calc_on_every_tick = true, process_orders_on_close = true, default_qty_type = strategy.percent_of_equity, default_qty_value = 50)
strategy.risk.max_intraday_filled_orders(20)
var fills = array.new<float>()
if close > open
    strategy.entry(\"L\", strategy.long)
else
    strategy.close_all()
if strategy.closedtrades > array.size(fills)
    array.push(fills, strategy.closedtrades.profit(strategy.closedtrades - 1))
plot(array.sum(fills))
plot(strategy.netprofit + strategy.openprofit)"),
    ("collections", "indicator(\"T\")
type Level
    float price
    array<float> samples
    int age = 0
var levels = array.new<Level>()
var counts = map.new<int, float>()
var grid = matrix.new<float>(3, 3, 0.0)
var window = array.from(1.0, 2.0, 3.0, 4.0)
part = array.slice(window, 1, 3)
fresh = array.new<float>(50, close)
if close > open
    array.push(levels, Level.new(close, array.from(open, high)))
for level in levels
    level.age += 1
    array.push(level.samples, low)
if array.size(levels) > 6
    array.shift(levels)
map.put(counts, bar_index % 11, volume)
matrix.set(grid, bar_index % 3, bar_index % 2, close)
array.set(window, bar_index % 4, high)
old = array.size(levels) > 0 ? array.get(levels, 0) : na
plot(na(old) ? na : old.price + old.age + array.sum(old.samples))
plot(array.sum(map.values(counts)) + matrix.avg(grid) + array.sum(part) + (bar_index > 1 ? array.sum(fresh[2]) : 0))"),
    ("grows with the chart", "indicator(\"T\")
var all = array.new<float>()
array.push(all, close)
array.sort(all)
plot(array.median(all))
plot(array.get(all, 0))"),
    ("drawings", "indicator(\"T\", overlay = true, max_lines_count = 20, max_labels_count = 10, max_boxes_count = 5)
var line last = na
if close > high[1]
    last := line.new(bar_index[1], low[1], bar_index, high, color = color.red)
    label.new(bar_index, high, str.tostring(close))
if not na(last)
    line.set_xy2(last, bar_index, close)
if bar_index % 7 == 0
    box.new(bar_index - 3, high, bar_index, low)
    polyline.new(array.from(chart.point.now(high), chart.point.now(low)))
if bar_index % 9 == 0 and array.size(label.all) > 0
    label.delete(array.get(label.all, 0))
var t = table.new(position.top_right, 2, 2)
table.cell(t, bar_index % 2, 0, str.tostring(volume))
if barstate.islast
    label.new(last_bar_index, close, \"now\")
p = plot(close)
q = plot(open)
fill(p, q, color = close > open ? color.green : na)
plotshape(close > open, text = \"u\", offset = -1)
plotcandle(open, high, low, close)
bgcolor(close > open ? color.green : na)"),
    ("requests", "indicator(\"T\")
f() =>
    var float total = 0
    total += close
    [total, ta.sma(close, 5)]
[total, average] = request.security(syminfo.tickerid, \"D\", f())
[week, rank] = request.security(syminfo.tickerid, \"W\", [ta.ema(close, 3), ta.highest(high, 4)])
month = request.security(syminfo.tickerid, \"M\", close[1] + ta.cum(volume))
other = request.security(\"IBKR:OTHER\", \"D\", ta.rsi(close, 5), gaps = barmerge.gaps_on)
hidden = request.security(syminfo.tickerid, \"D\", close[barstate.isrealtime ? 1 : 0])[barstate.isrealtime ? 0 : 1]
list = request.security(syminfo.tickerid, \"D\", array.from(open, close))
sometimes = close > open ? request.security(syminfo.tickerid, \"W\", ta.cum(close)) : 0
plot(total)
plot(average)
plot(week + rank)
plot(month)
plot(other)
plot(hidden)
plot(na(list) ? na : array.sum(list))
plot(sometimes)"),
    ("requests that may miss", "indicator(\"T\")
plot(request.security(\"IBKR:OTHER\", \"D\", close, ignore_invalid_symbol = true))"),
    ("a request that looks ahead", "indicator(\"T\")
plot(request.security(syminfo.tickerid, \"D\", close[1], lookahead = barmerge.lookahead_on))"),
    ("a request that knows its last candle", "indicator(\"T\")
plot(request.security(syminfo.tickerid, \"D\", barstate.islast ? 1 : barstate.islastconfirmedhistory ? 2 : 3))"),
    ("a request of a few candles", "indicator(\"T\")
plot(request.security(syminfo.tickerid, \"D\", ta.cum(close), calc_bars_count = 3))"),
    ("the period the chart opens inside", "indicator(\"T\")
[o, h, l, c, v] = request.security(syminfo.tickerid, \"W\", [open, high, low, close, volume])
[o1, v1] = request.security(syminfo.tickerid, \"D\", [open[1], volume[1]])
late = bar_index > 20 ? request.security(syminfo.tickerid, \"M\", volume + open) : na
plot(o + h + l + c)
plot(v)
plot(o1 + v1)
plot(late)"),
    ("the same, looking ahead", "indicator(\"T\")
[o, c, v] = request.security(syminfo.tickerid, \"W\", [open, close, volume], lookahead = barmerge.lookahead_on)
plot(o + c)
plot(v)"),
    ("a series read late", "indicator(\"T\")
var kept = 0.0
kept := close * 2
back = barstate.isrealtime ? 2 : 1
plot(kept[back] + high[back + 1])
plot(close > open ? request.security(syminfo.tickerid, \"D\", kept + close) : na)"),
    ("nested requests", "indicator(\"T\")
plot(request.security(syminfo.tickerid, \"D\", request.security(syminfo.tickerid, \"W\", ta.cum(close)) + close))"),
    ("intrabars", "indicator(\"T\")
inside = request.security_lower_tf(syminfo.tickerid, timeframe.isintraday ? \"1\" : \"240\", close)
plot(array.size(inside) > 0 ? array.sum(inside) : na)"),
    ("the end of the chart", "indicator(\"T\")
plot(last_bar_index - bar_index)
plot(last_bar_time)"),
    ("the end of the chart on its last bar", "indicator(\"T\")
plot(barstate.islast ? last_bar_index : close)"),
    ("the clock", "indicator(\"T\")
plot(timenow > time ? 1 : 0)"),
    ("the view", "indicator(\"T\")
plot(time >= chart.left_visible_bar_time ? close : na)"),
    ("random", "indicator(\"T\")
var float walk = 0
walk += math.random()
plot(walk)
plot(math.random(0, 10, 7))
plot(request.security(syminfo.tickerid, \"D\", math.random(0, 1, 3) + ta.cum(math.random())))"),
    ("price step", "indicator(\"T\")
plot(syminfo.mintick)
plot(math.round_to_mintick(close * 1.001))
plot(ta.cum(syminfo.mintick))"),
    ("every kind of average", "indicator(\"T\")
[plus, minus, adx] = ta.dmi(3, 3)
[mid, up, low1] = ta.bb(close, 5, 2)
[trend, side] = ta.supertrend(2, 4)
plot(ta.sar(0.02, 0.02, 0.2) + nz(adx) + ta.obv + ta.vwap + ta.hma(close, 9))
plot(ta.vwma(close, 5) + ta.wma(close, 4) + ta.rma(close, 6) + ta.atr(4) + up - low1 + trend * side)
plot(ta.valuewhen(close > open, high, 1) + ta.barssince(close > open) + ta.pivothigh(2, 2))
plot(ta.percentrank(close, 10) + ta.correlation(close, volume, 6) + ta.linreg(close, 7, 0))
plot(ta.pivot_point_levels(\"Traditional\", timeframe.change(\"D\")).get(0))
plot(close > open ? ta.sma(close, 3) : na)"),
    ("once and loops", "indicator(\"T\")
var first = for i = 0 to 3
    if close[i] > open[i]
        break
    i
once
    label.new(bar_index, close, \"once\")
g(x) =>
    var float held = 0
    held := math.max(held * 0.9, x)
    held + nz(held[1])
plot(first)
plot(g(close) + g(open))"),
    ("a failure", "indicator(\"T\")
if barstate.isrealtime and volume > 900
    runtime.error(\"too much\")
plot(ta.cum(close))"),
    ("a failure on history", "indicator(\"T\")
if volume > 990 and barstate.ishistory
    runtime.error(\"too much\")
plot(ta.cum(close))"),
];

/// Every script of the comparison: the kinds, then the shipped ones.
pub(super) fn kinds() -> Vec<(String, String)> {
    KINDS
        .iter()
        .map(|(name, source)| ((*name).to_owned(), format!("//@version=6\n{source}\n")))
        .collect()
}

/// The first `count` scripts written at random.
pub(super) fn random_scripts(count: u64) -> Vec<(String, String)> {
    (0..count)
        .map(|seed| (format!("random {seed}"), generated(seed)))
        .collect()
}

pub(super) fn from_env(name: &str, default: u64) -> u64 {
    std::env::var(name)
        .ok()
        .and_then(|value| value.parse().ok())
        .unwrap_or(default)
}

/// One line per script to compare two builds by: a hash of every update of `FEED_SEEDS` feeds from
/// `FEED_FIRST` on (outputs, alerts, errors, logs, whether it was a replay) and all that was asked.
/// `FEED_ONLY` picks the scripts whose name holds it, `FEED_SCRIPTS` sets how many random ones run.
#[test]
#[ignore = "prints what two builds are compared by"]
fn what_a_chart_left_open_gives() {
    let (first, count) = (from_env("FEED_FIRST", 0), from_env("FEED_SEEDS", 20));
    let only = std::env::var("FEED_ONLY").unwrap_or_default();
    let written = random_scripts(from_env("FEED_SCRIPTS", 100));
    for (name, source) in kinds().into_iter().chain(shipped()).chain(written) {
        if !name.contains(&only) {
            continue;
        }
        let mut hash = DefaultHasher::new();
        let (mut updates, mut replays, mut alerts) = (0, 0, 0);
        for seed in first..first + count {
            let mut rig = Rig::new(seed);
            let (controller, asked) = rig.controller(&name, &source);
            let mut controller = as_on_a_chart(controller);
            for step in 0..40 {
                if step > 0 {
                    rig.step();
                }
                let (told, rebuilt) = told(&mut controller, &rig.feed);
                (seed, step, &told, rebuilt, taken(&asked)).hash(&mut hash);
                updates += 1;
                replays += usize::from(rebuilt);
                alerts += told.matches("AlertEvent").count();
            }
        }
        println!(
            "DIGEST {name:<38} {:016x} updates={updates} replays={replays} alerts={alerts}",
            hash.finish()
        );
    }
}
