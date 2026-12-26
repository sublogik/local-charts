# Local Charts on Windows

Run **Local-Charts-Setup.exe** and open **Local Charts** from Start. The installer runs under your Windows account. Choose a feed and ticker, or choose **Customize** to set up one or more [indicator templates](docs/indicator-templates.md) first. You can skip customization and change the charts later. Press **F1** to reopen instructions. The installed app includes its source and [license](LICENSE.md).

This is an independent edition of [DegenView](https://github.com/degenview/degenview), based on `13d3f2c1c`. Changes from December 2026 include US session handling, overnight feeds, custom layouts, indicators, the screener and [chart annotations](docs/chart-paste.md).

## Build and run

Install Rust and the native Windows build tools listed in [BUILDING.md](BUILDING.md). From PowerShell in the repository root, run

```powershell
.\Build-LocalCharts.ps1 -Run
```

The personal executable is `dist\Local Charts.exe`. Once built, open it directly. On a busy machine use `.\Build-LocalCharts.ps1 -Jobs 1`. For a provider-neutral build use `.\Build-LocalCharts.ps1 -Share`. See [Windows packaging](packaging/windows/local-charts.md) to reproduce the installer.

Both editions use the same per-user profile in `%LOCALAPPDATA%\Local Charts`. The app reuses an earlier profile if present. Only the personal build opens the three-chart NVDA desk and selects the usual local paper Gateway port on a new profile. The shareable installer leaves the provider choice to each user. Open the installed app from **Start → Local Charts**. Saved settings and tabs take precedence after the first run. Open **Settings → About** for **Check for Updates** or enable **Check GitHub daily**. Choose **Download update**, then **Install and exit**. Confirm the installer after the windows close. Updates retain your profile.

**Export settings** and **Import settings** on the same page handle appearance, time zones, chart and drawing preferences, favorites, screener filters and templates made with built-in studies. Import asks for confirmation and takes effect at the next launch. You can undo a pending import. Template names and configured indicator inputs are in the JSON. Keep the file private. Back up your workspace separately. Uninstall keeps your settings unless you explicitly request removal.

## Windows and tabs

Use **Ctrl+T** for a new tab. Drag a tab out of the strip to give it its own window, or right-click the tab to move it. Each chart can keep its own symbol, feed, interval and studies.

- **Exit the app** with the × in the upper-right corner of a chart window, **Alt+F4**, **Ctrl+Q**, or **Exit Local Charts** on a tab's right-click menu. The next launch restores all the chart windows, their tabs in order and the selected tab in each window. If the display arrangement has changed, windows open on the current main display.
- **Close one tab** with the × on that tab or **Ctrl+W**. To remove one window when several are open, right-click a tab and choose **Close This Window**. Intentionally closed tabs stay closed. Settings and other temporary dialogs do not reopen.
- **Change candle colors** on the start page or in **Chart Settings → Appearance**. New installations of the shareable build use filled **Green & red** candles. The personal layout uses **Hollow gray** on black. Changing candle colors leaves your indicators alone. Saved charts and a chosen default chart template keep their own look.

## Keyboard shortcuts

Press **F1** and search for **shortcuts** for the chart reference. A line uses the chart under your pointer, even if another chart was selected. Away from the plot, the same shortcut selects the tool for your next click.

| Shortcut | Action |
| --- | --- |
| Alt+H · Alt+V | Horizontal line · vertical line |
| Alt+C · Alt+J | Crossline · horizontal ray |
| Alt+T · Alt+F · Alt+Shift+R | Trend line · Fibonacci retracement · rectangle. Click two points. |
| Ctrl+Alt+H | Hide or show drawings |
| Ctrl+Z · Ctrl+Y | Undo · redo |
| Ctrl+K · / | Search symbols · open indicators |
| Alt+R · Alt+I | Reset the view · invert the price scale |
| Alt+P · Alt+L | Toggle percentage · logarithmic scale |

## Help and resource use

Press **F1** on a chart or click **Help**. Search for a provider, “overnight”, “eight charts”, “volume profile” or “screener”. Each article has a shortcut to the corresponding settings, picker or screen.

On Windows, **F1 → Diagnostics** shows this process's CPU, RAM, peak RAM and private memory. Leave it open for one second for a CPU reading. RAM includes shared pages in the working set. Private memory counts committed private pages, including ones Windows has paged out. The meter stops sampling when you leave Diagnostics.

For a single PowerShell reading with Help closed, run `.\Measure-LocalCharts.ps1 -Seconds 5`. Add `-IncludeGateway` to see the shared Gateway process separately. [Resource use](docs/performance.md) explains the counts and how to compare measurements.

## Choose a stock feed

Use the provider button beside the ticker to switch a US stock between **Interactive Brokers**, **Charles Schwab**, **Massive (Polygon)**, **Alpaca** and **Yahoo Finance**. Click **Market Data** for setup. The [provider guide](docs/stock-data-sources.md) covers personal credentials, coverage and refresh limits. Schwab and Massive use REST polling. Each user connects their own data locally.

## Connect your own Gateway

1. Sign in to your local IB Gateway or Trader Workstation. Enable socket API access on localhost and use the read-only API setting. Do not forward the port.
2. Match the port in Settings → Market Data → Interactive Brokers. Use the port shown by the running program. Common ports are 4002 for paper Gateway, 4001 for live Gateway, and 7497 or 7496 for TWS.
3. Pick Interactive Brokers in symbol search. Data can be delayed, frozen or unavailable depending on permissions and the market. A successful connection does not establish real-time entitlement. No brokerage login belongs in this repository.

On a US stock intraday chart, the session control by the time axis selects regular, extended, 23h or 24h. Extended covers 04:00–20:00 Eastern on a full trading day. The 24h view starts at 20:00 the preceding evening. Weekend trading is excluded. The exchange calendar handles holidays and short days. The 24h view requires overnight data for the extra hour. See [feed details](docs/interactive-brokers.md).

## Work with charts

- Use the grid icon beside the layout name for the 55 arrangements from one to sixteen charts. The count picks the default shape. Each miniature picks that exact arrangement. Adding panes copies the focused market. Drag seams to resize.
- Switch **Sync symbol** off to change one chart independently. Switch it on to follow one ticker. **Sync timeframe**, **Crosshair**, time position and zoom are independent controls. The initial layout links only ticker and crosshair.
- 8, 12 and 21 EMAs use the current interval. Simple averages use 20 (purple), 50 (yellow), 100 (white) and 200 (green) closes on each fixed daily, weekly and monthly interval. A monthly 200 needs at least 200 monthly bars. Insufficient history leaves a missing value. A distant average may be outside the zoomed price range. Turn off **Scale price chart only** to fit all overlays.
- Session VWAP uses HLC3 and a 20:00 New York trading-day boundary. The visible profile spreads each bar's volume across the price levels in its range, split by candle direction. Its 24 rows are an estimate from bars, not tick-by-tick trade classification. Toggle it in chart settings under Indicators.

## Screen stocks

Open **Screener** next to **Indicators**. Choose **KK_6M**, **KK_3M**, **KK_1M** or another preset and press **Run**. The first screen defaults to the chart's feed. After that it remembers its own source. Search the results by ticker or company name without fetching again. Select a result to open it with the screen's source in the focused chart. [Preset rules, formulas and data limits](docs/stock-screener.md) explain what is covered. A Gateway screen can return up to 50 candidates before the local tests.

## Keep personal data local

Share only the installer. It includes the license, notices and corresponding modified source. Each person needs their own login, market data rights and local setup. Keep your Gateway session, credentials, app profile, responses, chart history and logs private. Review the [IBKR data FAQ](https://www.interactivebrokers.com/docs/market-data/faq) and your own agreements. [Privacy and verification](docs/privacy.md) explains what leaves the computer when a provider or optional service is used.
