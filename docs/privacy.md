# Privacy and verification

**The Local Charts developers run no application backend. We receive no keys, charts, watchlists, market data, usage analytics or crash reports.** This applies to the Windows app, the Android app and Device sync. The desktop app runs under your Windows account. There is no Local Charts login, telemetry service or remote account recovery.

[On this computer](#what-stays-on-this-computer) · [Device sync](#device-sync) · [Phone link](#phone-link) · [Android](#the-android-app) · [Connections](#when-the-app-connects) · [Delete your data](#delete-your-data) · [Check it yourself](#verify-independently)

## What stays on this computer

This is what the Windows app keeps. Nothing here is shared with another device unless you turn on [Device sync](#device-sync).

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

## Device sync

Device sync is optional and off until you set it up. You choose the storage: a folder you already sync, or a server you run. We host neither and cannot see that you use it.

**What is shared**

- Between Windows computers: the groups you select from **Watchlists**, **Layouts and drawings** and **Templates**. Saved layouts can contain your images, notes and indicator code.
- From an Android phone: changes to Favorites. The phone reads your other watchlists and layouts but does not change them.
- Never: broker sign-ins, API keys, trading accounts, alert rules, portfolios, the script library or cached prices.

**What the storage can see**

Each change is encrypted on your device with AES-256-GCM before it is written. OneDrive, Google Drive, Cloudflare or your server can see:

- how many files or changes there are, their sizes and when they arrive
- an ID for the workspace, which is also in the file names
- your IP address and, for a folder, your account with that provider
- the server token, if you use a server. It lets a device reach the server but does not unlock your data

They cannot read symbols, names, layouts, drawings or templates. The key is in the **pairing code**. Local Charts never sends the code to the storage. **Anyone who has both the code and access to the storage can read everything in the workspace**, including earlier versions. We cannot recover a lost code.

**What each device keeps**

- Windows keeps the pairing code and server token in Credential Manager. The profile holds the storage location and workspace ID. With a server, the profile's `Cache` folder also keeps the encrypted sync files, so they are downloaded once. After you remove a pairing, those files are deleted. To tell what changed if you join again, the profile keeps a fingerprint (hash) of every item that was in sync, such as layouts, drawings, templates and watchlists, with an ID for the device it came from. For watchlists it also keeps their content as last shared. Before merging shared data, the app may save a copy of its database in the `SyncBackups` folder of your profile. That copy is not encrypted.
- Android keeps the code, token and shared lists in a private file encrypted with an Android Keystore key.
- **Copy pairing code** uses the clipboard. On Windows the app asks for the code to be left out of clipboard history and clipboard sync. Other clipboard programs may still keep it.

[How to set up sync](device-sync.md) · [What a private server stores](../services/workspace/README.md#what-the-server-can-see)

## Phone link

The Windows app can send Interactive Brokers charts to your own phone. This is off until you turn it on in **Settings → Phone**. No server of ours is involved: the phone connects straight to your computer, on your home network or through your own Tailscale.

- **What a phone can read:** prices, their history and symbol search results. It cannot read orders, accounts, positions, files or settings.
- **Who can connect:** only phones you added with a code from that page. A code works once and for five minutes, and you allow each phone on your computer after comparing a number. **Remove** disconnects a phone at once.
- **Where it listens:** only on the networks you pick. A network that Windows marks as public is never used.
- **What is kept on your computer:** the phones' names, a fingerprint (hash) of each phone's key, when each was added and last connected, the names of the networks you picked, and a certificate made on your computer.
- **Copy code** uses the clipboard, with the same limits as **Copy pairing code** above. Until it is used or expires, anyone with the code who can reach your computer on those networks could ask to be added. Allow only a phone that shows the same number.

The connection is encrypted. The app never changes Windows Firewall.

## The Android app

The app works without an account. It uses internet access and can see whether the phone has a network. It asks for the camera only when you scan your computer's code. Pictures are read on the phone and not kept. It has no analytics, ads or crash reporting.

**It connects to**

- `query1.finance.yahoo.com` for Yahoo Finance charts, previews and scans
- `data-api.binance.vision` and `data-stream.binance.vision` for Binance charts, previews and scans
- your own server, if you paired with one. Only HTTPS addresses are accepted
- your own computer, if you added it in **Settings → Charts from your PC**. Interactive Brokers charts and searches go to it and nowhere else. The phone never contacts Interactive Brokers
- Tailscale, only if you sign in to it in the app. After that it connects only while Interactive Brokers charts, a search or the link's settings are open and your computer has a Tailscale address

A price provider receives the symbol, interval and dates for each request, and your IP address. Opening a layout page requests every supported chart on that page. Running the Android Screener requests each supported symbol in the chosen watchlist from its feed, including symbols off screen. Filters run on the phone. List names and layout files stay out of price requests.

When you leave the app, it makes no new connections. A sync upload that has already begun is finished first. The connection to your computer closes about 15 seconds later, or at once when the screen goes off, and Tailscale stops with it. A Tailscale sign-in you began is kept open for up to ten minutes. Links to GitHub open in your browser. If you chose a synced folder, the app that owns the folder makes its own connections.

**Tailscale is optional.** You sign in on Tailscale's own page in your browser, and the app never sees your password. Tailscale then has an entry for this phone in your account, with its name and network addresses, as it has for your other devices. It passes on encrypted data it cannot read when no direct path exists. Its usage logs are turned off in the app, and the app never asks your router to open a port. Signing out in the app removes the keys from the phone, even if you close the app meanwhile: what is left is deleted when it next opens. The entry can stay in your Tailscale account until you remove it there. See [Tailscale's privacy policy](https://tailscale.com/privacy-policy).

**It keeps on the phone**

- Favorites, saved layouts, chart settings, and up to 25 recent symbols
- recent candles for about 64 charts, so they open faster
- the encrypted pairing file and a cache of encrypted sync files, if you paired
- your computer's addresses and this phone's key for it, and the Tailscale keys if you signed in, encrypted with an Android Keystore key. **Remove this PC** deletes them, with the saved Interactive Brokers candles and names, and says so if your computer's key could not be deleted
- the names of the Interactive Brokers markets you picked in search

This is in the app's private storage. Android cloud backup and device transfer are turned off for the app. **Settings → Clear recent searches** clears the recent symbols.

## When the app connects

This section is about the Windows app.

You choose the market data providers. They receive the requests, symbols and authentication needed for their own services. Alpaca uses direct key authentication. Schwab uses its own authorization page and API. Yahoo Finance can be used without a key. Remote providers can see network information such as your IP address.

Symbol search can send queries to providers in the selected scope. Select one venue to narrow the search. The [Nasdaq Trader symbol directories](https://www.nasdaqtrader.com/Trader.aspx?id=SymbolDirDefs) are shared locally by Alpaca, Schwab and Massive. Those public files are downloaded without your ticker query or broker credentials. The economic calendar requests releases for a date range from [biquote](economic-events.md#data). Its country, report, category and impact choices are applied on this computer.

Charts can also request reference data, market calendars, symbol icons and other supporting content. Optional features such as AI tools, external data sources, webhooks, link previews or sharing can send content to the services you select. Their terms and privacy policies apply. A browser or a proxy may have its own history. Windows clipboard history, synchronization, backups and system diagnostics are separate from Local Charts.

Text, spreadsheet and screenshot pastes are handled locally. An X card can calculate its timestamp offline. With permission, the preview request sends a public post URL to `publish.x.com`. No chart or broker credentials are needed. Opening an external link is a separate browser action. You can undo the remembered preview choice in **F1 → Privacy**.

## Delete your data

We hold none of your data, so there is nothing to ask us to delete. To remove it yourself:

- **On Windows,** run the uninstaller and choose **Yes** when it offers permanent deletion. That removes the profile and saved provider sign-ins. If you used Device sync, first choose **Pause sync** and then **Remove pairing** so that Windows forgets the code. A custom data folder must be deleted separately.
- **On Android,** clear the app's storage in the phone's settings, or uninstall the app.
- **In shared storage,** remove the pairing on every device first, because removing a pairing leaves the shared files in place. Then delete the sync folder, and empty the trash of OneDrive, Google Drive or whichever service holds it. For a server, follow [its deletion steps](../services/workspace/README.md#look-after-it).

Deleting a symbol or layout while sync is on removes it from your other devices, but the encrypted history in shared storage keeps the earlier version. To get rid of the history, delete the shared storage as above and start a fresh workspace.

Providers you connected may keep their own records. Use their settings to revoke access.

## Verify independently

To follow the source links on this page offline, extract the installed `Local-Charts-Source.zip` and open `docs/privacy.md` inside it.

1. In **F1 → Privacy**, review **Connection attempts**. It lists recognized destinations from instrumented clients since launch or reset. This view stores only in-memory flags. It omits URL paths, tickers, credentials and exact times. Unknown destinations are grouped as **Other**. This is a convenience view with partial coverage.
2. For an independent check, use [Microsoft TCPView](https://learn.microsoft.com/en-us/sysinternals/downloads/tcpview) or Windows Resource Monitor. Filter by `Local Charts.exe`. Compare the setup screen, one requested chart, then an optional X preview. Short connections may finish between samples. Inspect Gateway separately.
3. Open **Control Panel → Credential Manager → Windows Credentials**. Check the item names without exposing key values. In **Settings → About → Source code**, inspect the adjacent `Local-Charts-Source.zip`.
4. The code paths are [stock destinations](../src/service/net/stock_activity.rs), [Windows credentials](../src/service/keychain/windows_credentials.rs), [provider authorization](../src/service/equity_access/mod.rs), [preview requests](../src/service/annotation/link_fetch.rs), [sync encryption](../src/sync/transport/portable/key.rs), [profile paths](../src/paths.rs) and [the installer allowlist](../packaging/windows/local-charts.iss). On Android, see the [permissions](../android/app/src/main/AndroidManifest.xml), [price requests](../android/app/src/main/java/com/sublogik/localcharts/data/Quotes.kt) and [sync connections](../android/app/src/main/java/com/sublogik/localcharts/sync/Transport.kt). The original upstream project and its separate platform features remain credited in the source. Build the desktop edition using the documented feature flags to check its behavior.

The installer includes a neutral executable, linked guides, this source tree and licensing information. Each user sets up their own providers and market data permissions. Giving someone the installer does not give them access to your feeds.
