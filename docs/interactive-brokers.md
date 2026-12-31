# Interactive Brokers (Trader Workstation, IB Gateway, IBKR Desktop)

`DataSource::Ibkr` connects to Trader Workstation (TWS) or IB Gateway over its API socket.
The market data connector reads shares, funds, US equity options, futures, indices, currency pairs
and other supported listings. TWS or Gateway handles sign-in. Local Charts keeps **no IBKR key,
token or password** for this connection and sends no orders through it. A second, read-only
connection provides the [account pages](account-pages.md). [IBKR Desktop](#ibkr-desktop)
can supply market data separately using its own access token.

The connection requests `DelayedFrozen`. The quote reader preserves the reported mode, including
real-time, frozen, delayed and delayed frozen. A listing can have history without a current quote.
An open trading session alone does not establish that a price is live.

### International stocks

The symbol picker uses the [Gateway symbol search](https://www.interactivebrokers.com/docs/tws-api/doc/contracts/stock-symbol-search).
Its answers are capped at 16 matches per request. The Gateway adapter spaces requests by one
second and reuses the last query briefly. Refine by ticker, for example 000660 for SK hynix.
For an alternate listing, check the primary exchange and currency. A listing outside the
original US SMART set carries the returned contract ID, exchange and currency through history,
quotes, tabs and cache keys. A matching contract does not guarantee a subscription.

International shares use the broker's regular-session feed. Korea uses Asia/Seoul and the
[KRX regular session](https://global.krx.co.kr/contents/GLB/06/0602/0602010201/GLB0602010201T1.jsp).
The exchange code also selects trading clocks for supported listings in Japan, Hong Kong,
Taiwan, mainland China, Singapore, India, Canada, London and continental Europe. Exchanges
without local clock rules use UTC buckets and the bars supplied by the broker. US extended
and overnight filters remain available for eligible US shares. The picker keeps same-ticker
contracts distinct across charts, watchlists and historical caches. See [listing examples](stock-data-sources.md#find-a-listing).

### Continuous and dated futures

Search a root such as `MES`, `/MES` or `MES1!` on Interactive Brokers. When a continuous series is
available, the family heading opens its chart. Expand the family to choose an individual expiry.
The watchlist uses dated contracts. `MESH7`, `MESH27` and `MESH2027` can identify the March 2027
delivery while listed. A missing month never selects another delivery.

- **Discovery.** `gateway/futures.rs` requests contract details separately for `FUT` (all active
  months) and `CONTFUT` (the continuous series). A dated search needs only `FUT`. The venue comes
  from a known family or an exact broker futures listing with an exchange and currency. A stock
  with a similar ticker cannot supply the exchange. Contract discovery opens no quote streams.
- **Identity and dates.** Keep the type, ticker, venue, currency and contract ID. A continuous and a
  dated result can share the same ID. Sort dated results by expiry when supplied, and match typed
  dates against the delivery month, which can differ from the expiry month. The 16-result stock
  search limit does not truncate the returned contract list. Successful lists are reused for up to
  15 minutes on the same connection and New York calendar day.
- **Historical windows.** [IBKR's continuous futures rules](https://www.interactivebrokers.com/docs/tws-api/contracts/futures)
  require a blank `endDateTime`. Send the root, venue and currency without pinning the current
  front contract's ID. Fetch one window ending now. Earlier views request enough additional history
  to reach the cutoff and trim locally, excluding a candle that was still forming at that cutoff.
  The window is bounded by 50,000 base intervals, the adapter's 365-day intraday duration ceiling
  and the history IBKR provides. A replay date beyond this reach can return no bars.
- **Refreshes** (`gateway::continuous`). A continuous series has no stream, so one window of its
  newest bars is held for each market and length, shared by all who read it. Listings that differ
  only in their last part, the ID of the front contract, are one market here, since that ID is never
  sent, and a page of one contract is only ever replaced whole by one of another. It is read again every 30
  seconds and at each new bar. That read is short: from ten bars before the newest one held. It is
  joined only where every closed bar both hold has the same prices. Otherwise the bars stay, marked
  stale, and the next read takes the whole window, as it does when a session opens, after a lost link
  or when more than six hours behind. A shut market is read every 15 minutes, unless its newest bar
  shows that it trades; only the hours of CME's exchanges and Cboe's are known. An answer may take 45
  seconds, and bars that are still good are served during a longer read. All a reader can ask for is
  held (`MOST`, 50,000 bars; 500 candles of 12 hours are 12,024 of 30 minutes), up to 64 MB for all
  windows. A chart of one hour to a day first draws 150 candles (`ibkr::first_history`), and gets the
  rest after every other chart has its first. That is one request more for a market and length whose
  window is not held yet. An empty chart retry uses the same size through the reload path, so a
  manual refresh still expires the previous request.
- **Rolls.** `DataSource::rolls` names the markets whose whole history a roll restates: continuous
  futures and formulas made with one. The app's candle cache never holds a continuous future. It
  holds a formula made with one, so that the older candles the legs lack in common are asked for once
  and not at each refresh. A refresh asks each leg for the newest it has (`ROLLING_FLOOR`), and the
  formula is read whole again where the candles made of them differ from those held. Whoever keeps candles
  (charts, alerts, compared markets, Pine Studio, `request.security` and a formula's legs) puts new ones
  or an older page to them through `history::agrees` (`refreshed_of`, `prepend_page`), which compares
  the prices where both overlap; where they differ, or every volume does, the series starts again with
  the new answer. A correction further back than the newest 500 candles is seen only when the chart loads that history again, as for every source.
- **When a request goes out** (continuous futures only; the streams of stocks and dated futures keep
  the bars they have and are asked again as `bars::newest` says). `continuous::Asked` holds, for each
  market and length, when the last short and the last whole request went out and how often in a row
  they failed. Everything else is looked at when a reader asks:
  - The same request never goes out twice within 15 seconds, whatever happened. Counts that come to
    the same duration are the same request, a short read as long as the whole window included.
  - A reader of fewer bars than a chart holds refreshes the chart's window, so a failure of that
    window holds for it too.
  - After failures a window waits 15, 30, 60 and then 300 seconds. The wait is 15 seconds if the
    market has opened, the link was away or the chart was reloaded since; 15 minutes while the market
    is shut and the bars held are complete; and 5 minutes after a refusal for a missing permission or
    an unknown symbol, which a reload does not shorten.
  - All windows together send at most 30 requests in any 10 minutes that follow a failure
    (`BUDGET`), those who wait longest first. First loads and the refreshes of windows that are well
    do not count. Nothing else that happens to one market changes when another is asked. So when
    the program refuses all history for minutes while its link is up, charts can stay old for up to
    ten minutes after it answers again; after a lost link or at an open they are back in 20 seconds
    as long as that budget is not spent.
- **Bars that are left over.** Without an answer, without data in it or refused for the pace, the bars
  held answer in its place, and `service::served` tells with them that they are left over and how old
  they are: the chart, and a formula made with it, has a gap from then on (the Stale mark, and no
  alert runs on them) until newer bars come. A reader who wants more bars than are held gets a failure
  that can pass, never "no data", which would be the start of the history. Bars read after the close are complete and not stale
  until the market opens. Any other refusal is an error at once. `request.security` takes no left
  over bars. A script alert that reads such a market runs on with the candles it had, and what it says
  meanwhile is dropped (`SeriesHold::reads_old`). `futures_bench.rs` measures the requests next to
  stocks, and `futures_week.rs` runs a week with two outages.
- **Current prices.** The forming candle of a continuous chart follows the live price of its front
  contract (see *The forming candle follows a live price* below). Its bars and volume come from IBKR
  history, whose cache can reuse an answer for up to 30 seconds within a bar. The countdown runs
  only for a candle in the current interval. Continuous roots do not open `keepUpToDate`
  subscriptions. Click **Continuous** or the session badge → **Show contracts** to see this root's
  expiries. Select a dated contract for paper orders or strategy simulation. Simulation also requires
  known contract terms. Existing paper positions and working orders retain their original size
  until closed or canceled.

## Shape

| Piece | Where |
| --- | --- |
| The source, intervals, market grids and qualified symbols | `crates/market-core` (`source.rs`, `natives/mod.rs`, `ibkr_listing.rs`, `grammar/ibkr.rs`) |
| The port: `Gateway { check, bars, search, prices }` and its typed answers | `crates/market/src/ports/gateway.rs`; `FakeGateway` in `ports::fakes` |
| The venue: candles (paged by `kline_endpoint`), search, quotes, the program's error codes → `ErrorKind` | `crates/market/src/ibkr/` |
| The real client (`ibapi`, blocking, no async runtime), connection, pacing, kept bars | `src/service/wiring/gateway/` |
| IBKR Desktop's client, and the choice between the two | `src/service/wiring/desktop/`, `src/service/wiring/ibkr/` |
| Local `ibkr.connection` settings for the host, port and reserved lines | `service::ibkr`, Settings ▸ Market Data ▸ Interactive Brokers (`ui::settings::ibkr`) |

The market crate has no network: a venue test gives it a `FakeGateway`. Only `service::wiring::gateway`
names `ibapi`.

## What it serves

- **US stocks and ETFs.** SMART supplies regular and extended hours. The 23h view
  includes exchange overnight trading. For 24h, a second request to EARLY on server
  228 (OVERNIGHT on older versions) supplements SMART. Where two bars share a timestamp
  SMART wins, including volume. The overnight venue answers a few requests at a time and can
  take half a minute, so an opening chart draws the day session first
  (`service::ibkr::day_session_first`, `Opening::DaySession`) and is replaced as a whole by the
  complete answer. Until then alerts get no bars from it. Those reads wait up to 45 seconds on
  workers of their own (`submit_for_nights`). Use the New York trading-day grid, skip weekends and
  holidays, and honor early closes. Options stay regular, and so do daily or
  coarser charts unless asked otherwise ([below](#extended-hours-in-daily-candles)).
  The chart's 24h window starts at 20:00 New York time. On eligible shares
  [IBKR EARLY](https://www.interactivebrokers.com/support/faq/content/early-trading-session-455082053)
  operates from 20:00 to 21:00 Monday through Thursday and from 18:00 to 21:00 on
  Sunday. The additional two Sunday hours are outside this standard chart window.
  A quiet venue may have no bars. If the supplemental route rejects the symbol or
  account, the chart offers the 23h SMART session and stops retrying the refused
  request. This choice only affects chart data.
- **Natives** 1m, 5m, 15m, 30m, 1D. Hours, weeks and months fold from half hours and days on the
  session grid. IBKR's own `1 hour`, `1 week` and `1 month` bars are **not** used: how they align with
  `Grid::UsEquities` was not measured.
- **Ids.** The program writes a share class with a space (`BRK B`); the id is `BRK.B` (`wire::ticker`,
  `wire::id`).
- **Days.** The broker supplies a trading date (`YYYYMMDD`). `Stamp::Day` maps it onto that
  contract's session grid. Intraday bars use epoch seconds.
- **Search.** `matching_symbols` supplies candidate listings. Selected `contract_details` requests
  resolve missing names and ETF classification. US SMART symbols retain their original IDs.
  Other listings keep their venue, currency and contract ID.
- **Prices.** The reader deduplicates symbols and opens short market data streams in batches of
  up to eight, with up to three seconds for the initial price. It avoids paid snapshot requests.
  A previous close or a price without a verified trade time cannot trigger a live price alert.
- **Chart levels.** For US stocks, optional bid, ask and previous close levels reuse information
  from the same short quote streams as the watchlist. Showing these levels during the regular
  session can request a quote for a chart that had no watchlist row. Multiple panes of a symbol
  share one request. A missing side stays blank. Crossed sides and frozen or unverified feeds
  supply no live levels. Delayed levels keep a D badge even if only the line is visible.
- **Extended prices.** On regular-hours charts a separate tag requires a timestamped real-time
  trade in the current pre-market, post-market or overnight session. Trades older than one minute
  and quotes carried across session boundaries expire. The Close tick has no date. After today's
  close, a completed regular-session candle from a matching chart must confirm the reference.
  During pre-market the prior session's close can come directly from Gateway. A chart already
  drawing extended bars uses those bars for its price. These features issue no extra history
  requests and do not turn a previous close into a trade.

## Extended hours in daily candles

A chart of days, weeks or months of a US share can include the extended hours: the `RTH` button on
the chart, or the right-click **Trading session** menu, then **Regular + extended**. Off by default,
per chart, saved with the layout (`extended_days`, left out while off, so an old layout opens with it
off). It is apart from the hours chosen for intraday candles, and both are kept.

In the code it is `SessionMode::ExtendedDays` on `Grid::UsExtendedDays`. No other choice of hours turns
into it (`DataSource::session_shown`), so a request has to name it, and it has its own feed, cache
entry and preview.

**What the bars hold** (measured on a real Gateway, 2026-12-28, `AAPL`, `live_tests.rs`: `measure_*`).
A `1 day` TRADES bar with `useRTH=0` is all of the exchanges' trading for its date, 21:00 New York the
evening before to 20:00. Open, high, low, close and volume equal the sum of its half hours:

| Date | Regular O / H / L / C, volume | `useRTH=0` O / H / L / C, volume |
| --- | --- | --- |
| 2026-12-21 | 336.20 / 342.59 / 336.00 / 342.01, 19,869,295 | 338.45 / 342.87 / 334.66 / 342.50, 32,202,151 |
| 2026-12-22 | 345.04 / 345.62 / 340.72 / 341.54, 13,994,471 | 342.45 / 345.89 / 340.72 / 341.01, 24,384,467 |
| 2026-12-23 | 342.53 / 343.11 / 340.38 / 342.43, 10,689,317 | 340.84 / 343.11 / 340.34 / 342.42, 11,011,989 |

- **Overnight.** The exchanges' own night (21:00 to 04:00) is in the bars since 2026-12-07, the first
  date that has one, and cannot be taken out of them. The separate venue (EARLY, 20:00 to 04:00) is
  left out: its daily bars carry the date of the evening, not of the day the night leads into, and its
  volume is not in SMART's.
- **Reach.** Before 2007 the program answers with the regular session's bar and does not say so: on
  `AAPL` almost no day up to 2005 and about half of 2006 differ from it, and every day since 2007 does.
  These charts therefore start on 2007-01-01 (`EXTENDED_DAYS_FROM`), so a chart never changes its
  meaning on the way back.
- **Live.** `keepUpToDate` keeps such a bar current as it does a regular one, and live prices are taken
  from 21:00 to 20:00 (`counts_in_candle`).
- **When a day is over.** A candle is stamped with the UTC midnight of its date, but trades until 20:00
  New York, an hour past the next midnight UTC in winter (17:00 on a half day). Its stamps are therefore
  compared with `Grid::candle_time_ms` of a moment, never with the moment: `market_time_ms` answers "has
  this bar closed?" with it for scripts, strategies, Renko and the like, and MCP, and the countdown and a
  replay beside the chart use it too. A replay shows such a day only once it has ended.
- **Older pages** end at the oldest candle's stamp, 19:00 New York in winter. The day before it still
  comes whole, its last hour included.

**What stays regular.** The previous close level, extended-hours tags, watchlists, paper prices and alerts,
also one made on such a chart. Session statistics refuse these candles. A compared market includes the
extended hours where it can (a US share on Interactive Brokers) and is regular otherwise.

**The day's change** in the status line is counted from the regular close of the session before. The
program sends that close without a date, and after the bell it can already be the new one, so it is
taken only between midnight and the bell of a trading day (`BrokerLevels::dated_previous_close`) and kept
for that day's candle, through the evening and the weekend. A chart opened after the bell, or a day's
first hours from 21:00 to 04:00, shows a dash. So does one whose own candle of the session before never
traded at that close: a split has restated the history since (`regular_close_traded`). A chart of weeks
or months shows the change from the opening
bell on, until the next date begins at 21:00.

**Scripts** run on the chart's candles. `request.security` and `request.security_lower_tf` of the chart's
own ticker (`syminfo.tickerid`, or the same text) for a day or longer read days that hold the extended
hours too, whether they are folded from the chart's bars or fetched: the warm-up before its first bar,
months on a weekly chart, and the candles under Renko or Heikin Ashi (`session_choice::series_name`).
A chart of these days ends, for a request of a day or longer, where its next candle is stamped, not at
20:00 (`Session::chart_end_for`): a replay to a winter Monday would otherwise read Tuesday's.
What reads otherwise:

- A length under a day of the chart's own ticker is the regular session's.
- Another market, or the same share under another name (`NASDAQ:AAPL`, `AAPL`), is regular.
- The provider has none of these days before 2007, so a long average starts there.
- An alert made from the script runs apart from the chart, on regular days.

**Dividend adjustment** exists for the regular session only. While it is on, the chart shows regular
days, the row is greyed out and says why, and the choice comes back when it is turned off.

## Options

Contracts are named by their OCC symbol, as for Yahoo Finance and Alpaca (`DataSource::lists_options`);
to the program that is its local symbol with the root padded to six (`bars::contract`).

- **Chain** (`crates/market/src/ibkr/options.rs`): dates from the program's option parameters
  (standard multiplier 100 only), one date's contracts from `contract_details` (adjusted roots such as
  `AAPL1` are left out). Only the 40 contracts nearest the share's price are marked (bid, ask, last,
  volume, open interest), one short stream each, as the program limits streams; the others list
  their strike alone. No implied volatility is read: the app solves it from bid and ask.
- **Bars.** The program has no end-of-day bars for options, so a contract's natives are 1m to 30m
  and its days fold from half hours. History is asked three times further back than a share's, as a
  thin contract has bars missing. A request is never longer than 365 days (the program wants years
  past that).
- A share class (`BRKB` in a contract's root) does not reopen its chain from a chart.

## Connection

- With no port saved the app tries `127.0.0.1` on **7496** (TWS live), **7497** (TWS paper),
  **4001** (Gateway live) and **4002** (Gateway paper), in that order. One of those ports saved for
  this computer is tried first and then the others, so that switching between TWS and the Gateway, or
  between live and paper, needs no change here. Any other saved host and port are the
  only address tried. The connection is direct (no proxy), as it is a program on the same computer.
- Client ids 4300 to 4309, the first the program does not refuse as in use.
- A failed connection is believed for 4 s, so a picker search without TWS running does not retry at
  every key press. Nothing reaches the person unless they asked for Interactive Brokers: the picker
  reports `NotListening` and `SignedOut` only for a search naming it (`notice::empty_list_failure`);
  a chart says `ErrorKind::NotListening` ("Start Trader Workstation…") or `SignedOut`.
- `ibapi` reconnects a lost connection by itself (twenty attempts, up to 30 s apart) and a request made
  meanwhile waits for that. The gateway therefore drops a connection that is not up
  (`Client::is_connected`) and connects afresh, which answers "not running" at once or finds the
  program again; the wait for a first answer is in 2 s slices that check the link. Without this a
  chart whose program was closed spun for minutes (found with the fake, 2026-12-23). The program's
  calls run on a lane of their own (`work_queue`, as MetaTrader's), so waiting for it never holds
  the general workers other providers' charts use.
- **An unstable link** (`workspace::chart::settled`). What a chart draws follows a settled state.
  With no candles it goes on loading for 20 seconds over failures that can pass, then shows one error
  that stays until candles come or others have lasted as long. What the person has to act on shows at
  once: an unknown symbol, a missing permission, and a program that is not running or not signed in,
  unless its link was up in the last 20 seconds. The Stale, D and other-session marks go once their
  cause has been away for 2 seconds, and later where they soon came back. Stale comes after 2 seconds and takes
  the place of Continuous and Delayed.
  Only words and marks wait: a chart asks again in the frame that sees the link restored, and candles
  and prices are drawn as they come. Alerts read the real state.
- The program asks the person to accept a new API client the first time (unless 127.0.0.1 is a trusted
  IP). Leave **Read-Only API** on.

## The program's limits (kept by the gateway, not the venue)

- **Dividend adjustment** is an optional US equity daily-history request. IBKR's
  [TRADES prices already reflect splits](https://www.interactivebrokers.com/docs/tws-api/doc/md/historical-bars).
  ADJUSTED_LAST includes dividends as well and [requires an empty end time](https://www.interactivebrokers.com/docs/tws-api/sync-doc/historical-market-data).
  The app requests one regular-hours window ending now and slices it locally. This uses
  the existing history budget and a separate cache entry. It opens no new quote stream.
  The adjusted window cannot page beyond what IBKR will supply in one request. A missing
  adjusted price never falls back to a TRADES price or a quote tick.
- **One history queue** (`gateway::pacing`) decides which request goes next, how fast, and how many
  are open. All its figures are choices below what IBKR documents, because other programs share the
  same allowance:

  | | IBKR | Here |
  | --- | --- | --- |
  | Bars of 1 minute and longer | [No fixed limit, a soft slowdown, and a disconnect for "too much"](https://interactivebrokers.github.io/tws-api/historical_limitations.html), with no figure | 12 at once, then 10 a second |
  | Bars of 30 seconds and shorter | 60 in 10 minutes, fewer than 6 for a contract in 2 seconds, no identical request within 15 seconds (same page) | Never asked for (`bars::bar_size` refuses them) |
  | Open history requests | 50 (same page) | 46, of which kept streams take 40 at the most, so 4 are left to other programs. Reserving lines for another app lowers both (36 and 30 at 20 lines, 21 and 15 at 50). |
  | Messages of any kind | [Half the market data lines a second: 50 for the usual 100](https://www.interactivebrokers.com/docs/tws-api/doc/pacing-limitations/introduction), for all programs together | 35 a second here and 12 for the [account pages](account-pages.md)' own connection (`wiring::message_rate`) |
  | One contract | See small bars | 8 in 2 seconds, 5 of them for one interval. The same window waits 450 ms and another page of an interval 100 ms. |

  Before adding a shorter interval, give it the small-bar rules. Checked on December 28, 2026. The
  history page is IBKR's older documentation, which it marks as deprecated. The message page refuses
  automated readers, so its rule was read from a search engine's excerpt: check it in a browser
  before raising a figure.
- **Order.** The newest candles of charts on screen go first, then their studies and nights, then
  older candles, then sparklines and scans (`work_queue::Urgency`, set by the worker a job runs on
  and passed to the threads it starts). Sparklines have three workers of their own, so a long
  watchlist does not hold up older candles before they reach the queue.
  Four sends of the burst and four open requests are only for the first group. A request moves up a
  group for every five seconds it waits, without a right to what is kept for charts. After 30 seconds
  charts leave it the next regular send, so none waits for ever. A daily read that several want is as
  urgent as the most urgent of them.
- **Slowing down.** A pacing refusal (162 with that reason, too many open history requests, or 100)
  stops history for 15 seconds, and 100 stops everything else as long. IBKR
  publishes no recovery time. Fifteen seconds is the longest of its short windows. After that,
  requests go one at a time at the former rate, one every 450 ms. Each 30 seconds without trouble
  makes that a quarter faster, so the full rate and its burst return after three minutes. Another
  refusal before then doubles the pause (two minutes at the most) and the spacing. Three different
  markets in a row that do not answer bring the same slow rate without a pause. Nothing is retried
  by the queue itself. During a pause, charts keep their candles or their preview.
- **Long pages.** A study's daily history is one request for all its days (up to 8,000), and a page of
  older candles holds 5,000 (4,000 in the regular session, where a year of half hours holds little
  more). Weeks and months keep pages of 1,000, which are decades of days. Whole days are asked with
  some to spare, so short pages asked for most days twice. The spare covers half days: a page of
  2,000 or fewer that comes back short reads as the start of the history. A longer page of minutes
  that comes back short is first followed by steps of 2,000 until one of them is short too, because
  some markets trade less than their session. An exchange with a shorter session than New York's is
  asked for more days and keeps pages of 2,000.
- **Pages that fail.** IBKR can take very long over the years before a stock was listed, or never
  answer for them. When the day feed does not answer a page while the connection stays, or refuses it
  for its length, the series is read in steps of 2,000 for the next ten minutes, and a chart then asks
  for 1,000 candles. Nothing else is asked again: a page that failed costs one more request at the
  most (`ibkr::klines` decides it, nobody else).
- **Shared days** (`gateway::daily`). A chart's older days, its studies and the first weekly or monthly
  candles are cut from one read ending now when it reaches far enough. A moment inside a session
  (bar replay) keeps a read of its own, which stops there. Pages of up to 8,192 bars are kept for
  30 seconds, or three minutes for older history, and all of them together never hold more than
  262,144 bars (16 MB). Larger responses still reach the caller. A market is asked for no more once
  two reads that begin at least a year apart came with the same first bar. A failure that can be for
  the length of a read answers only readers that want at least as much, any other answers them all.
  A short read that was made longer for another reader and then not answered is made again at its own
  length.
- During loading, a timeout, pacing or a Gateway restart, a chart can paint a labelled
  preview from the last successful load. If a continuous chart has no picture in memory,
  it can use an existing Gateway window without waiting for the connection. The chart
  folds those bars on its usual grid. Clearing the cache or changing the endpoint or
  program makes the old window unavailable for previews.
- Up to 64 previews stay in memory, keyed by host, port, contract, session and interval.
  **Keep chart previews on this device** also writes them to the local candle cache.
  Each shows up to 300 candles for at most 72 hours. A full continuous preview replaces
  the first screen even within the usual one-minute save interval. Off-thread reads check the key,
  bounds and cache generation. A preview has no live quote, volume or study inputs.
  A normal response replaces it, and sign-in or permission errors keep their instructions.
- Charts with live history share **one `keepUpToDate` request per symbol, feed and bar size**
  (`bars::Live`). The app keeps up to 40 readers by default. Reserving lines for another app
  lowers this cap. A reader expires after 45 seconds without a request. A deeper request can
  replace it. These are local limits. Other applications can consume the same account's capacity.
- TWS updates a kept request every 5 s while its market trades. Without real-time permission it
  sends the first bars and then nothing, with no error, so a request that has been silent for 60 s
  while the market is open is replaced (`bars::Patience`), and once more after the close when its
  bars are of before it, for the closing bar. What counts is when the request went out, not when its
  answer came. If it fails, it is sent up to three times after a close, a minute or more apart. An
  attempt that a pause held back was not sent and does not count. The new one takes over the older
  bars held, and a page read meanwhile for a longer chart gives a silent one the bars it lacks and
  its newer last bar.
- **The forming candle follows a live price** (`gateway::ticks`). A kept request moves it every 5 s
  and a continuous future has none, so each market on a chart also holds one market data line,
  shared by every chart and tab, which sends a price up to about four times a second. The line of a
  continuous future is on its front contract, found again every hour. `Chart::follow_gateway`
  extends the newest candle with it and never starts one: the bars stay the record, and the price
  is drawn over a refresh that trails it for 10 s (40 s for a continuous future, whose bars can be
  30 s old), with the wick the prices drew. A stock's daily and longer candles take prices of its
  regular session only, or of 21:00 to 20:00 where they hold the extended hours. A line closes 20 s after the last chart asks,
  is left alone for 30 s after an error, and never makes the connection itself. Measured on a real
  Gateway in an open session (40 s): NQ 224 prices, ES 90, AAPL 67.
- **A market the account has no live data for is sent late, and the chart says so** with the D badge
  (`ChartCard::set_feed_delay`). The program says it only on the market data line (notice 10167 and
  the data type), never on the bars. Its price is not drawn: it belongs to a bar that has closed.
- **10197, another session has the live data** (`gateway::recovery::Taken`): the price lines stay open, and
  one that hears nothing for 30 seconds is opened again. A new price, or 90 seconds without the notice,
  means the data is back: kept candles are dropped once and every chart reads them again. The chart's
  title says so meanwhile, and the [phone link](phone-link.md) sends the same `LiveFeed::taken` to the phone. A paper login shares the live login's data only on the same computer.
- A page that ends now is sent without an end date. A real Gateway answered decades of days that way in
  about a second and took 5 to 17 with an end date (measured 2026-12-29), so a page of days that does
  end at a date gets 45 seconds for its first bars instead of 15.
- A script that failed because a series did not come starts over by itself after 10 seconds, then ever
  later (at most 320), in `host::pine::chart`. Any other error stops it until its bars or inputs change.
- Older pages of dated contracts use one request per feed, `ending` where the chart's oldest bar
  begins. Continuous contracts use the blank end described above.
- The reader releases its cached bars on idle expiry, error or replacement. A change
  of Gateway endpoint retires old readers. Session counters in Help count this process's
  requests only. Taken market data lines (101) pause quotes for 60 s, keeping other feeds available.
- The local connector normalizes only numeric HistoricalDataEnd bounds from server
  228. Without this, ibapi 6.2 drops kept subscriptions after the first message.
- Intraday requests cover at most 365 days. Daily requests use days for short reads and years
  for longer ones. Gateway rejects a duration over 199 years. The chart, adjusted feed and
  cache all use the same cap in `bars::duration`, including a 50,000-bar base window.

## IBKR Desktop

IBKR Desktop has no socket like Trader Workstation's. It has a small HTTPS server on this computer
that relays requests to IBKR's Web API with the person's own sign-in. Local Charts can read from it
while neither Trader Workstation nor IB Gateway runs. **It has not been tried against the real
program**: IBKR shows the server's page (Settings ▸ API) only to accounts it has switched the feature
on for. Everything here follows IBKR's documentation and the installed program's files; what is
assumed is listed below.

### The two APIs

| | TWS API (Trader Workstation, IB Gateway) | Web API (IBKR Desktop) |
| --- | --- | --- |
| Connection | A socket, `ibapi`, 7496/7497/4001/4002 | HTTPS on `127.0.0.1:8811`, one request at a time |
| Sign-in | The program's; no key | The program's, plus an access token and the program's own certificate |
| Prices | Pushed as they change | Asked for, once a second for all charts together |
| Forming candle | Pushed (`keepUpToDate`) | The newest part of the series is asked again after a candle ends and every 15 s or more; live prices move the candle between |
| Bars an answer holds | Thousands | 1,000 |
| Limits | Its own pacing rules (below) | 10 requests a second, 50 of them history in a minute |
| Trade time of a quote | Sent | Not sent: such a price fires no live alert and is no extended-hours price |
| Continuous futures, dividend-adjusted history | Yes | No; the chart says so |
| Options | A whole date at once | The 20 strikes nearest the price |

The TWS API is the better source, so it is always preferred.

### Which program is asked

`wiring::ibkr::IbkrGateway` is what the venue and services hold. Without a saved token it passes every
call to `wiring::gateway` and nothing else happens. With one, a call that finds Trader Workstation
not running tries IBKR Desktop. While Desktop is asked, Trader Workstation is looked for every 20 s
and taken back once it answers. Calls that find neither wait for one look at Desktop together. A change drops everything read through the other program, raises
`generation()`, tells the charts to read again, and an answer begun before it is `ConnectionLost`. A
series is one program's: the venue compares `Gateway::program` around its pages, `service::cache` how
often the source was dropped, and both read once more when it changed. A
fault only the person can put right in Desktop (token, certificate, agreement) is said when nothing
else runs.

### The client (`src/service/wiring/desktop/`)

- **`endpoint.rs` is what keeps it read-only.** The program forwards any path and its token could
  place orders. An `Endpoint` is the only thing that can be sent, and each is market data or contract
  look-up. Never add an account, order, portfolio or alert path, and never send `compete` as `true`:
  it would take the session from another program. A test compares the whole list, and the stand-in
  server refuses anything else.
- **`queue.rs`** owns the connection: 125 ms between requests, 40 history requests a minute, 25 of
  them for older candles and background work, one scan and one price read a second. The focused chart
  goes first. A 429 stops everything for 60 s, then 120, 300, 600 and 900.
- **`history.rs`** pages backwards. The venue reads a short page as the start of history, so a page is
  short only there, and an error on the way is an error. Each page ends where the one before was read
  to. After an empty one, days (half hours for an option, up to 90 days back) say when the market last
  traded before that. A closed market is stepped over only where the app knows the exchange's hours
  (`hours_known`); for Sydney, say, they are a guess and only set how often a series is refreshed. The
  first bar of a page may be cut by where its period begins and is read again with the next page. A
  US day of all hours is asked for an hour past the UTC midnight that ends it, which in winter cuts
  it. An answer of 1,000 bars that lacks its newest end is asked again for a shorter period. Closed
  candles come from history alone.
- **The session.** `OpenSession` is sent when IBKR says there is none and no other program competes,
  at most once a minute (`session_again`), as the session ends every night. Test Connection asks at
  once.
- **`service::net::agent::for_pinned_loopback`** always goes to 127.0.0.1, uses no proxy, follows no
  redirect and trusts the one saved certificate (`net::pinned`): the very one, marked as an authority
  or not, or one it signed. That the program holds its key is checked with every connection. A test
  build refuses the real programs' ports.
- **Token**: `ApiKeyStore::ibkr_desktop()`, this computer only, never synced, logged or shown again.
  Port and certificate are the setting `ibkr.desktop`, also local; they stay when the token is
  removed, as a regenerated one goes with them.

`desktop/fake.rs` is the stand-in the tests use. It answers as IBKR's examples do; it proves what this
app does with those answers, not what IBKR sends.

### Assumed until the real program is tried

| Assumed | If it is wrong |
| --- | --- |
| Paths begin with `/v1/api` | It tries once without; another prefix is one constant |
| The token comes with an open brokerage session, or asking for one with `compete: false` is enough and harmless | "Not connected": charts stay empty |
| Prices work without the account request IBKR's text asks for first, which is not on the list | No live prices or watchlist rows from Desktop; candles still come |
| IBKR accepts each of these paths from Desktop | The one refused says so |
| `v` × `volumeFactor` is shares | Volumes are wrong by a fixed factor |
| A day's bar is stamped with its session's opening, in extended hours too, and holds the extended trading then | Extended days are dated or summed wrongly |
| `exchange=OVERNIGHT` serves the night | The 23-hour session is offered |
| The periods `16h`, `8h`, `3d` and `2w`, and wider ones than IBKR's older table has | A shorter one is used from then on |
| At 1,000 bars the newest are kept | The period is halved |
| The search answer's `opt` lists option dates, `type` says `ETF`, and a class share is found with a space | No option chain, no ETF tag, a second spelling is tried |
| 50 contracts fit one price request | Prices are refused; split `quotes::BATCH` |
| The scanner's filters are named as in Trader Workstation | The scan is refused |
| Desktop's own use counts against the same limits | The margins are already kept |
| The chosen file is the certificate the program presents, or one that signed it; either may be marked as an authority | "Another certificate" |
| The server may have to be switched on after each sign-in | Only a sentence in Settings |

**First check with the real program:** Test Connection; a daily chart beside Trader Workstation's
(dates and volume); a one-minute chart over a candle's end; a watchlist price; a dated `ES`
contract; `EUR.USD`; `BRK.B`; an option chain; the screener; then start Trader Workstation and see it
take over. Only after that: let the Setup Assistant offer the step (`StepKey::is_held_back`) and add
the changelog entry.

## Trying it without an account: the fake Trader Workstation

`service::wiring::gateway::fake_tws` is a TCP server that speaks the part of the API protocol the
gateway uses (`ibapi` 6.2, protobuf frames, server version 228): handshake, client ids, symbol
search, contract details, history with `keepUpToDate`, market data with delayed and refused cases,
the program's error codes, a dropped connection. Its prices are a function of time, so every bar
size is exactly made of the 1 minute bars it holds, in shares. `fake_tests.rs` runs the real
`TwsGateway` against it on loopback in `cargo test`; `cargo run --example fake_tws` runs
the same server as a program, for a person or a virtual machine to point Settings ▸ Interactive
Brokers at. It listens on 17497, because it answers accounts and orders too and must not stand where
a real program is looked for; another port can be named (`--delayed`, `--refuse-data`, `--pacing=SECONDS`, `--now=UNIX_SECONDS` change what it
does; `--start=UNIX_SECONDS` starts the clock there and lets it run, for watching a session go by).

What it proves: the client and the gateway agree on the wire, the pacing and the kept live bars
work, errors reach the venue typed. What it cannot prove: anything about Interactive Brokers' own
data or behaviour. Its sessions are New York's with the full holidays but no half days; it was
written from `ibapi`'s decoders, so a protocol detail the real program does differently would be
copied into both. The first run it was used on found one real bug (a last price sent with its size
reaches the client as `TickTypes::PriceSize`, which the price reader ignored).

Volumes are in shares: `ibapi` pins the program's `MARKET_DATA_VOLUMES_IN_SHARES` at server version
220, and the client asks for 213 to 228, so a current program sends shares (lots only on older ones).

Forex, metals, CFDs and bonds are charted from `MIDPOINT` bars, which have no volume (`-1` on the wire):
their candles hold `NaN`. An index's `TRADES` bars say `0`
(`ibapi`'s [wire facts](https://github.com/wboayue/rust-ibapi/blob/main/docs/wire-facts/market-data.md)).

## Not verified against a live program

This was written from `ibapi`'s documented wire facts and its source; no TWS or IB Gateway was
available when it was built (the fake above stands in for the wire). **Check on first live run:** volume units against TradingView (shares,
not lots, as the server version implies); the open of a daily bar; that the `DelayedFrozen` switch returns delayed prices without a
subscription; history depth for 1m/5m; whether 1h/1W/1M could be native; the previous close tick
(`Close`) before the open; the connection prompt wording; pacing under a long paged history.
Compare candles with TradingView (`NASDAQ:AAPL`) before calling it done, as for any new market.

## Reconnecting chart data

A visible IBKR chart or comparison checks the shared Gateway link. A single background
worker handles recovery for all windows. A replacement connection or TWS message 1101
retires invalid streams. A 1102 recovery keeps surviving subscriptions and refreshes
finite history. A reconnect does not consume the recovery signal for other tabs. Each
chart can catch up when it next runs. Charts keep the visible history but record the
gap until a new request succeeds. Matching panes share a refresh.

Press **Ctrl+R** to request fresh prices for the current tab and its comparisons. The
shortcut keeps the viewport. **Ctrl+Alt+R** requests a normal save and restart of the
desktop application. It does not log in to Gateway or install an update.
