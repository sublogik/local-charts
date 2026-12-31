# Economic events

Press **Ctrl+Shift+E** on a chart to see the week. Select the filter summary, then
**U.S. highlights** for CPI, PPI, FOMC, jobless claims and nonfarm payrolls. You can combine
impact levels or change the countries and reports. Your choices are saved. Here is a sample week.

<p>
  <img src="images/windows-calendar.png" width="320" alt="Weekly economic events with times and actual, forecast and prior figures">
  <img src="images/windows-calendar-filters.png" width="320" alt="United States highlights and selectable impact levels">
</p>

The markers along the bottom of a chart have separate rules. Selecting calendar filters
does not change which releases appear as markers.

## What is marked

- Marked on crypto, forex and futures markets, index CFDs (Oanda's and biquote's), the dollar
  index and crypto market caps (`degenview_calendar::concern::Offer::Marked`). Measured on TradingView:
  `TVC:DXY`, `OANDA:SPX500USD`, `OANDA:DE30EUR` and `CRYPTOCAP:TOTAL` have the switch; `AAPL` and
  `SP:SPX` do not.
- Shares and the cash indices exchanges publish (`^GSPC`, VN-Index) are offered them off by default
  (`Offer::OnRequest`), which TradingView does not: they move on these releases too. They have a
  switch of their own (`EventMarkers::economic_on_stocks`), so a chart that goes from BTC to AAPL
  marks nothing unasked.
- Prediction markets, formulas, synthetic indices and custom series are offered none.
- A market follows the economies of the currencies it names (`degenview_calendar::concern::countries`):
  `EURUSD` the euro area and the US, `BTCUSD` and `XAUUSD` the US, `BTCEUR` the euro area,
  `ETHBTC` none. A stablecoin stands for its currency. An index follows its currency's economy
  too (`DE30` the euro area, as TradingView's `DE30EUR`). A share or cash index follows its price
  currency only: its ticker may spell another (`NOK`).
- Only releases the provider rates `high`.
- A release is placed by its instant, on the bar that holds it; one made while the market is shut
  goes to the next bar to trade, never the one before. Yahoo stamps currency days by trading date,
  which is looked up as such. A release whose time is unknown is placed at noon UTC of its date and
  counts as future until the UTC date ends. During replay, the chart popover and panel
  both hold back its actual figure through that date. A release with an exact time
  can show its actual from that instant. The live view can show a reported result
  as it arrives. A replay without a source grid uses its cut time in the panel.
- It needs no bar clock. Past the newest bar of a market
  that shuts at weekends (`DataSource::bar_clock` is `None`), slots are counted on the forex week.
- One release in a marker wears its economy's flag; several show their number. A click opens the
  list; hovering only draws the line down the plot.

## Settings

Chart settings ▸ Events, stored per chart in `EventMarkers` with TradingView's defaults:

| Setting | Default |
| --- | --- |
| Economic events | on (off on shares and cash indices) |
| Only future events | on |
| Events breaks (colour, dash) | off |

A marker's right-click menu has **Settings…** and **Hide events on chart**. In a replay, "future"
is from the replay's moment, and releases past the newest bar are marked, as TradingView marks them
(company events are not: nobody knew their date ahead). Unlike TradingView, a release that has not
come out at the replay's moment shows no actual figure.

## Calendar panel

Use the calendar button, **Ctrl+Shift+E** or **See all economic events** in a release popover.
The panel docks to the right of the chart. The main entry points are `ui::calendar::panel`
and `workspace::calendar`. The default key can be changed in **Settings → Keyboard shortcuts**.

- one week from Monday, the week and day of the release clicked; the week button opens a month to
  pick another, with **Today**;
- every day of the week has its heading, today's with a bar at its side; a day with nothing listed
  says **No events**. A change of filters keeps the day at the top;
- releases grouped by day in the chart's time zone (`degenview_calendar::week`), each with its time,
  flag, importance, name, actual, forecast and prior. A release with no time of day keeps its own
  date;
- every rating, holidays included, unlike the chart's markers;
- the local `calendar.filters` setting stores impact levels, report types, categories and countries.
  New profiles and **Reset** show all US releases. Older profiles keep their saved countries and
  categories, including Top 20 economies. An old high-only selection maps to High.
  Low, Medium and High can be combined. All also includes unrated holidays.
- **U.S. highlights** combines CPI, PPI, FOMC, jobless claims and nonfarm payrolls without restricting
  impact. The 16 report families use the feed's English series names (`week::Report::of`).
  Within one filter, matching any selected option is enough. A report must pass every active filter.
  Use All events to include releases outside those families. Filtering does not change chart markers.
- country names are the app's own, translated (`ui::calendar::countries`): the provider names many
  only by code;
- in a replay, no actual figure for what had not come out yet;
- U.S. **CPI**, **PPI**, **Employment** (Nonfarm Payrolls, Unemployment Rate, Average Hourly
  Earnings, Labor Force Participation, Average Weekly Hours) and **JOLTS** rows show a chevron and
  open an in-panel **BLS breakdown** view (`ui::calendar::panel::breakdown`) with MoM and YoY
  changes, 12-month sparklines, a report switcher (`CPI` / `Jobs` / `PPI` / `JOLTS`) and a refresh
  control. Opening the calendar in a detached window or docking it back preserves the open
  breakdown, and replay mode hides any BLS months newer than the replay cut time.

The panel is not tied to a chart and is not kept across sessions.

## Event reminders

Open the bell in the calendar header and choose **5m**, **15m** or **30m** before a release.
Choose **Off** to stop reminders. **High impact only** narrows your saved filters further.
For low or medium events, include them in the impact filter and clear **High impact only**.

While Local Charts is open, reminders follow the current week even if the calendar panel is closed,
another week is on screen, or you are replaying historical bars. Events without a scheduled time
are skipped. Releases for the same country and time share a single reminder across windows and
tabs. The time shown uses the chart time zone. The app's alert delivery, banner and sound
preferences apply. The lead time and impact choice are stored locally in `calendar.reminders.v1`.

## Where the code is

`crates/calendar` (`degenview-calendar`) holds everything that draws nothing, and names no network,
thread or clock: the caller gets the pages and says the time.

| Module | Holds |
| --- | --- |
| `release` (re-exported at the root) | A release and how its figures are written |
| `concern` | Which charts mark releases, and of which economies |
| `biquote` | The provider's answers, asked for through a `get` the caller gives |
| `bls` | Curated U.S. BLS release breakdown series, JSON parser, MoM/YoY math, sparklines and replay cutoff |
| `faireconomy` | Keyless FairEconomy / ForexFactory JSON fallback for missing `forecast`/`prior` |
| `refresh` | When to ask again |
| `placement` | Which releases a chart marks and which bar each sits on |
| `week` | The calendar panel's filters and the days it lists |

The app keeps the requests (`service::calendar`), the background work and repaints
(`host::calendar`), the markers (`model::chart::events`), the saved filters (`store::calendar`) and
the screens.

## MCP and Doji

`degenview_get_economic_events` (`mcp::calendar`, permission `markets.read`) gives the same
releases to an MCP client and to Doji, with no chart and no app thread. It lists `from` to `to`
(UTC days, default a week from today, or the week ending on a past `to`; at most 31) for every economy, the `countries` named, or the
economies of a `source` and `symbol` (`concern::countries`, as a chart of that market; a market
that offers no events is `UNSUPPORTED`). `min_importance` defaults to `high`. It asks the provider
on each call (`McpShared::calendar_fetch`, on biquote's lane), stops between pages once the caller
has given up, and keeps nothing. Days outside what the provider holds are marked `partial` with a
note, so a missing release is not read as none; figures are the
text the app writes, with the current time and whether each release is out.

## Data

`https://biquote.io/api/calendar` (no key) is read through `service::net`, so the proxy setting
applies. Charts ask for the important releases of the whole window; the panel asks for every
release of one week (with the day either side: the provider's `to` takes its first midnight only),
and for `/api/calendar/countries` once. Measured 2026-12-19:

- The provider keeps about 90 days back and 90 ahead. Older bars have no markers. Measured
  2026-12-21: the oldest release was 90 days back to the hour, the newest scheduled 87 days ahead.
- An answer holds at most 500 events and has no next page: the window is asked for 30 days at a
  time, and a full answer is halved and asked again. `from` equal to `to` is refused.
- `eventId` names a series, `id` one row; neither is relied on beyond deduplicating one fetch.
- A `timeMode` of `date` means the clock is a placeholder (always 00:00); only the date is shown.
  `tentative` (a central bank decision, an auction) carries the expected time and is read as one
  (174 `date` and 328 `tentative` rows in six months, 2026-12-20).

`host::calendar::CalendarHost` shares a marker list and per-week calendar results across windows.
Charts with markers request the marker list. Open panels request the displayed week. Enabled
reminders request the current week and reuse the same result as an open panel. The host refreshes
a requested list every 15 minutes, every minute while a published numeric release still lacks its
actual figure (including rated data releases whose `forecast` and `prior` were left blank, while
excluding speeches, minutes, press conferences and holidays), and just after the next release. A
failed request leaves the last list visible in the panel. Reminders wait for a fresh result before
notifying.

When current- or next-week `biquote` releases leave `forecast` or `prior` blank,
`service::calendar` fetches FairEconomy's keyless weekly JSON
(`https://nfs.faireconomy.media/ff_calendar_thisweek.json` / `ff_calendar_nextweek.json`) through
`service::net`, caches each week in memory for 20 minutes (with exponential backoff on errors/429),
and fills strictly missing `forecast`/`prior` fields on exact `(country, timestamp, canonical
event)` matches with compatible units — never overwriting non-null `biquote` values and soft-failing
cleanly if unreachable.

When the user drills into a U.S. BLS release breakdown, `service::calendar::bls` sends one keyless
POST per report family to the official U.S. Bureau of Labor Statistics Public Data API v1
(`https://api.bls.gov/publicAPI/v1/timeseries/data/`, public domain) through `service::net::http`
(`Retry::Never`). `CalendarHost` caches each report in memory for 60 minutes (5 minutes during a
45-minute window after a matching U.S. release), backs off exponentially on network errors or BLS
v1 daily limits, and throttles manual refreshes.

## Differences from TradingView

- Which releases count as important is the provider's rating, not TradingView's.
- The calendar panel lists economic releases only: no Earnings, Dividends or IPOs tabs.
- The time zone follows the chart. There is no separate calendar time zone setting.
