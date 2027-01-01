# Local Charts for Android

Follow the markets, keep watchlists and open chart grids on your phone or tablet. It works on its own, with your computer switched off. There is no Local Charts account.

[Get the app](#install) · [Prices](#where-prices-come-from) · [Controls](#using-the-app) · [Sync](#sync-with-a-computer) · [Privacy](#privacy-and-permissions) · [Build it yourself](#build-from-source)

<p align="center">
  <img src="../docs/images/android-chart-light.png" width="264" alt="Sample daily candles with moving averages and volume in the light theme">
  <img src="../docs/images/android-chart-dark.png" width="264" alt="The same sample market in the dark theme with dividend, earnings and split markers">
</p>

## Install

You need Android 8.0 or newer.

1. [Build the APK from source](#build-from-source) and copy it to your phone. The Windows 2.0.0 release does not include a prebuilt APK.
2. Open it. Android may ask you to allow installs from your browser or file manager.
3. Open **Local Charts**. Home starts loading markets immediately. Tap a market or the round search button to open a chart.

The app does not check for updates. To update, install a newer APK over the old one. **Settings → Source and release notes** opens the release page.

## Where prices come from

| Feed | What it covers | Timing |
| --- | --- | --- |
| Yahoo Finance | Stocks, funds, indices, options and futures | May be delayed. An open intraday chart refreshes about every 30 seconds, a daily or longer one about every 90, and any stock chart about every five minutes while its market is closed |
| Binance | Spot crypto | Streams while the chart is open, where Binance is available |
| Interactive Brokers | What your account has, through [your own PC](#interactive-brokers-through-your-pc) | Streams while the chart is open |

A refresh of a Yahoo Finance chart asks only for the latest candles. The whole chart loads again when you open it, after a lost connection, once a trading day, every hour, and when a dividend, split or closed candle has changed. If Yahoo Finance or Binance says it is asked too often, every chart of that feed waits for as long as it says.

Yahoo Finance and Binance need no key. Schwab, Alpaca and Massive charts do not open on the phone. If a synced list or layout contains one, the phone offers to open a supported listing instead. The original is left alone.

To pick a feed for one search, type it first, such as `YAHOO:NVDA` or `BINANCE:BTCUSDT`. Set the usual one in **Home → Settings → Preferred feed**. Search checks recent symbols, Favorites, the Home listings and a few examples. A known match gets a preview. If the exact ticker you typed is different, tap its chart icon for a preview or press Enter to open that exact listing. Use the IBKR tab to search through a paired PC.

## Interactive Brokers through your PC

Your PC sends the charts. It has to be on, with Local Charts open and IB Gateway or Trader Workstation signed in. The phone never connects to Interactive Brokers and has no login for it.

1. On the PC, open **Settings → Phone**, turn it on and choose to add a phone.
2. On the phone, open **Settings → Charts from your PC** and scan the code, or type it.
3. Compare the number on both screens, then choose **Allow** on the PC.

At home this works over your Wi-Fi. To use it elsewhere, install Tailscale on the PC, then sign in to the same account under **Settings → Charts from your PC** on the phone. You do not need the Tailscale app on the phone, and another VPN can stay on.

When prices stop, the chart shows the last prices and their age. Open **Settings → Charts from your PC** to see whether the phone can reach the PC. If the PC is connected but IB Gateway is closed or needs a sign-in, the message below the connection tells you. Charts resume automatically when the feed returns.

## Using the app

### Home

Tap the index name to switch between the S&P 500, Nasdaq Composite and Russell 2000. Tap the plot or the smaller indices to open their five-minute charts. Market hours and the time to the next change come from dated regular sessions supplied for the featured listing. The next opening is left out if the feed supplies only the close.

The **Sector map** compares US sector ETFs. **All sectors** expands seven funds to eleven. The counts below are for the funds with a percentage on the displayed date. **Biggest moves** ranks up to four of the eight stocks named there by the size of their move in either direction. Each change uses the previous session’s closing candle. A missing reference or a split between the two prices leaves the percentage blank.

Below the map, tap one of **My lists** to open it. Scroll to **Set up** to choose Yahoo Finance or Binance, connect your PC or review workspace sharing. The gear in the top corner opens Settings. The floating tray becomes a rail on wide screens.

Tap a tab or slide along the dock and lift on the tab you want. Slide off the dock before lifting to cancel. When you open a chart from a watchlist or layout, **Back** takes you to the list or layout you came from.

On a phone chart, swipe anywhere on the bottom toolbar **left for Watchlist** or **right for Home**. Slide back to the start before lifting to stay on the chart. Dragging on the plot still moves through time. Tap the arrow above the dots or swipe up on it to show the dock. Tap the chart, tap the active Chart tab or press **Back** to hide the dock. On larger screens the side rail stays visible.

### Chart

| To | Do this |
| --- | --- |
| Zoom | Pinch, drag the time scale sideways, or double-tap and drag up or right to zoom in, down or left to zoom out |
| Change symbol | Tap the ticker to search, swipe up on it for the next watchlist symbol, or hold it to choose a feed. On screens with a side rail, swipe the ticker left or right |
| Read prices as percentages or on another scale | Tap the bottom corner where the two scales meet, or hold the price scale |
| Move through time | Drag sideways. Older candles load as you reach them |
| Read one candle | Touch and hold, then slide. Tap to stop |
| Stretch or squeeze prices | Drag the price scale. This turns **Auto** off, so you can also drag up and down |
| Fit prices again | Double-tap the price scale, or tap **Auto** |
| Return to the latest candle | Tap the arrow that appears when you scroll away, or double-tap the chart. Double-tap again to reset the zoom |
| Change interval | Tap the interval and choose a time from the list. The current interval is underlined. You can also slide up on the interval and release at the one you want. With a side rail you can slide sideways too |
| Edit interval shortcuts | Tap the interval, then **Favorites**. Star or unstar the intervals you want to reach by sliding. Tap **Done** to return to the picker. Editing favorites keeps the current chart interval |
| Switch **Regular** and **Extended** hours | Tap the interval and choose a session. The choices depend on the listing and interval. The ruler uses the exchange time zone when the feed supplies dated hours |

Tap the **waveform** on the chart toolbar or open **Chart settings → Indicators**. Turn on Volume, the exponential moving average (EMA) or the simple moving average (SMA). Type a length from 1 to 2,000 to add or change an average. Changes appear on the chart immediately.

Open **Chart settings** with the sliders in the header or, on shorter phones, in the control bar. Choose candlesticks or a line, volume, grid lines, events and a countdown on streaming intraday candles. The same sheet has the star, chart details, reload, full screen and a shortcut to cycle themes. In landscape, the controls move to the header.

Open **Gestures** in **Settings** or **Chart settings** for a quick guide. On a loaded chart, slide three fingers left for the next watchlist symbol or right for the previous one. Slide three fingers up for a longer favorite interval or down for a shorter one. Lift to apply the preview or slide back to cancel. Tap with four fingers to enter or leave full screen. If your phone uses those gestures, use the ticker, interval picker and full screen control instead.

**Price scale** offers regular prices, percent change, an index starting at 100 and logarithmic prices. The first visible close is the reference. The chart uses regular prices while that reference is zero or a logarithmic scale would include nonpositive prices. You can invert any scale and choose whether moving averages affect the automatic fit.

In **Settings → Appearance**, follow the system or choose Dark, Light or Outdoor daylight. The color-blind option gives rising candles hollow bodies. The left-handed option moves the price scale, symbol and interval controls and floating buttons to the left.

### Watchlist

Tap the sliders next to the filter to open **Watchlist appearance**. Toggle logos, symbol descriptions, mini charts, last prices and daily percentage changes independently. For a compact list, hide logos and descriptions. Dates and feed warnings still appear when needed. These choices apply to this phone, including lists from your desktop. Tap **Restore defaults** to show all five again.

The percentage is the change since the close of the session before. The day of futures and currency pairs opens the evening before, at 18:00 and 17:00 in New York. The percentage stays blank where that close is not known. On an intraday chart with longer hours than the regular ones it is blank until you touch a candle, and then carries the interval it is of, such as `5m`.

Your PC follows up to eight IBKR listings for one phone at a time. If more rows are on screen they take turns, and a row that waits keeps its last price and says of when it is.

Tap the star on a chart or a search preview to add a symbol. Tap **+** in Watchlist to search for another one. The filter narrows the current list. A clock beside the symbol means prices may be delayed. A past session shows its date. Touch and hold a row to select several, then remove them or choose **Open charts** to see them side by side.

### Screener

Open **Screener** from Home or the top of Watchlist. Pick Favorites or a synced list. In **Filters**, set any minimum or maximum for price and daily percentage change. Leave a field empty to remove its limit. Price limits use each listing’s own currency.

Tap **Run** for a snapshot of that list. The phone checks up to eight listings at once. Missing prices and unavailable symbols are counted separately. A missing previous close leaves the change blank and excludes the listing from percentage filters. Prices can be delayed. Each row shows the time of its latest five-minute bar.

In **Filters**, drag either end of a range or tap a value to type an exact limit. The bars show how the scanned listings are distributed. The price distribution appears when the listings share a currency. **Apply** narrows or widens the results without requesting prices again. **Clear** removes the limits from the form. Tap **Apply** to confirm.

Tap **Symbol**, **Last** or **Change** to sort, then tap again to reverse the order. Tap a match to open its chart. Swipe the ticker to step through the matches in your chosen order. **Back** returns to your results and resumes an unfinished scan. **Stop** keeps partial results. Run again to refresh them.

### Layouts

The **On device** and **Desktop** tabs show saved layouts. Each card previews the first four charts at most. Open a card to see all its charts. A layout holds up to 64 charts and shows up to eight per page. Tap a chart to open it. Touch and hold to select several and change their interval or session together. You can save up to 100 layouts on the phone.

Layouts from your computer open as previews. Changing one never changes the original. Choose **Save on this phone** to keep your version.

The app is in English, French, German, Spanish, Polish, Russian, Hindi, Simplified Chinese and Traditional Chinese. On Android 13 or newer you can choose one in **Settings → Language**. Otherwise it follows the phone.

## Sync with a computer

**In development.** The released Windows 2.0.0 and earlier phone builds use a different setup. See the [device sync guide](../docs/device-sync.md) for the matching builds and current limits.

1. On your phone, open **Settings → Device sync**. If needed, select **Add your PC** and scan the code from the PC. You can reuse a PC you already paired for charts.
2. On the PC, go to **Settings → Device sync**, allow the phone and review which categories to share.
3. On your phone, tap **Check workspace**. Review the counts before you choose **Merge and sync**. Cancel leaves your lists unchanged.
4. Keep Local Charts open on both devices for changes to travel. Choose **Sync now** to check immediately. To stop transfers on the phone, choose **Pause sync**.

The phone stores a local copy and can keep edits while the PC is asleep. In **Watchlist**, choose a shared list and use **+** to add a symbol. Select rows and choose **Remove** to remove them from that list, or tap the star to copy them to Favorites. To rename a shared list, open **Watchlist appearance** and choose **Rename watchlist**. Editing every type of shared item on the phone is still in development.

## Privacy and permissions

The app uses internet access and sees whether the phone has a network. It asks for the camera only when you scan your PC's code. It has no analytics, ads or crash reporting. It connects to:

- `query1.finance.yahoo.com` for Yahoo Finance charts
- `data-api.binance.vision` and `data-stream.binance.vision` for Binance charts
- your own PC, if you add it, and Tailscale, if you sign in to it

Home requests a fixed set of public symbols from Yahoo Finance as you scroll, including on first launch. Watchlist, Layouts and search request previews for visible listings. When you run the Screener, it requests each supported listing in the chosen watchlist from its feed, including rows off screen. Each public feed receives the symbol, interval and dates of its requests and your IP address. It can see which of its symbols you view or scan. List names and layout files stay out of quote requests.

The phone never sends an unrecognized search prefix to a public feed for a preview. The IBKR tab sends a search to your paired PC. Only that PC supplies IBKR prices. A saved, offline or failed quote cannot fill a live preview. The full chart can still show saved candles with a warning.

Everything the app saves is in its private storage. Pairing details are encrypted with a key held by Android Keystore. Android's cloud backup and device transfer are turned off for this app, so nothing moves to a new phone by itself.

**To delete it all,** open the phone's own settings, find Local Charts under Apps and clear its storage, or uninstall the app. Copies on other devices remain there. See [deleting your data](../docs/privacy.md#delete-your-data).

## Build from source

You need:

- JDK 17 or newer
- Gradle 8.13 or a later 8.x. This build was checked with **8.14.6**
- The Android SDK with platform 36 and build tools 35.0.0. Point `ANDROID_HOME` to it, or set `sdk.dir` in `android/local.properties`

There is no Gradle wrapper in the repository, so [install Gradle](https://gradle.org/releases/) and use the `gradle` command. Keep the whole repository checked out: the app reads its version from `packaging/windows/VERSION`. From the `android` folder, run

```sh
gradle :app:testDebugUnitTest
gradle :app:assembleDebug
```

The debug APK is `app/build/outputs/apk/debug/app-debug.apk`. It installs beside the released app and keeps separate data.

With a phone or emulator connected, `gradle :app:connectedDebugAndroidTest` runs the tests that need a device.

For just the offline chart controls, use a clean, unpaired debug profile. The layout test uses synthetic prices. Pass `-Pandroid.testInstrumentationRunnerArguments.pictures=1` to save its captures in the debug app’s cache. On a physical phone, pass `-Pandroid.testInstrumentationRunnerArguments.performance=1` to include the 10,000-bar pan and zoom benchmark.

```sh
gradle :app:connectedDebugAndroidTest \
  -Pandroid.testInstrumentationRunnerArguments.class=com.sublogik.localcharts.ui.FastTabsTest,com.sublogik.localcharts.ui.ChartLayoutTest,com.sublogik.localcharts.ui.ChartInteractionTest
```

A release build needs the [built-in Tailscale library](tailnet/README.md) first. A debug build works without it, on the home network only.

Gradle compares every library and plugin it uses with `gradle/verification-metadata.xml`. After changing a version, run
the tasks above with `--write-verification-metadata sha256` and review what it adds. It adds the `aapt2` file of your own
system only: add the other two from the `.sha256` files beside them on Google's server.

For a release build, run `gradle :app:assembleRelease`. It writes `app/build/outputs/apk/release/app-release-unsigned.apk`, which Android will not install until you sign it with [apksigner](https://developer.android.com/tools/apksigner) and your own key. Keep the key outside the repository. A build signed with a different key cannot update the released app. You would have to uninstall that first, which deletes its data.
