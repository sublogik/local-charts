<p align="center">
  <img src="assets/brand/local-charts.png" width="76" height="76" alt="">
</p>

<h1 align="center">Local Charts</h1>

<p align="center">Native Windows charts, stock screening and an economic calendar, with a companion app for Android. Bring your own data feed and keep your workspace on your own devices.</p>

<p align="center">
  <strong><a href="https://github.com/sublogik/local-charts/releases/latest/download/Local-Charts-Setup.exe">Download for Windows x64</a></strong> &nbsp; · &nbsp;
  <a href="android/README.md">Android app</a> &nbsp; · &nbsp;
  <a href="https://github.com/sublogik/local-charts/releases/latest">Release notes</a> &nbsp; · &nbsp;
  <a href="docs/stock-data-sources.md">Connect a feed</a> &nbsp; · &nbsp;
  <a href="docs/privacy.md">Privacy</a>
</p>

![Local Charts on Windows showing one-minute, fifteen-minute and daily candlesticks for the same sample symbol](docs/images/windows-charts.png)

*Screenshots use sample data. The Windows download link always points to the latest stable release.*

**New in 2.0** · Take your charts to an Android phone or a second computer, and keep them in sync through storage you choose. Synced data is encrypted before it leaves your device, and the main PC can stay off. [Sync your devices](docs/device-sync.md) · [Android app](android/README.md) · [Full changelog](CHANGELOG.md)

## Open your first chart

1. Run **Local-Charts-Setup.exe**. It installs for your Windows account and adds **Local Charts** to Start. The installer is unsigned. You can check its SHA-256 against the [release](https://github.com/sublogik/local-charts/releases/latest) before running it.
2. Choose **Yahoo Finance** to try a chart without an API key, or connect your own feed. Enter a ticker and choose a single chart or three linked charts.
3. Pick **Customize** to build your first indicator template, or skip this step. Press **F1** in the app whenever you need setup instructions or keyboard shortcuts.

No Local Charts account is required. Market data availability, delays and fees depend on your provider.

## Set up your workspace

- **Compare intervals or symbols.** Use up to 16 charts in a tab. Link symbols to follow a single stock across intervals, or unlink them to compare tickers. Drag tabs into separate windows. Exit with **Ctrl+Q** to reopen the same windows, tabs and symbols next time.
- **See the sessions you trade.** Switch between regular, extended and overnight hours where your provider has coverage. [Check each feed’s coverage](docs/stock-data-sources.md).
- **Keep studies consistent.** Save multiple [indicator templates](docs/indicator-templates.md), change colors and periods, and apply a set to one chart, selected charts or the entire grid. Daily, weekly and monthly averages can stay on an intraday chart.
- **Annotate the chart.** Paste a [screenshot, text, spreadsheet range or X link](docs/chart-paste.md) with **Ctrl+V**. Fold long posts down to their timestamp and expand them when needed.

## Use your other devices

- **Android.** The [phone app](android/README.md) opens Yahoo Finance and Binance charts by itself. It needs Android 8.0 or newer. The Windows release includes the Android source. [Build the app from source](android/README.md#build-from-source) to try it on your phone.
- **Another Windows computer.** Install Local Charts there and connect its own feeds.
- **Keep them in sync.** Open **Settings → Device sync**. Use a OneDrive, Google Drive or other synced folder, or [your own private server](services/workspace/README.md). Windows computers share watchlists, layouts, drawings and templates. The phone syncs Favorites both ways and shows your other lists and layouts as read-only copies.

Sync is off until you pair two devices. Broker sign-ins and API keys never sync. For Interactive Brokers charts on Android, [connect the phone to your running PC](android/README.md#interactive-brokers-through-your-pc). Schwab, Alpaca and Massive charts stay on Windows. [Set up device sync](docs/device-sync.md)

<p align="center">
  <img src="docs/images/android-chart-light.png" width="264" alt="Local Charts on Android in light mode with sample daily candles, two moving averages and volume">
  <img src="docs/images/android-chart-dark.png" width="264" alt="The same sample Android chart in dark mode with dividend, earnings and split markers">
</p>

## Work across charts

- **Choose a feed once.** In symbol search, open **Feeds**, choose **Primary feed** and optionally set two fallbacks. Type **NVDA** and press **Enter**. Local Charts waits for the first exact ticker in that order. Click a row or use the arrow keys to override the order. Type **IBKR:NVDA** for one search on Interactive Brokers.
- **Organize the right edge.** Open **All tools** (the nine dots). Star the tools to keep handy. Uncheck **Quick access bar** to give the charts more space. The nine dots stay on the bottom bar.
- **Inspect a listing.** Right-click the chart heading or its values to open **Symbol info** and customize the status line. Hover over a wide heading and click **…** for symbol actions. Click the currency above the price scale for available conversions.
- **Pan and zoom.** With **Auto** on, drag horizontally. Drag the price scale to pan freely. Double-click it or click **Auto** to fit the visible bars again. For the former behavior, right-click the price scale and choose **Panning → Always allow free panning**. Use **Apply to charts…** for any selection.
- **Edit indicators together.** In **Indicators**, search for **VRVP** to add Visible Range Volume Profile. Open its settings from the legend, select the destination charts and apply your changes. Use the menu beside the legend arrow to collapse, expand or clear indicators. Clearing asks for confirmation.
- **Pick a group.** In a chart destination list, use the filter to select a symbol on one feed, an interval or a data feed. Shift-click a second row to extend a selection. **Invert selection** swaps checked and unchecked rows. A pinned row keeps the change you already made. Review the count before confirming.
- **Copy drawings.** Focus a chart, press **Ctrl+A** then **Ctrl+C**. Click another chart and press **Ctrl+V**. For precise control, right-click the destination and choose **Paste drawings at → Original dates and prices**. The globe on the drawing toolbar controls synchronization.

[Windows walkthrough](WINDOWS.md#work-with-charts) · [Indicator presets and templates](docs/indicator-templates.md) · [Drawing sync](docs/drawing-tools.md)

## Find stocks

The [screener](docs/stock-screener.md) has 11 editable presets, including one-, three- and six-month momentum, breakouts, pullbacks and high relative volume. Sort a column and select a result to open the stock on your chart. IB Gateway can return up to 50 candidates per scan. You can also screen your own list.

![Windows stock screener with six-month filters, a sortable results table and sample tickers](docs/images/windows-screener.png)

Open **Performance** to compare **1W, 1M, 3M, 6M, 1Y, 3Y and 5Y** side by side. Click a heading to sort. To require two different periods, select an active filter, choose **Add another copy**, set the second period and click **Apply**. Each condition has its own value. A dash means there was insufficient data.

![Performance view comparing seven return periods using sample stocks](docs/images/windows-performance.png)

Applied filters stay above the table. Click a name to open its settings, a value to edit it in place, or **×** to remove it. Use **Shift+F** to search the alphabetical catalog. Type **1.5B**, **300m** or **500K** directly in a money field. **Run** or **Refresh** sends a scan to a provider (or press **Enter** in your custom ticker list). Export and import portable screen templates as JSON without credentials or watchlists, and see entered and exited tickers (`+N / −M`) between scans. The CSV menu lets you filter an existing export or run daily price history through your presets locally.

![Adjusting average daily range in the Windows filter editor](docs/images/windows-filters.png)

**MA distance** ranks stocks by their nearest selected 20, 50, 100 or 200-period simple moving average. Filter by **%** or **$** proximity and choose **above**, **below** or **either side** of the average. See the level, dollar gap and percentage gap across daily, weekly and monthly charts, and click any sidebar MA row to toggle a local moving-average alert (`0.25%` threshold or crossing) evaluated strictly from live regular-session quotes with zero extra provider requests. The watchlist and stock details fold independently.

**Near selected MAs** lets you set one distance for several averages. Choose **Any**, **All**, or **At least** and a minimum number of matches. Sort **Matching MAs** to see which stocks are near multiple levels. **Closest MA** keeps its own selection. You can also scan a compatible watchlist in groups of up to 50 symbols.

![MA distance view with sample prices and colored moving averages](docs/images/windows-averages.png)

## Bring your own data

| Provider | What you need |
| --- | --- |
| Yahoo Finance | No key for supported symbols |
| Crypto & Prediction Markets | Built in, no key required |
| SEC EDGAR | Free, email address only (earnings dates & financials) |
| U.S. Treasury & FRED presets | Free macro presets in **Settings → Custom Sources** (Debt, Rates, TGA Balance, DGS10) |
| Interactive Brokers | IB Gateway or TWS on this PC with read-only API access. **Reserve quote lines (0–50)** lowers the local chart stream limit when another app shares your account |
| Charles Schwab | An approved Market Data application, app key and secret, then Schwab sign-in |
| Alpaca | API key ID and secret |
| Massive (Polygon.io) | API key |

Use a separate feed per chart. Local Charts keeps each provider’s bars separate. See the [connection guide](docs/stock-data-sources.md) for sign-in steps, sessions and limitations.

### Find the right listing

With a chart focused, type a company name or ticker. Use the top row for numeric tickers and the keypad for intervals. For SK hynix, type **000660** and look for **KRX · KRW** on Interactive Brokers, or **000660.KS** on Yahoo Finance. Turn on **Preview** if you want a chart alongside the results. [Search and coverage by feed](docs/stock-data-sources.md#find-a-listing).

### Futures and trading hours

Type **MES** and press **Enter** to open the continuous series when Interactive Brokers offers one. Use the arrow beside the contract count to see listed expiries. **→** expands the list, **←** collapses it and **↑** or **↓** selects a row. Type **MESH7** or **MESH2027** to go directly to a March 2027 listing if it is available. **IBKR:MES** searches just that provider.

The current candle follows the live price of the front contract. Its volume is refreshed from IBKR history, which can be up to 30 seconds old. Live prices depend on your [IBKR market data permissions](https://www.interactivebrokers.com/docs/tws-api/contracts/futures). A chart shows **D** when your login gets that market late. Click **Continuous** beside the symbol to see the available expiries. Looking up the list uses contract details and opens no quote streams.

- **Feeds** controls which providers appear in symbol search. Keep only the feeds you use or choose **Restore defaults**. Your choices are saved on this device. A provider prefix works for a single search even when that provider is hidden.
- **Market session** shows the scheduled phase beside each supported chart symbol. Hover for the market clock, timeline and next change. Click the badge to keep the panel open. Press **Esc** or click outside to close it. A market can be open while your prices are delayed. Use **Chart settings → Status line** to hide the badge.
- A long average needs that many bars of its own timeframe. A recently listed future may have no 200-month average. Hover over the indicator status for missing periods.

![Local Charts on Windows with the MES continuous series and the list of dated contracts expanded over three charts](docs/images/windows-futures.png)

## Economic calendar

Press **Ctrl+Shift+E** or use the calendar button. Open **Filters → U.S. highlights** for CPI, PPI, Fed decisions and minutes, jobless claims and nonfarm payrolls. Pick individual reports, impact levels, countries or categories to build a different view. Use the **Event reminders** bell menu to get local notifications **5, 15 or 30 minutes** before a release (with an optional high-impact filter). Filters and reminders save locally as you change them.

<p>
  <img src="docs/images/windows-calendar.png" width="320" alt="An example week of US economic reports grouped by day with actual, forecast and prior values">
  <img src="docs/images/windows-calendar-filters.png" width="320" alt="US highlights in the calendar filter panel with five report groups selected">
</p>

## Capturing a view

Use the camera menu to copy the **selected chart**, **all charts** in the layout, **the application window**, or **just the right sidebar**. You can also select a region. Right-clicking a chart and choosing **Copy chart image** always targets that chart.

**Include sidebar** is off by default. Turn it on in the camera menu to include the right panels in **Copy window**. The choice is remembered and also applies to its keyboard shortcut. Window and sidebar captures go straight to your clipboard. Check other visible content, including tab names, before sharing. **Copy link** is a separate action that uploads a chart to your chosen image host with permission.

## Shortcuts

| Keys | Action |
| --- | --- |
| **Alt+H** · **Alt+V** | Draw a horizontal or vertical line under the pointer |
| **Alt+T** · **Alt+F** · **Alt+Shift+R** | Select trend line, Fibonacci retracement or rectangle |
| **Letters or top-row digits** | Start a symbol search, including leading zeros |
| **Numpad digits** · **,** | Change the interval on Windows |
| **Ctrl+K** · **/** | Search symbols or open indicators |
| **Ctrl+Shift+S** · **Ctrl+Alt+S** | Copy or save the selected chart |
| **Ctrl+R** | Reload charts and comparisons in this tab |
| **Ctrl+Alt+R** | Save the workspace and restart Local Charts |
| **Ctrl+,** | Open Settings |
| **Ctrl+T** · **Ctrl+W** | Open or close a tab |
| **F1** | Open Help & FAQ |

To change a binding, open **Settings → Keyboard shortcuts**. Click an action, press a combination and confirm **Move shortcut** if another chart action uses it. Press **Esc** to cancel, or restore an individual action or all defaults. To use **Ctrl+Shift+S** for the whole window, select **Copy window** and press those keys. The menu will reflect the new assignment.

[All Windows shortcuts and gestures](docs/windows-shortcuts.md) · [Windows guide](WINDOWS.md) · [Indicator templates](docs/indicator-templates.md) · [Resource use](docs/performance.md)

## Updates and backups

**Upgrading from 1.0.1?** Open **Settings → About → Check for Updates…**. Choose **Download update**, then **Install and exit**. Follow the setup prompts. Setup updates your current installation and keeps your profile.

**Upgrading from 1.0.0?** Use the [Windows installer](https://github.com/sublogik/local-charts/releases/latest/download/Local-Charts-Setup.exe) directly. Close Local Charts and install over the existing copy. Version 1.0.1 fixes a freeze in the update settings.

Open **Settings → About** (**Ctrl+,**) to change how updates work. With no saved preference, Local Charts checks GitHub shortly after startup and every 30 minutes while running. It downloads stable updates in the background, checks the installer against GitHub’s SHA-256 digest and installs a ready update when you exit. The app stays closed.

- Choose **Daily** for one scheduled check per day, even across restarts. Turn off **Check GitHub in the background** for manual checks only.
- Turn off **Download updates automatically** to review each release first. To keep background downloads and choose when to install, turn off **Install updates when I exit**.
- **Restart to update** in the lower-left notice or **About** checks for unsaved scripts, saves the session and reopens the app after setup. Dismissing the notice leaves your update preferences in place.

You can also run the [latest installer](https://github.com/sublogik/local-charts/releases/latest/download/Local-Charts-Setup.exe) over your current installation. Both routes keep your local profile.

Use **Export settings** on the same page to save a JSON file with appearance, chart preferences, favorites, keyboard shortcuts, calendar and screener filters, and templates composed of built-in indicators. **Import settings** asks for confirmation and applies your choices on the next launch. The file leaves out workspaces, watchlists, provider accounts, keys and custom scripts. To share watchlists and layouts with another computer, use [device sync](docs/device-sync.md). Uninstall keeps the profile by default.

## Troubleshooting provider issues

If a broker or data feed is not behaving as expected (for example, Schwab, Interactive Brokers, Alpaca or Massive):

1. Press **F1** and open **Help → Diagnostics**.
2. Choose a duration (**2m**, **5m** or **10m**) and click **Start recording**. Recording stops automatically when the timer ends so it never stays on indefinitely.
3. Reproduce the issue, then click **Copy report** or **Save report…** and paste the Markdown report into a [GitHub Issue](https://github.com/sublogik/local-charts/issues).

API keys, OAuth tokens, emails and local file paths are stripped automatically before the report is copied or saved.

## Privacy

**The developers run no application backend and receive no keys, charts, watchlists or usage analytics.** Layouts and preferences stay in your Windows profile. If you turn on Device sync, the data you select also goes to storage you choose, encrypted so that the storage provider cannot read it. Saved stock API credentials use Windows Credential Manager. Your provider receives the information it needs to serve your requests. External features such as public post previews may contact other services. [See what connects and how to verify it](docs/privacy.md).

## Performance and release notices

[Timing results and repeatable tests](docs/performance-results.md) cover chart loading, session restore, indicator replays, portfolio imports and local storage. [The release notification guide](services/updates/README.md) describes the optional Live channel and how to run its tests locally.

## Build from source

Use the [Windows build prerequisites](BUILDING.md) and run the following in PowerShell at the repository root.

```powershell
.\Build-LocalCharts.ps1 -Share
```

The app is written in Rust. The provider selection build is at `target\share-payload\Local Charts.exe`. For a reproducible list of the installer contents and verification steps, see [Windows packaging](packaging/windows/local-charts.md). The Android app is written in Kotlin and has [its own build steps](android/README.md#build-from-source).

## What changed from DegenView

- **Data and sessions**  Five stock sources, explicit provider choice, US session controls and Gateway activity counters.
- **Workspace**  Windows shortcuts, multiwindow restore, chart grids, collapsible details, indicator templates and pasteable cards.
- **Research**  Named stock screens, local CSV analysis, SEC metrics, multi-timeframe moving-average distances and economic report filters.
- **Workflow**  Type-to-search, a compact symbol picker, configurable shortcuts, private window captures and expanded Pine Studio editing.
- **Devices**  An Android app and optional encrypted sync through your own storage.
- **Windows**  A per-user installer, a local setup guide, settings import and export, and controls for GitHub checks, downloads and installation on exit.

## Credits and license

Local Charts is an independent Windows edition of [DegenView](https://github.com/degenview/degenview/tree/13d3f2c1c64a24619564a94e12fc66f4c7c287d9). Credit goes to the original authors and contributors for the charting engine, drawing tools, Pine runtime and desktop foundation. The December 2026 changes include US stock connections, overnight sessions, chart layouts, screening, indicator templates, annotations, desktop restore and Windows packaging.

Released under [GPL-3.0-only](LICENSE.md), without warranty. The installer includes the corresponding source and license notices. The [bundled fonts](docs/licensing.md) retain their own licenses.
