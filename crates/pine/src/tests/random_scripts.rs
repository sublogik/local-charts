//! Scripts written at random from what Pine reads back, computes and draws, a seed each: whatever
//! two ways of running one come to must be the same.

use std::fmt::Write as _;

use crate::compiler::LibraryResolver;

/// A library whose functions, constant and type read histories of their own.
const LIBRARY: &str = "//@version=6
library(\"Past\")
export type Kept
    float value = 0.0
    float before = 0.0
export momentum(float source, int back) =>
    held = source * 2
    held - nz(held[back])
export flow() => ta.obv - nz(ta.obv[1])
export ranged() => ta.tr + nz(ta.tr[1]) + nz(high[2])
export pack(float source) => Kept.new(source, nz(source[1]))
";

/// Serves the library a generated script imports.
pub(super) struct OneLibrary;

impl LibraryResolver for OneLibrary {
    fn source_for_library(&self, path: &str) -> Option<String> {
        path.contains("Past").then(|| LIBRARY.to_owned())
    }
}

struct Random(u64);

impl Random {
    fn below(&mut self, limit: usize) -> usize {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        (self.0 >> 33) as usize % limit
    }

    fn pick<'a>(&mut self, from: &[&'a str]) -> &'a str {
        from[self.below(from.len())]
    }
}

/// Builtin series that are numbers on every bar or `na`.
const SERIES: [&str; 26] = [
    "open",
    "high",
    "low",
    "close",
    "volume",
    "hl2",
    "hlc3",
    "ohlc4",
    "hlcc4",
    "bar_index",
    "time",
    "time_close",
    "ta.tr",
    "ta.obv",
    "ta.accdist",
    "ta.nvi",
    "ta.pvi",
    "ta.pvt",
    "ta.wad",
    "ta.wvad",
    "ta.iii",
    "ta.vwap",
    "minute",
    "dayofweek",
    "last_bar_index",
    "close",
];

/// How far back, written every way an offset can be. One of them fails on a late bar.
fn offset(random: &mut Random) -> String {
    match random.below(12) {
        0..=4 => random.below(7).to_string(),
        5 => "bar_index % 4".to_owned(),
        6 => "back".to_owned(),
        7 => "bar_index".to_owned(),
        8 => "1.9".to_owned(),
        9 => "nz(ta.barssince(close > open))".to_owned(),
        10 => format!("math.min({}, 5)", random.pick(&["bar_index", "back", "3"])),
        _ => match random.below(12) {
            0 => format!("bar_index == {} ? -1 : 2", 40 + random.below(80)),
            _ => "close > open ? 1 : 3".to_owned(),
        },
    }
}

/// A number made from the first `known` variables.
fn number(random: &mut Random, known: usize, depth: usize) -> String {
    let name = |random: &mut Random| {
        if known > 0 && random.below(3) > 0 {
            format!("v{}", random.below(known))
        } else {
            random.pick(&SERIES).to_owned()
        }
    };
    if depth == 0 {
        return name(random);
    }
    let inner = |random: &mut Random| number(random, known, depth - 1);
    match random.below(22) {
        0..=4 => format!("nz({}[{}])", name(random), offset(random)),
        5 => format!(
            "nz(({} + {})[{}])",
            inner(random),
            name(random),
            offset(random)
        ),
        6 => format!(
            "nz({}({}, {})[{}])",
            random.pick(&[
                "ta.sma",
                "ta.ema",
                "ta.rma",
                "ta.wma",
                "ta.highest",
                "ta.lowest"
            ]),
            inner(random),
            1 + random.below(6),
            offset(random)
        ),
        7 => format!(
            "nz({}({}, {}))",
            random.pick(&[
                "ta.sma",
                "ta.ema",
                "ta.rsi",
                "ta.change",
                "ta.mom",
                "ta.roc",
                "ta.stdev",
                "ta.median",
                "ta.hma",
                "ta.cci",
                "ta.cmo",
                "ta.dev",
                "ta.percentrank",
                "ta.linreg",
                "math.sum",
                "ta.vwma",
                "ta.mfi",
                "ta.variance",
                "ta.range"
            ]),
            inner(random),
            random.pick(&["2", "5", "1 + bar_index % 6", "3"])
        )
        .replace("ta.linreg(", "lin("),
        8 => format!("nz(behind({}))", inner(random)),
        9 => format!("nz(behind({})[{}])", inner(random), offset(random)),
        10 => format!("nz(outer({}))", random.below(5)),
        11 => format!(
            "(ta.crossover({}, {}) ? 1 : 0)",
            inner(random),
            name(random)
        ),
        12 => format!(
            "nz(ta.valuewhen(close > open, {}, {}))",
            inner(random),
            random.below(3)
        ),
        13 => format!(
            "({} > {} ? {} : {})",
            name(random),
            name(random),
            inner(random),
            inner(random)
        ),
        14 => format!(
            "nz(ta.barssince({} > nz({}[1])))",
            name(random),
            name(random)
        ),
        15 => format!(
            "nz(past.momentum({}, {}))",
            inner(random),
            1 + random.below(4)
        ),
        16 => format!("nz({}())", random.pick(&["past.flow", "past.ranged"])),
        17 => format!(
            "({}.before - {0}.value)",
            format!("past.pack({})", name(random))
        ),
        18 => format!("nz(ta.atr({}))", 1 + random.below(5)),
        19 => format!("(session.isfirstbar[{}] ? 1 : 0)", 1 + random.below(3)),
        20 => format!("nz(ta.cum({}))", name(random)),
        _ => format!("({} - {})", inner(random), name(random)),
    }
}

/// A `request.*` of the script's own values, which runs on every bar or on some.
fn request(random: &mut Random, known: usize, index: usize) -> String {
    let expression = number(random, known, 1);
    let ticker = random.pick(&[
        "syminfo.tickerid",
        "\"BINANCE:ETHUSDT\"",
        "syminfo.tickerid",
    ]);
    let extra = random.pick(&[
        "",
        "",
        ", barmerge.gaps_on",
        ", lookahead = barmerge.lookahead_on",
    ]);
    let call = match random.below(4) {
        0 => format!("array.sum(request.security_lower_tf({ticker}, \"1\", {expression}))"),
        1 => format!("request.security({ticker}, \"15\", foreign + {expression}{extra})"),
        _ => format!("request.security({ticker}, \"15\", {expression}{extra})"),
    };
    let gate = random.pick(&["bar_index % 3 == 0", "bar_index > 37", "close > open"]);
    match random.below(3) {
        0 => format!("v{index} = nz({call})\n"),
        1 => format!("v{index} = {gate} ? nz({call}) : 0.0\n"),
        _ => format!("v{index} = 0.0\nif {gate}\n    v{index} := nz({call})\n"),
    }
}

/// A script of some 14 statements that all lead to a plot.
fn written(seed: u64) -> String {
    let random = &mut Random(seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1);
    let strategy = random.below(5) == 0;
    let mut source = String::from("//@version=6\n");
    source += if strategy {
        "strategy(\"G\", overlay = true, pyramiding = 2, max_bars_back = 200)\n"
    } else {
        "indicator(\"G\", overlay = true)\n"
    };
    source += "import user/Past/1 as past
back = input.int(2, \"Back\")
chosen = input.source(hlc3, \"Source\")
float foreign = request.security(\"BINANCE:ETHUSDT\", \"5\", close)
type Point
    float value
    array<float> samples
behind(float source) =>
    held = source + 1
    twice = held * 2
    nz(twice[2]) - nz(held[1])
lin(float source, int length) => ta.linreg(source, length, 0)
outer(int n) =>
    total = 0.0
    for i = 0 to n
        total += nz(close[i]) - nz(open[i + 1])
    total
";
    let count = 6 + random.below(8);
    for index in 0..count {
        let value = number(random, index, 2);
        let line = match random.below(15) {
            0 => format!("var float v{index} = 0.0\nv{index} := nz(v{index}[1]) * 0.5 + {value}\n"),
            1 => format!(
                "v{index} = 0.0\nif bar_index % {} == 0\n    v{index} := {value}\n",
                2 + random.below(3)
            ),
            2 => format!(
                "v{index} = 0.0\nfor i = 0 to {}\n    v{index} += nz({}[i])\n",
                random.below(6),
                if index > 0 {
                    format!("v{}", index - 1)
                } else {
                    "chosen".to_owned()
                }
            ),
            3 | 4 => request(random, index, index),
            5 => format!(
                "p{index} = Point.new({value}, array.from(close, {value}))\nq{index} = p{index}[{}]\nv{index} = na(q{index}) ? 0.0 : q{index}.value + q{index}.samples.sum()\n",
                1 + random.below(4)
            ),
            6 => format!("varip float v{index} = 0.0\nv{index} := {value} + nz(v{index}[1]) / 4\n"),
            7 => format!(
                "b{index} = {value} > close\nv{index} = b{index}[{}] ? 1.0 : 2.0\n",
                offset(random)
            ),
            8 => format!("v{index} = {value}\nmax_bars_back(v{index}, 60)\n"),
            9 => format!(
                "[lo{index}, hi{index}] = [{value}, close[1]]\nv{index} = nz(lo{index}[2]) + nz(hi{index})\n"
            ),
            10 => format!("v{index} = switch\n    close > open => {value}\n    => nz(chosen[1])\n"),
            _ => format!("v{index} = {value}\n"),
        };
        source += &line;
    }
    for index in 0..count {
        let _ = writeln!(source, "plot(v{index}, offset = {})", random.below(3));
    }
    for _ in 0..3 {
        let last = random.below(count);
        source += &match random.below(9) {
            0 => format!(
                "if v{last} > close\n    label.new(time[{}], high, str.tostring(v{last}[1]), xloc = xloc.bar_time)\n",
                random.below(5)
            ),
            1 => "line.new(time, low, time + 1500000, high, xloc.bar_time)\n".to_owned(),
            2 => format!("box.new(bar_index - 3, high, bar_index, nz(v{last}[3]))\n"),
            3 => format!(
                "alertcondition(v{last} > nz(v{last}[2]), \"A\", \"{{{{close}}}} {{{{plot_0}}}}\")\n"
            ),
            4 => format!(
                "if close > nz(close[{}])\n    alert(str.tostring(v{last}), alert.freq_once_per_bar)\n",
                1 + random.below(3)
            ),
            5 => format!(
                "log.info(\"{{0}} {{1}}\", v{last}, nz(v{last}[{}]))\n",
                offset(random)
            ),
            6 => format!("bgcolor(v{last}[1] > close ? color.red : na)\n"),
            7 => format!(
                "if bar_index == {} and not na(v{last})\n    runtime.error(\"stop \" + str.tostring(v{last}[1]))\n",
                60 + random.below(200)
            ),
            _ => format!("plotshape(ta.cross(v{last}, close[1]))\n"),
        };
    }
    if strategy {
        source += "if ta.crossover(close, open[1])\n    strategy.entry(\"L\", strategy.long)\nif strategy.position_size[1] > 0 and close < close[2]\n    strategy.close(\"L\")\nplot(strategy.equity[3] + strategy.closedtrades[1] + nz(strategy.position_avg_price[2]))\n";
    }
    source
}

/// The script of `seed`. Two of three ask for days and weeks and never look at where the chart ends,
/// as most scripts people run: the rest read finer candles, look ahead and log on history too.
pub(super) fn generated(seed: u64) -> String {
    let source = written(seed);
    if seed.is_multiple_of(3) {
        return source;
    }
    source
        .replace("\"5\"", "\"D\"")
        .replace("\"15\"", "\"W\"")
        .replace("last_bar_index", "bar_index")
        .replace("lookahead_on", "lookahead_off")
        .replace(
            "array.sum(request.security_lower_tf(",
            "nz(request.security(",
        )
        .replace(", \"1\", ", ", \"D\", ")
        .replace("log.info(", "if barstate.isrealtime\n    log.info(")
}
