# Interactive Brokers (Trader Workstation / IB Gateway)

`DataSource::Ibkr` charts and prices **shares, funds and US equity options** from the person's own Trader Workstation
(TWS) or IB Gateway, through its API socket. The program holds the sign-in to Interactive Brokers, so
the app keeps **no key, token or password** for it, and it never places an order (market data only;
live trading is Settings ▸ Brokers). What the person sees is what their market data subscriptions
allow: real-time where they subscribe, delayed otherwise (the connection asks for
`DelayedFrozen`, which is real-time when subscribed and delayed when not).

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

## Shape

| Piece | Where |
| --- | --- |
| The source, its natives (1m 5m 15m 30m 1D), grid (`Grid::UsEquities`), grammar (`BRK.B`) | `crates/market-core` (`source.rs`, `natives/mod.rs`, `grammar/ibkr.rs`) |
| The port: `Gateway { check, bars, search, prices }` and its typed answers | `crates/market/src/ports/gateway.rs`; `FakeGateway` in `ports::fakes` |
| The venue: candles (paged by `kline_endpoint`), search, quotes, the program's error codes → `ErrorKind` | `crates/market/src/ibkr/` |
| The real client (`ibapi`, blocking, no async runtime), connection, pacing, kept bars | `src/service/wiring/gateway/` |
| The one setting, `ibkr.connection` (host, port; this computer only) | `service::ibkr`, Settings ▸ Market Data ▸ Interactive Brokers (`ui::settings::ibkr`) |

The market crate has no network: a venue test gives it a `FakeGateway`. Only `service::wiring::gateway`
names `ibapi`.

## What it serves

- **US stocks and ETFs.** SMART supplies regular and extended hours. The 23h view
  includes exchange overnight trading. For 24h, a second request to EARLY on server
  228 (OVERNIGHT on older versions) supplements SMART. Where two bars share a timestamp
  SMART wins, including volume. Use the New York trading-day grid, skip weekends and
  holidays, and honor early closes. Options and daily or coarser charts stay regular.
- **Natives** 1m, 5m, 15m, 30m, 1D. Hours, weeks and months fold from half hours and days on the
  session grid. IBKR's own `1 hour`, `1 week` and `1 month` bars are **not** used: how they align with
  `Grid::UsEquities` was not measured.
- **Ids.** The program writes a share class with a space (`BRK B`); the id is `BRK.B` (`wire::ticker`,
  `wire::id`).
- **Days** are dated by the program as `YYYYMMDD`; the venue puts them on the UTC midnight of their
  trading date (`Stamp::Day`). Intraday bars are epoch seconds.
- **Search.** `matching_symbols`, then `contract_details` (once per share, kept) for the company name
  and whether it is an ETF (`stockType`). Only USD listings on US primary exchanges are kept
  (`US_EXCHANGES`); OTC and Pink are not.
- **Prices.** One short market data stream per share (not a snapshot: snapshots can be charged), the
  last trade and the previous close, read for up to 3 s. The watchlist asks every 15 s.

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
- Contracts carry no delay mark, as shares carry none.
- A share class (`BRKB` in a contract's root) does not reopen its chain from a chart.

## Connection

- With no port saved the app tries `127.0.0.1` on **7496** (TWS live), **7497** (TWS paper),
  **4001** (Gateway live) and **4002** (Gateway paper), in that order. A saved host and port are the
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
- The program asks the person to accept a new API client the first time (unless 127.0.0.1 is a trusted
  IP). Leave **Read-Only API** on.

## The program's limits (kept by the gateway, not the venue)

- History requests are spaced 450 ms apart (the program refuses identical requests inside 15 s, more
  than 6 per contract in 2 s, and 60 small-bar requests in 10 minutes).
- The newest bars of a chart come from **one `keepUpToDate` request per symbol, feed and bar size**
  (`bars::Live`): the first ask sends it and waits for the bars; later asks (the chart refreshes every
  5 s) are served from what it streamed since. At most 48 are kept, each dropped after 45 s unasked,
  asking for more bars than it holds replaces it.
- TWS updates a kept request every 5 s while its market trades. Without real-time permission it
  sends the first bars and then nothing, with no error, so a request that has been silent for 60 s
  while the market is open is replaced (`bars::Patience`).
- Older pages use one request per feed, `ending` where the chart's oldest bar begins.
- The reader releases its cached bars on idle expiry, error or replacement. A change
  of Gateway endpoint retires old readers. Session counters in Help count this process's
  requests only. Pacing refusals pause affected calls for 60 s, keeping other feeds available.
- The local connector normalizes only numeric HistoricalDataEnd bounds from server
  228. Without this, ibapi 6.2 drops kept subscriptions after the first message.
- Duration is asked as whole days with two to spare for holidays (`bars::duration`); the venue keeps
  the newest `count`.

## Trying it without an account: the fake Trader Workstation

`service::wiring::gateway::fake_tws` is a TCP server that speaks the part of the API protocol the
gateway uses (`ibapi` 6.2, protobuf frames, server version 228): handshake, client ids, symbol
search, contract details, history with `keepUpToDate`, market data with delayed and refused cases,
the program's error codes, a dropped connection. Its prices are a function of time, so every bar
size is exactly made of the 1 minute bars it holds, in shares. `fake_tests.rs` runs the real
`TwsGateway` against it on loopback in `cargo test`; `cargo run --example fake_tws -- 7497` runs
the same server as a program, for a person or a virtual machine to point Settings ▸ Interactive
Brokers at (`--delayed`, `--refuse-data`, `--pacing=SECONDS`, `--now=UNIX_SECONDS` change what it
does; `--start=UNIX_SECONDS` starts the clock there and lets it run, for watching a session go by).

What it proves: the client and the gateway agree on the wire, the pacing and the kept live bars
work, errors reach the venue typed. What it cannot prove: anything about Interactive Brokers' own
data or behaviour. Its sessions are New York's with the full holidays but no half days; it was
written from `ibapi`'s decoders, so a protocol detail the real program does differently would be
copied into both. The first run it was used on found one real bug (a last price sent with its size
reaches the client as `TickTypes::PriceSize`, which the price reader ignored).

Volumes are in shares: `ibapi` pins the program's `MARKET_DATA_VOLUMES_IN_SHARES` at server version
220, and the client asks for 213 to 228, so a current program sends shares (lots only on older ones).

## Not verified against a live program

This was written from `ibapi`'s documented wire facts and its source; no TWS or IB Gateway was
available when it was built (the fake above stands in for the wire). **Check on first live run:** volume units against TradingView (shares,
not lots, as the server version implies); the open of a daily bar; that the `DelayedFrozen` switch returns delayed prices without a
subscription; history depth for 1m/5m; whether 1h/1W/1M could be native; the previous close tick
(`Close`) before the open; the connection prompt wording; pacing under a long paged history.
Compare candles with TradingView (`NASDAQ:AAPL`) before calling it done, as for any new market.
