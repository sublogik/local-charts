# Resource use

[Chart loading and other timing results](performance-results.md) include the Gateway tests, the eight measured runtime changes and commands to repeat them.

When a session reopens, only visible chart tabs request their history. Hidden tabs retain their symbols and settings and load history on first use. Tab headings can still request shared quotes, and alerts have separate workers. Exiting saves the session on this PC.

## Check the desktop app

Open **F1 → Diagnostics** to see CPU and memory for this copy of Local Charts. The first CPU percentage needs a second sample. Peak RAM and private memory appear alongside current usage. Leaving Diagnostics stops the sampler. Each sample uses the current process directly.

- **CPU** is the share of total processor time during the sample.
- **RAM** is the current working set, including resident pages shared with other processes.
- **Private memory** counts private committed pages, including pages outside the working set. Adding these numbers together would double count memory.

From PowerShell at the root of a source checkout, run `.\Measure-LocalCharts.ps1 -IncludeGateway -Seconds 5` for one sample with the help window closed. Omit `-IncludeGateway` to measure only the chart process. It does not change process settings or launch a background monitor.

## Opening an IBKR chart

Weekly and monthly stock charts can display the newest candles after a single daily history page while older candles load. The built-in daily, weekly and monthly SMA studies warm up from daily prices, including on the weekly chart where one week may cross two months. The chart and studies share matching regular-session pages. The overnight and extended intraday feeds keep their own session boundaries.

Studies that use the chart's candles have two workers of their own. A job that needs more history starts while fewer than four calculate, and any that wait for Gateway make room for others. Those whose answers arrive together go on together, so for a moment more than four can calculate. Matching data requests share a response before each chart applies its own time bounds. This lets a local EMA appear while a longer moving average waits for prices, and keeps future bars out of replay.

Requests go out in order: first the candles of the charts on screen, then their studies, then older candles. Opening ten charts used to take 20 seconds or more for the studies, mostly because Local Charts spaced its own requests far below what IBKR allows and asked for the same days several times. Recently listed stocks can add to that, since IBKR may take many seconds to answer for their first years. See [the limits and what is kept to](interactive-brokers.md#the-programs-limits-kept-by-the-gateway-not-the-venue).

Up to 128 recent daily history pages are retained, with at most 262,144 bars (16 MB) in all. Each page can hold up to 8,192 bars. The app can reuse a current page for 30 seconds and an older one for three minutes. Changing the Gateway connection clears these entries. A single historical request has a 15-second reply timeout. A read of the overnight venue has 45 seconds. A larger chart can take longer while waiting for several pages, local pacing or the provider. A short or unavailable history can leave a longer average blank.

## Read Gateway activity

Open **F1 → Interactive Brokers → Gateway activity** or go straight to **Diagnostics**. These numbers describe the chart adapter in this process since launch. The adapter never inspects other clients or the account's billing settings.

| Counter | What it measures |
| --- | --- |
| Bar streams | Active chart subscriptions and total opened. Matching requests can share an existing stream. A 24-hour chart may combine more than one market session. |
| Quote streams | Currently active streaming quotes and their peak. This excludes the separate count for bar streams. |
| Stream reuses | Requests handled by an existing chart subscription. |
| History requests | Pages requested from Gateway. Long moving averages can require several pages. A local cache hit adds no page. |
| Quote requests | Short streaming requests for prices, including option marks. |
| Stock screener and symbol lookups | Scanner requests and symbol searches. A scan may need additional history to calculate its filters. |
| Connections opened | Successful connections from the adapter. A new connection may indicate a reconnect or a change of Gateway port. |
| Requests held back | Calls skipped while a limit notice has paused that kind of work: 15 seconds for history, longer if it is refused again. |
| Refusals | Gateway refusals observed here and the last code, when available. |

Local Charts keeps up to 40 chart streams. Unused streams expire after 45 seconds and release their in-memory bars. A matching chart can reuse a stream during that interval. For option marks, the adapter checks one contract first and reads the rest in groups of at most eight. A line or permissions refusal stops the batch. Certain rate or line refusals temporarily pause affected calls. These safeguards do not increase account entitlements. See [IBKR market data lines](https://www.interactivebrokers.com/docs/market-data/market-data-lines).

**Gateway is a separate, shared process.** Its memory includes its own runtime, login, caches and all other clients. The counters above are different from account-wide market data lines. A change in Gateway memory alone cannot be attributed to Local Charts. No Java heap settings are changed.

## Compare the same workload

1. Use the same account, symbols, session, intervals, history depth, indicators and window size. Leave other Gateway clients in the same state.
2. Let the first history load finish and record a baseline. Compare one chart with duplicates of the same feed and interval, then compare distinct intervals or symbols. Note active streams, reuses and history requests separately.
3. Close the duplicate charts. Wait a minute and inspect active streams again. Some charts can still need the same bars for their indicators.
4. Compare a quiet chart, a pan or zoom, and a busy market separately. A minimized app, an active replay and a running scanner have very different workloads.

The desktop renderer, market adapters, indicator engine and workspace are native Rust. The renderer uses egui with a GPU backend. Chart data is stored locally through SQLite. There is no browser runtime required for the charts. The Windows installer and development scripts run separately from the application.
