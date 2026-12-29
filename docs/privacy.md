# Privacy and verification

**The Local Charts developers run no application backend. We receive no keys, charts, watchlists, market data, usage analytics or crash reports.** The desktop app runs under your Windows account. There is no Local Charts login, telemetry service or remote account recovery.

## What stays on this computer

- The profile in `%LOCALAPPDATA%\Local Charts` holds layouts, drawings, screenshots, indicator templates, watchlists, preferences and cached data. An earlier IB Charts profile is reused if present. These files may contain private information. Keep the directory out of shared folders.
- On Windows, saved Alpaca, Schwab, Massive and IBKR Desktop credentials use the operating system's Credential Manager. The stock connectors use the names `LocalCharts.Alpaca`, `LocalCharts.Schwab`, `LocalCharts.Massive` and `LocalCharts.IbkrDesktop`. A local account or program operating with access to your Windows session may be able to use your saved credentials.
- The Schwab access token is kept in memory. The approved app's credentials and refresh token can be stored for reconnecting. Remove the saved authorization with **Forget**. Revoke provider access separately if necessary. Do not send sign-in links or screenshots containing codes to anyone.
- IB Gateway handles the brokerage login itself. Local Charts saves connection preferences. Use the read-only socket API on your own computer. Keep that socket private.
- The uninstaller keeps your profile by default. In an interactive uninstall, choosing Yes to permanent deletion also removes the active standard profile, including charts and drawings, plus saved Local Charts sign-ins for supported data providers. A custom data folder and unrelated credentials are outside this cleanup. Silent uninstall and updates preserve settings.
- **Settings → About** exports selected preferences as a local JSON file. It includes user-defined template names, indicator choices, keyboard shortcuts, and calendar and screener filters. Importing a backup leaves your snapshot privacy choices and update permissions on this device as they are. It omits workspaces, credentials, symbol lists, SEC contact details and templates using custom script source. Treat the file as personal.
- **Settings → About** controls GitHub checks, automatic downloads and installation on exit. With no saved choice, the app checks GitHub shortly after startup and every 30 minutes while running. It downloads stable releases and installs a verified update when you exit, leaving the app closed. **Daily** keeps the last check across restarts. Turn off **Check GitHub in the background** to make checks manual. **Restart to update** explicitly requests installation and reopening.
- Choosing **Live** in **Settings → About** opens a connection to `local-charts-updates.sublogik.workers.dev`. Cloudflare receives the normal network connection details, including your IP address, which can be used for rate limiting. The service sends the public Windows version number. The app sends no account, profile, device ID or chart data to the service. Choose **5 min**, **30 min**, **Daily** or manual checks to disable this connection.
- IBKR holds a limited number of recent chart previews in memory. **Keep chart previews on this device** is off by default. If enabled, the local candle cache can also contain up to 300 timestamped opening, high, low and closing prices per preview. The app stops displaying a preview after three days. Turning storage off stops reuse of the on-disk previews. Clear the cache to delete them.
- Update checks request public release metadata. Downloads go to GitHub and its release asset hosts. These hosts receive normal request information, including your IP address. Update requests contain no settings, keys, watchlists or charts. [Update preferences](../src/host/update/desktop/mod.rs) · [Downloads](../src/service/update/desktop/mod.rs) · [Backup fields](../src/store/preferences.rs).

### Screen captures and sharing

**Copy selected chart**, **Copy all charts**, **Copy window** and **Copy sidebar only** use the Windows clipboard. The window capture omits the right sidebar unless you enable **Include sidebar**. A keyboard shortcut uses the same switch. Other visible text, including annotations and tab names, can still be in the picture.

**Copy link** is an upload. The chart image goes to your chosen host after you authorize it. The host controls access and retention. See [snapshot sharing](snapshots.md#consent-and-privacy).

## When the app connects

You choose the market data providers. They receive the requests, symbols and authentication needed for their own services. Alpaca uses direct key authentication. Schwab uses its own authorization page and API. Yahoo Finance can be used without a key. Remote providers can see network information such as your IP address.

Symbol search can send queries to providers in the selected scope. Select one venue to narrow the search. The [Nasdaq Trader symbol directories](https://www.nasdaqtrader.com/Trader.aspx?id=SymbolDirDefs) are shared locally by Alpaca, Schwab and Massive. Those public files are downloaded without your ticker query or broker credentials. The economic calendar requests releases for a date range from [biquote](economic-events.md#data). Its country, report, category and impact choices are applied on this computer.

Charts can also request reference data, market calendars, symbol icons and other supporting content. Optional features such as AI tools, external data sources, webhooks, link previews or sharing can send content to the services you select. Their terms and privacy policies apply. A browser or a proxy may have its own history. Windows clipboard history, synchronization, backups and system diagnostics are separate from Local Charts.

Text, spreadsheet and screenshot pastes are handled locally. An X card can calculate its timestamp offline. With permission, the preview request sends a public post URL to `publish.x.com`. No chart or broker credentials are needed. Opening an external link is a separate browser action. You can undo the remembered preview choice in **F1 → Privacy**.

## Verify independently

To follow the source links on this page offline, extract the installed `Local-Charts-Source.zip` and open `docs/privacy.md` inside it.

1. In **F1 → Privacy**, review **Connection attempts**. It lists recognized destinations from instrumented clients since launch or reset. This view stores only in-memory flags. It omits URL paths, tickers, credentials and exact times. Unknown destinations are grouped as **Other**. This is a convenience view with partial coverage.
2. For an independent check, use [Microsoft TCPView](https://learn.microsoft.com/en-us/sysinternals/downloads/tcpview) or Windows Resource Monitor. Filter by `Local Charts.exe`. Compare the setup screen, one requested chart, then an optional X preview. Short connections may finish between samples. Inspect Gateway separately.
3. Open **Control Panel → Credential Manager → Windows Credentials**. Check the item names without exposing key values. In **Settings → About → Source code**, inspect the adjacent `Local-Charts-Source.zip`.
4. The code paths are [stock destinations](../src/service/net/stock_activity.rs), [Windows credentials](../src/service/keychain/windows_credentials.rs), [provider authorization](../src/service/equity_access/mod.rs), [preview requests](../src/service/annotation/link_fetch.rs), [profile paths](../src/paths.rs) and [the installer allowlist](../packaging/windows/local-charts.iss). The original upstream project and its separate platform features remain credited in the source. Build the desktop edition using the documented feature flags to check its behavior.

The installer includes a neutral executable, linked guides, this source tree and licensing information. Each user sets up their own providers and market data permissions. Giving someone the installer does not give them access to your feeds.
