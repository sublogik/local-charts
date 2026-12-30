# Local Charts on Windows

Run **Local-Charts-Setup.exe** and open **Local Charts** from Start. The installer runs under your Windows account. Choose a feed and ticker, or choose **Customize** to set up one or more [indicator templates](docs/indicator-templates.md) first. You can skip customization and change the charts later. Press **F1** to reopen instructions. The installed app includes its source and [license](LICENSE.md).

This is an independent edition of [DegenView](https://github.com/degenview/degenview), based on `13d3f2c1c`. Changes from December 2026 include US session handling, overnight feeds, custom layouts, indicators, the screener and [chart annotations](docs/chart-paste.md).

## Build and run

To follow the build links in an installed copy, extract `Local-Charts-Source.zip` from the app folder and open `WINDOWS.md` there.

Install Rust and the native Windows build tools listed in [BUILDING.md](BUILDING.md). From PowerShell in the repository root, run

```powershell
.\Build-LocalCharts.ps1 -Run
```

The personal executable is `dist\Local Charts.exe`. Once built, open it directly. On a busy machine use `.\Build-LocalCharts.ps1 -Jobs 1`. For a provider-neutral build use `.\Build-LocalCharts.ps1 -Share`. See [Windows packaging](packaging/windows/local-charts.md) to reproduce the installer.

Both editions use the same per-user profile in `%LOCALAPPDATA%\Local Charts`. The app reuses an earlier profile if present. Only the personal build opens the three-chart NVDA desk and selects the usual local paper Gateway port on a new profile. The shareable installer leaves the provider choice to each user. Open the installed app from **Start → Local Charts**. Saved settings and tabs take precedence after the first run.

## Updates

Open **Settings → About** for **Check for Updates…** and automatic update controls. Local Charts keeps your saved choices and profile through upgrades.

- **Check GitHub in the background** defaults to **30 min**, with a check shortly after startup. Existing choices are preserved.
- Choose **Live** in **Settings → About** for immediate public release notices from Cloudflare. A new version prompts the app to check GitHub. Both **Live** and **5 min** also check GitHub every five minutes and when you return after at least two minutes away. Choose **5 min** to skip the Cloudflare connection. **Daily** remembers the last check across restarts. Turn the switch off for manual checks only.
- **Download updates automatically** is on by default. Turn it off to use **Download update** for each release.
- **Install updates when I exit** appears when automatic downloads are on. By default, exiting installs a verified update without reopening the app. Turn it off to keep downloading updates until you choose **Restart to update**. Hiding the notice only dismisses the reminder.
- **Restart to update** saves the session, runs setup and reopens the app. In version 1.0.1 choose **Download update** and then **Install and exit**.

**Export settings** and **Import settings** on the same page handle appearance, time zones, chart and drawing preferences, favorites, keyboard shortcuts, calendar and screener filters, and templates made with built-in studies. Import asks for confirmation and takes effect at the next launch. You can undo a pending import. Template names and configured indicator inputs are in the JSON. Keep the file private. Back up your workspace separately. Uninstall keeps your settings unless you explicitly request removal.

## Use another computer or a phone

Local Charts can keep a second Windows computer or an [Android phone](android/README.md) in step with this one. It is optional and off until you pair.

1. Open **Settings → Device sync** and choose **Set up here**.
2. Under **Storage**, pick **OneDrive**, **Google Drive** or **Synced folder** and choose a new, empty folder. Or pick **Cloudflare Workers** or **Own server** if you run a [private server](services/workspace/README.md).
3. Select **Create workspace**, choose what to share and select **Start syncing**.
4. Select **Copy pairing code**. On the other device, choose **Join existing**, the same storage and that code.

You can share **Watchlists**, **Layouts and drawings** and **Templates**, each with its own switch. Broker connections, API keys, trading accounts and your script library stay on each device, so connect feeds on each computer. Saved layouts can contain images and indicator code.

The code unlocks your shared data. Keep a private copy and never store it beside the sync files. **Pause sync** stops transfers. After pausing, **Remove pairing** makes this computer forget the code. Your data and the shared files stay. [Full guide and recovery steps](docs/device-sync.md)

## Windows and tabs

Use **Ctrl+T** for a new tab. Drag a tab out of the strip to give it its own window, or right-click the tab to move it. Each chart can keep its own symbol, feed, interval and studies.

- **Exit the app** with the × in the upper-right corner of a chart window, **Alt+F4**, **Ctrl+Q**, or **Exit Local Charts** on a tab's right-click menu. The next launch restores all the chart windows, their tabs in order and the selected tab in each window. If the display arrangement has changed, windows open on the current main display.
- **Close one tab** with the × on that tab or **Ctrl+W**. To remove one window when several are open, right-click a tab and choose **Close This Window**. Intentionally closed tabs stay closed. Settings and other temporary dialogs do not reopen.
- **Change candle colors** on the start page or in **Chart Settings → Appearance**. New installations of the shareable build use filled **Green & red** candles. The personal layout uses **Hollow gray** on black. Changing candle colors leaves your indicators alone. Saved charts and a chosen default chart template keep their own look.

## Keyboard shortcuts

Press **F1** and search for **shortcuts** for the chart reference. A line uses the chart under your pointer, even if another chart was selected. Away from the plot, the same shortcut selects the tool for your next click.

In Local Charts 1.1, use **Settings → Keyboard shortcuts** to search, reassign or clear chart actions. This includes all the camera options. The [full Windows reference](docs/windows-shortcuts.md) covers the chart, lists, scanner, order review and Pine Studio. Highlights follow.

| Shortcut | Action |
| --- | --- |
| Alt+H · Alt+V | Horizontal line · vertical line |
| Alt+C · Alt+J | Crossline · horizontal ray |
| Alt+T · Alt+F · Alt+Shift+R | Trend line · Fibonacci retracement · rectangle. Click two points. |
| Ctrl+R | Reload the current tab's charts and comparisons |
| Ctrl+Alt+R | Save and restart the app |
| Ctrl+A · Ctrl+C · Ctrl+V | Select all drawings, copy and paste when the chart is focused |
| Ctrl+Alt+H | Hide or show drawings |
| Ctrl+Z · Ctrl+Y | Undo · redo |
| Ctrl+K · / | Search symbols · open indicators |
| Letters · top-row digits | Start typing a company or ticker, including leading zeros |
| Numpad digits · comma | Choose an interval |
| Ctrl+Shift+E | Show or hide the economic calendar |
| Ctrl+Shift+S · Ctrl+Alt+S | Copy · save the selected chart |
| Alt+R · Alt+I | Reset the view · invert the price scale |
| Alt+P · Alt+L | Toggle percentage · logarithmic scale |

## Capture only what you want to share

In the camera menu, choose **Copy selected chart**, **Copy all charts**, **Copy window** or **Copy sidebar only**. Right-clicking an individual chart and choosing **Copy chart image** copies that chart. For a clean view of all visible charts without toolbars, use **Copy all charts**.

**Include sidebar** starts off. The switch applies to **Copy window**, including its assigned keys. Keep it off to omit the entire right side, including the watchlist and stock details. Other visible text, such as notes or tab names, may still appear. Local copy actions use the clipboard. **Copy link** sends the chart image to the host you authorize.

## Filter your economic calendar

Open the calendar from a chart with **Ctrl+Shift+E**. Select the filter summary below the week. **U.S. highlights** sets up CPI, PPI, FOMC, jobless claims and nonfarm payrolls. Choose one or more impact levels or keep **All**. **Events**, **Countries** and **Categories** can be combined. For example, select **All events** before filtering broadly by category. Changes save as you make them. **Reset** restores all US releases.

Dates follow the chart time zone. A dash means the value is unavailable. Future releases can have forecasts with no actual figure yet. If a week looks empty, check the filters and date range. The panel uses the economic calendar feed separately from your broker.

## Help and resource use

Press **F1** on a chart or click **Help**. Search for a provider, “overnight”, “eight charts”, “volume profile” or “screener”. Each article has a shortcut to the corresponding settings, picker or screen.

On Windows, **F1 → Diagnostics** shows this process's CPU, RAM, peak RAM and private memory. Leave it open for one second for a CPU reading. RAM includes shared pages in the working set. Private memory counts committed private pages, including ones Windows has paged out. The meter stops sampling when you leave Diagnostics.

For a single PowerShell reading with Help closed, run `.\Measure-LocalCharts.ps1 -Seconds 5`. Add `-IncludeGateway` to see the shared Gateway process separately. [Resource use](docs/performance.md) explains the counts and how to compare measurements.

## Choose a stock feed

Use the provider button beside the ticker to switch a US stock between **Interactive Brokers**, **Charles Schwab**, **Massive (Polygon)**, **Alpaca** and **Yahoo Finance**. Click **Market Data** for setup. The [provider guide](docs/stock-data-sources.md) covers personal credentials, coverage and refresh limits. Schwab and Massive use REST polling. Each user connects their own data locally.

In **Search → Feeds**, select a **Primary feed** and up to two backups. An explicitly selected feed wins over the automatic choice. **Best match** restores normal ranking. With Interactive Brokers as primary, typing **NVDA** and pressing **Enter** waits for IBKR, even if another provider replies first. If the preferred feeds miss, a full crypto pair such as **ETHUSDT** can open from another visible feed. An ordinary stock ticker still waits for you to choose a different listing. Clicking a row, using the arrow keys or typing a provider prefix always gives you control.

**Preload IBKR tickers** looks up a short list of recent and common symbols while Gateway is already connected and idle. Other lookups are cached in memory for up to 15 minutes. New symbols can still take a moment. These lookups use no quote subscriptions.

## Set trading hours for several charts

On an intraday chart, click **RTH**, **ETH** or the current session beside **Auto**. Choose the hours directly for just that chart. For several charts, use **Change multiple charts…**, pick the hours, select the charts or use **All**, then **Apply**. The same choice is in the chart's session menu on right-click. Only charts in this tab whose feed supports the selected hours are eligible. Daily and longer intervals are unaffected. **Ctrl+Z** undoes the group change.

Use the filter beside **All** in a chart list to pick a group in one step. For instance, choose the five-minute interval to change only the five-minute charts in a mixed layout. A symbol group matches the same contract and feed. To include a second feed, also check its row. Click a row and Shift-click another to select or clear the whole range. **Ctrl+A** selects all while a row has focus. Use **Invert selection** to choose everything except the checked rows. Pinned charts keep their current changes. Check the selection count before applying or clearing.

## Connect your own Gateway

1. Sign in to your local IB Gateway or Trader Workstation. Enable socket API access on localhost and use the read-only API setting. Do not forward the port.
2. Match the port in Settings → Market Data → Interactive Brokers. Use the port shown by the running program. Common ports are 4002 for paper Gateway, 4001 for live Gateway, and 7497 or 7496 for TWS.
3. Pick Interactive Brokers in symbol search. Data can be delayed, frozen or unavailable depending on permissions and the market. A successful connection does not establish real-time entitlement. No brokerage login belongs in this repository.

IBKR charts can now load together. For a faster first look after restarting, open **Settings → Market Data → Interactive Brokers** and turn on **Keep chart previews on this device**. After a chart loads successfully the app can show its last 300 bars while waiting for a fresh response. Previews are marked with their age and expire after three days. They never drive orders, alerts, indicators or current prices. Use **Clear cache** to delete stored previews. A first visit or a different connection, session or interval still requires Gateway data.

On a US stock intraday chart, the session control by the time axis selects regular, extended, 23h or 24h. Extended covers 04:00–20:00 Eastern on a full trading day. The 24h view starts at 20:00 the preceding evening. Weekend trading is excluded. The exchange calendar handles holidays and short days. The 24h view requires overnight data for the extra hour. See [feed details](docs/interactive-brokers.md).

If Gateway disconnects, sign back in to Gateway if needed. Local Charts checks for recovery while an IBKR chart or comparison is active, then refreshes affected charts. A background tab catches up when you return to it. **Ctrl+R** forces a fresh read for the current tab. **Ctrl+Alt+R** requests a clean restart and lets you handle unsaved scripts. A fully frozen process cannot handle keystrokes.

## Work with charts

- The nine dots on the right open **All tools**. Click stars to pin or unpin several tools without reopening the menu. Hide the **Quick access bar** to move its launcher to the bottom.
- Click the ticker to open chart settings. Right-click the title or the values line to choose the logo, title format, interval, exchange, prices, volume and study details. **Apply status line to charts…** lets you choose the destinations. **Symbol info** shows verified listing and session details. The **Symbol actions** menu has shortcuts for the selected instrument.
- **Auto** fits prices as you pan through time. Drag the price axis or turn Auto off to pan in both directions. Double-click the price axis to refit prices without changing the time range. Right-click the axis for **Panning**, **Labels** and **Lines**. For free movement even in Auto, choose **Always allow free panning**. Choose **Apply to charts…** to share this preference.
- Use the currency label above the price scale to change display units where a conversion is available. Check the rate and destination charts. Trade and alert prices stay in the market's original units.
- Click the legend arrow to collapse one chart. Click the adjacent **…** to choose one, some or all charts for collapsing, expanding or clearing indicators. Review the count before confirming a removal. Undo restores the affected charts together.
- Click the globe to choose how new drawings sync. **Match US stocks across feeds** lets verified copies of a US listing share price drawings. It starts off. To copy drawings between charts, select them on the chart or in **Object tree** and press **Ctrl+C**. Focus the destination and paste with **Ctrl+V**. Between charts for the same verified listing, the copy uses the original dates and prices. On unrelated tickers it follows the original screen position. **Paste drawings at** overrides this choice.
- Open **Chart settings → Events** to see which company markers are available. **E** marks reported earnings, **D** an ex-dividend date and **S** a split. SEC filing data needs a contact email and an Alpaca connection to identify the company. Dividend and split history requires Alpaca credentials.

- Use the grid icon beside the layout name for the 55 arrangements from one to sixteen charts. The count picks the default shape. Each miniature picks that exact arrangement. Adding panes copies the focused market. Drag seams to resize.
- Switch **Sync symbol** off to change one chart independently. Switch it on to follow one ticker. **Sync timeframe**, **Crosshair**, time position and zoom are independent controls. The initial layout links only ticker and crosshair.
- 8, 12 and 21 EMAs use the current interval. Simple averages use 20 (purple), 50 (yellow), 100 (white) and 200 (green) closes on each fixed daily, weekly and monthly interval. A monthly 200 needs at least 200 monthly bars. Insufficient history leaves a missing value. A distant average may be outside the zoomed price range. Turn off **Scale price chart only** to fit all overlays.
- Session VWAP uses HLC3 and a 20:00 New York trading-day boundary. The visible profile spreads each bar's volume across the price levels in its range, split by candle direction. Its 24 rows are an estimate from bars, not tick-by-tick trade classification. Find **VRVP** in **Indicators**. Use the settings button on its legend row to adjust it.

The Local Charts icon and name in the corner of charts are off. **Settings → Appearance → Charts** shows them on every chart, and right-clicking a chart hides them again.

## Screen stocks

Open **Screener** next to **Indicators**. Choose **KK_6M**, **KK_3M**, **KK_1M** or another preset and press **Run**. The first screen defaults to the chart's feed. After that it remembers its own source. Search the results by ticker or company name without fetching again. Select a result to open it with the screen's source in the focused chart. [Preset rules, formulas and data limits](docs/stock-screener.md) explain what is covered. A Gateway screen can return up to 50 candidates before the local tests.

## Keep personal data local

Share only the installer. It includes the license, notices and corresponding modified source. Each person needs their own login, market data rights and local setup. Keep your Gateway session, credentials, app profile, responses, chart history and logs private. If you use Device sync, keep the pairing code and server token private too. Review the [IBKR data FAQ](https://www.interactivebrokers.com/docs/market-data/faq) and your own agreements. [Privacy and verification](docs/privacy.md) explains what leaves the computer when a provider or optional service is used.
