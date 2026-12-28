//! Local files never enter the Gateway queue. Daily history streams one group
//! at a time so a market-wide file does not require a market-wide price cache.
use super::{
    Candidate, DAY, Extended, Filters, Kline, Metric, Metrics, Notify, Pending, Preset, Progress,
    Row, work_queue,
};
use crate::model::screener::snapshot::{Table, iso_day, missing, numeric};
use crate::service::system::file_dialog;
use local_charts_market_core::screener::Cap;
use std::collections::HashSet;
use std::io::Read;
use std::path::PathBuf;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};

const TICKERS: usize = 50_000;
const CELLS: usize = 2_000_000;
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    Read,
    Shape,
    Daily,
    Date,
    Limit,
    NoCap,
    Unsupported,
    Invalid,
}
pub enum Loaded {
    Snapshot(Table),
    Daily(PathBuf, Result<Progress, Problem>),
}
type Answer = Result<Option<Loaded>, Problem>;
pub struct Job {
    pending: Pending<Answer>,
    stopped: Arc<AtomicBool>,
}
impl Drop for Job {
    fn drop(&mut self) {
        self.stopped.store(true, Ordering::Relaxed)
    }
}
impl Job {
    pub fn poll(&mut self) -> Option<Answer> {
        self.pending.poll_or(|| Err(Problem::Read))
    }
}
pub fn start(
    prompt: &'static str,
    previous: Option<PathBuf>,
    daily: Option<(Preset, Filters)>,
    notify: Notify,
) -> Job {
    let stopped = Arc::new(AtomicBool::new(false));
    let cancel = stopped.clone();
    let pending = work_queue::SNAPSHOTS.start(Some(notify), move || {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let path = if let Some(path) = previous {
            path
        } else {
            let Some(file) = file_dialog::choose_csv(prompt).map_err(|_| Problem::Read)? else {
                return Ok(None);
            };
            file
        };
        if let Some((preset, filters)) = daily {
            let result = (|| {
                let file = std::fs::File::open(&path).map_err(|_| Problem::Read)?;
                let mut history = History::new(preset, filters)?;
                read(file, &cancel, |row| history.push(row))?;
                history.finish()
            })();
            Ok(Some(Loaded::Daily(path, result)))
        } else {
            let file = std::fs::File::open(&path).map_err(|_| Problem::Read)?;
            snapshot(file, &cancel).map(Loaded::Snapshot).map(Some)
        }
    });
    Job { stopped, pending }
}
fn read(
    mut file: impl Read,
    stop: &AtomicBool,
    mut accept: impl FnMut(Vec<String>) -> Result<(), Problem>,
) -> Result<(), Problem> {
    let mut reader = local_charts_data::csv::Rows::new(b',');
    let mut buffer = vec![0; 64 * 1024];
    let mut state = Ok(());
    let mut first = true;
    loop {
        if stop.load(Ordering::Relaxed) {
            return Err(Problem::Read);
        }
        let n = file.read(&mut buffer).map_err(|_| Problem::Read)?;
        let mut row = |values| {
            if state.is_ok() {
                state = accept(values)
            }
        };
        if n == 0 {
            reader.finish(&mut row).map_err(|_| Problem::Shape)?;
            return state;
        }
        let mut bytes = &buffer[..n];
        if first {
            bytes = bytes.strip_prefix(b"\xef\xbb\xbf").unwrap_or(bytes);
            first = false
        }
        reader.push(bytes, &mut row).map_err(|_| Problem::Shape)?;
        state?;
    }
}
fn headers(row: &[String]) -> Result<Vec<String>, Problem> {
    let mut seen = HashSet::new();
    row.iter()
        .map(|s| {
            let s = s.trim().trim_start_matches('\u{feff}').trim();
            if s.is_empty()
                || s.len() > 240
                || s.chars().any(char::is_control)
                || !seen.insert(s.to_lowercase())
            {
                Err(Problem::Shape)
            } else {
                Ok(s.to_owned())
            }
        })
        .collect()
}
fn field(cols: &[String], names: &[&str]) -> Option<usize> {
    names
        .iter()
        .find_map(|name| cols.iter().position(|s| s.eq_ignore_ascii_case(name)))
}
fn symbol(cols: &[String]) -> Result<usize, Problem> {
    field(cols, &["symbol", "ticker", "symbol name", "code"]).ok_or(Problem::Shape)
}
fn snapshot(file: impl Read, stop: &AtomicBool) -> Result<Table, Problem> {
    let mut table = None::<Table>;
    let mut symbol_col = 0;
    let mut bytes = 0usize;
    read(file, stop, |mut row| {
        let Some(table) = &mut table else {
            let mut cols = headers(&row)?;
            symbol_col = symbol(&cols)?;
            cols.swap(0, symbol_col);
            table = Some(Table::new(cols));
            return Ok(());
        };
        bytes += row.iter().map(String::len).sum::<usize>();
        if row.len() != table.columns.len() {
            return Err(Problem::Shape);
        }
        if table.len() >= TICKERS
            || (table.len() + 1) * row.len() > CELLS
            || bytes > 64 * 1024 * 1024
            || row.iter().any(|v| v.len() > 4096)
        {
            return Err(Problem::Limit);
        }
        row.swap(0, symbol_col);
        let ticker = row[0].trim();
        if ticker.is_empty()
            || ticker.len() > 80
            || ticker.chars().any(|c| c.is_control())
            || ticker.starts_with(['=', '+', '-', '@'])
        {
            return Err(Problem::Shape);
        }
        table.push(row);
        Ok(())
    })?;
    let mut table = table.filter(|v| v.len() > 0).ok_or(Problem::Shape)?;
    table.finish();
    Ok(table)
}

struct Schema {
    length: usize,
    ticker: usize,
    date: usize,
    ohlcv: [usize; 5],
    name: Option<usize>,
    cap: Option<usize>,
}
impl Schema {
    fn from(row: &[String]) -> Result<Self, Problem> {
        let cols = headers(row)?;
        let need = |key| field(&cols, &[key]).ok_or(Problem::Daily);
        Ok(Self {
            length: cols.len(),
            ticker: symbol(&cols)?,
            date: need("date")?,
            ohlcv: [
                need("open")?,
                need("high")?,
                need("low")?,
                need("close")?,
                need("volume")?,
            ],
            name: field(&cols, &["name", "description", "company"]),
            cap: field(
                &cols,
                &[
                    "market_cap",
                    "market cap",
                    "market capitalization",
                    "marketcap",
                ],
            ),
        })
    }
}
struct History {
    preset: Preset,
    filters: Filters,
    schema: Option<Schema>,
    stock: Option<Candidate>,
    bars: Vec<Kline>,
    seen: HashSet<String>,
    results: Progress,
}
impl History {
    fn new(preset: Preset, filters: Filters) -> Result<Self, Problem> {
        if !filters.valid(preset) {
            return Err(Problem::Invalid);
        }
        if filters
            .active(preset)
            .any(|(id, _)| id.extended() || id.financial())
        {
            return Err(Problem::Unsupported);
        }
        Ok(Self {
            preset,
            filters,
            schema: None,
            stock: None,
            bars: Vec::new(),
            seen: HashSet::new(),
            results: Progress::default(),
        })
    }
    fn push(&mut self, row: Vec<String>) -> Result<(), Problem> {
        let Some(cols) = &self.schema else {
            let cols = Schema::from(&row)?;
            if cols.cap.is_none() && self.filters.rule(self.preset, Metric::MarketCap).is_some() {
                return Err(Problem::NoCap);
            }
            self.schema = Some(cols);
            return Ok(());
        };
        if row.len() != cols.length {
            return Err(Problem::Daily);
        }
        let ticker = row[cols.ticker]
            .trim()
            .rsplit(':')
            .next()
            .unwrap_or_default()
            .to_ascii_uppercase();
        if ticker.is_empty()
            || ticker.len() > 12
            || !ticker.as_bytes()[0].is_ascii_alphabetic()
            || !ticker
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'.' | b'-'))
        {
            return Err(Problem::Daily);
        }
        let day = iso_day(row[cols.date].trim()).ok_or(Problem::Date)?;
        let cap = match cols.cap.map(|i| row[i].trim()).filter(|s| !missing(s)) {
            Some(s) => Cap::Millions(numeric(s).filter(|v| *v > 0.).ok_or(Problem::Daily)? / 1e6),
            None => Cap::Unknown,
        };
        let name = cols.name.map(|i| row[i].trim()).unwrap_or_default();
        let [Some(open), Some(high), Some(low), Some(close), Some(volume)] =
            cols.ohlcv.map(|i| numeric(&row[i]))
        else {
            return Err(Problem::Daily);
        };
        if low <= 0.
            || volume < 0.
            || !(low..=high).contains(&open)
            || !(low..=high).contains(&close)
        {
            return Err(Problem::Daily);
        }
        if name.len() > 400 {
            return Err(Problem::Limit);
        }
        if let Some(stock) = self.stock.as_mut().filter(|s| s.ticker == ticker) {
            if cap != Cap::Unknown {
                stock.cap = cap;
            }
            if !name.is_empty() && stock.name != name {
                stock.name = name.to_owned()
            }
        } else {
            self.flush()?;
            if self.seen.len() >= TICKERS {
                return Err(Problem::Limit);
            }
            if !self.seen.insert(ticker.clone()) {
                return Err(Problem::Date);
            }
            self.stock = Some(Candidate {
                ticker,
                name: name.into(),
                cap,
            });
        }
        if self.bars.len() >= 25_000 {
            return Err(Problem::Limit);
        }
        let open_time = day * DAY;
        if self
            .bars
            .last()
            .is_some_and(|prev| prev.open_time >= open_time)
        {
            return Err(Problem::Date);
        }
        self.bars.push(Kline {
            open_time,
            close_time: open_time + DAY - 1,
            open,
            high,
            low,
            close,
            volume,
        });
        Ok(())
    }
    fn flush(&mut self) -> Result<(), Problem> {
        let Some(stock) = self.stock.take() else {
            return Ok(());
        };
        let data =
            Metrics::for_screen(&self.bars, self.preset, &self.filters).ok_or(Problem::Daily)?;
        self.results.checked += 1;
        let daily = self
            .filters
            .price_verdict(self.preset, &data, stock.cap, false);
        let averages = self.filters.average_verdict(self.preset, &data);
        match (daily, averages) {
            (Some(false), _) | (_, Some(false)) => {}
            (Some(true), Some(true)) => self.results.rows.push(Row {
                stock,
                data,
                extended: Extended::default(),
            }),
            // A count is enough for files. Do not retain up to 50,000 excluded symbols.
            _ => self.results.unavailable += 1,
        }
        self.bars.clear();
        Ok(())
    }
    fn finish(mut self) -> Result<Progress, Problem> {
        self.flush()?;
        self.results.total = self.results.checked;
        if self.results.total == 0 {
            return Err(Problem::Daily);
        }
        self.results.stamp = crate::clock::now_ms();
        Ok(self.results)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bom_quoted_fields_and_empty_values_survive_streaming() {
        let input = "\u{feff}Description,Ticker,Beta\r\n\"Energy, Inc\",E,1.1\r\nNew,N,\r\n";
        let tab = snapshot(input.as_bytes(), &AtomicBool::new(false)).unwrap();
        assert_eq!(tab.symbol(0), "E");
        assert_eq!(tab.columns[1].get(0), "Energy, Inc");
        assert_eq!(tab.columns[2].number(1), None);
        for raw in [
            "Price,Name\n$10,A",
            "Symbol,Name\nA,B,C",
            "Ticker,Price\n=1,10",
            "Ticker,Price,price\nX,1,2",
        ] {
            assert_eq!(
                snapshot(raw.as_bytes(), &AtomicBool::new(false)).unwrap_err(),
                Problem::Shape
            );
        }
    }
    #[test]
    fn histories_do_not_share_the_gateway_limit_or_mix_symbols() {
        let mut filters = Preset::Liquid.defaults();
        filters.cap_m = 300.;
        let mut h = History::new(Preset::Liquid, filters).unwrap();
        h.push(
            "symbol,date,open,high,low,close,volume,market_cap"
                .split(',')
                .map(String::from)
                .collect(),
        )
        .unwrap();
        for i in 0..82 {
            for d in 1..=22 {
                let cap = if i == 81 { "1m" } else { "3B" };
                h.push(
                    format!("ABC{i},2026-01-{d:02},30,31,29,30,20M,{cap}")
                        .split(',')
                        .map(String::from)
                        .collect(),
                )
                .unwrap();
            }
        }
        let p = h.finish().unwrap();
        assert_eq!(p.total, 82);
        assert_eq!(p.rows.len(), 81);
        assert!(
            p.rows
                .iter()
                .all(|r| r.data.price == 30. && r.stock.cap == Cap::Millions(3000.))
        );
    }
    #[test]
    fn missing_history_counts_as_unavailable_only_when_it_could_change_the_result() {
        let preset = Preset::Liquid;
        let mut filters = preset.defaults();
        let rule = Metric::MaDistance.suggested(preset);
        assert!(filters.set(preset, Metric::MaDistance, Some(rule)));
        let mut history = History::new(preset, filters).unwrap();
        for row in [
            "symbol,date,open,high,low,close,volume,market_cap",
            "SHORT,2026-06-10,30,31,29,30,20M,3B",
            "CHEAP,2026-06-10,1,1,1,1,20M,3B",
        ] {
            history
                .push(row.split(',').map(String::from).collect())
                .unwrap();
        }
        let progress = history.finish().unwrap();
        assert_eq!(progress.checked, 2);
        assert_eq!(progress.unavailable, 1);
        assert!(progress.rows.is_empty());
    }

    #[test]
    fn trailing_blank_market_cap_rows_preserve_resolved_cap() {
        let mut filters = Preset::Liquid.defaults();
        filters.cap_m = 300.;
        let mut h = History::new(Preset::Liquid, filters).unwrap();
        h.push(
            "symbol,date,open,high,low,close,volume,market_cap"
                .split(',')
                .map(String::from)
                .collect(),
        )
        .unwrap();
        for d in 1..=22 {
            let cap = if d == 1 { "3B" } else { "" };
            h.push(
                format!("AAA,2026-01-{d:02},30,31,29,30,20M,{cap}")
                    .split(',')
                    .map(String::from)
                    .collect(),
            )
            .unwrap();
        }
        let p = h.finish().unwrap();
        assert_eq!(p.rows.len(), 1);
        assert_eq!(p.rows[0].stock.cap, Cap::Millions(3000.));
    }
}
