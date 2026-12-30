# Stock screener

Open **Screener** from the toolbar, the right sidebar or **All tools**, or press **Ctrl+Shift+F**. The screener starts docked beside the chart and remembers where you last used it. Select it again to hide it when docked. Pick a source and a preset, then press **Run**. Editing criteria clears the results. Run again when ready. Use **Stop** to keep partial results. **Reset** restores the current preset only. Click a threshold to edit it in place. Press Enter to commit or Escape to cancel. Each preset remembers its own edits. **Extended hours** adds premarket, after-hours and relative volume at the same time of day when the data are available.

Click a column heading to sort. Enter a company name or symbol in the search field to narrow the table. Docked beside the charts, click a result to open it in the active chart. **Sync symbol** carries that choice to all linked charts. With the switch off the other tickers stay put.

## Choose where it opens

The app has one screener, shown in one place at a time. A running scan, the results, filters, sort order, scroll position and selection go with it. Closing it, switching tabs or minimizing a window never stops a scan. Only **Stop**, a changed request or quitting the app does. Results stay in memory, and a restart never starts a scan. The column you sort by moves next to **Change** when it would be out of view.

- **Docked in a chart tab.** Drag the left edge to resize it, or press **←** and **→** while the edge has the focus. Double-click the edge for the usual width. The two-part switch in the header chooses between **Show beside the charts**, which makes the charts narrower, and **Show over the charts**, which covers part of them. A narrow dock has the same choice, and **Extended hours**, in the **…** menu. In a window with too little room for both, it covers the charts until there is room again. **Shift+M** covers all of the charts for a moment. Press it again or press **Esc** to go back. If the screener hides the charts when you open a row, it steps back so that you see the chart. In a very small window it closes, and its results are there when you open it again.
- **In its own tab.** Select the arrow in the docked screener. **Rows open in** picks the chart tab that results go to: the chart used last, a specific tab of any window, or a new one. If the chosen tab is closed, the chart used last takes over, also after a restart. When the screener has a window to itself, new chart tabs open in the window with your charts. **Open in chart tab** docks the screener again and asks which tab when there are several.
- **In a separate window.** Choose it in the **…** menu or in the bar of its own tab. Closing that window closes the screener. The app and your charts stay open.

In a tab or window of its own, a click selects a row, and the arrow keys move the selection. Double-click the row, press **Enter** or choose **Show on chart** to change the chart and bring its tab forward. If that chart is already on screen in another window, the screener keeps the focus. Docked, one click changes the chart at once, and the arrow keys open each row they reach while the charts are in view. Rows of a CSV file work the same way, one at a time and without the menu below. Right-click a row of a scan for **Show on chart**, **Open in new chart tab**, **Add to this layout** (or the name of the chart tab it goes to), **Flag** and **Copy ticker**.

The keyboard belongs to the side you pressed last. Press inside the docked screener to use its shortcuts, or on a chart to return to the chart's. **Esc** closes one thing at a time in the screener and then hands the keyboard back. It never closes the screener.

## Keep several screens

Press **Ctrl+S** in the screener and name your screen. **Replace** updates an existing name. Press **.** to reopen one or **Shift+N** to start a new one. Each screen stores filters, columns, moving-average choices and the table or heatmap view on this computer. Your source and ticker list stay separate. Run the scan again to get current values.

Select the star beside a screen name or hover over a preset and select its star to pin it under the screener header. Click a pin to reopen the screen. Hover over its star and click the **×** to unpin it. **Rename screen** follows the saved screen's pin. Deleting a saved screen also removes its pin. Pins stay on this computer.

Search **Add filter** by name, abbreviation or period. For example, **SMA 200D**, **Doji** and **Return 1W** open a filter with that setting ready to edit. Use **Apply** to confirm. Search **Add column** for another field from the existing results.

For **Candlestick pattern**, choose a daily, weekly or monthly interval. The menu shows a small example of each pattern. Hover to enlarge it. The example below the field shows how many bars the detector needs, including any preceding trend. These illustrations use no quote data. If the security has too little history, the scanner leaves that reading unavailable.

Use **Shift+C** to add a column and **Shift+M** to maximize the results. **Ctrl+Z** and **Ctrl+Y** step through editing changes. To flag several rows, select them with **Ctrl+click** or **Shift+↑ / ↓**, then press **Alt+Enter**. See [Windows list shortcuts](windows-shortcuts.md#lists-screens-and-alerts).

**Flash changes** in the column menu briefly highlights increases and decreases after two completed runs of the same provider scan. This optional comparison works by ticker. It skips missing values, partial runs and local files. Enabling it never starts another scan.

Choose **Heatmap** for a map of the filtered results. Size tiles equally or by volume, price times volume or market cap. Each page uses a compressed scale so a large company cannot crowd out smaller ones. If any weight on a page is missing or only a lower bound, all tiles on that page use equal areas. Choose the color metric and switch between red/green and purple/gold. Color indicates the sign, or the side of 1× for relative volume. Missing readings show a dash. Hover for details. **Closest MA** shows the distance in percent and includes the level and dollar gap on hover. Larger tiles also show the average’s name and dollar gap. Selection, flagging and chart shortcuts work the same as in **Table**. Use the table heading to change the sort.

Use **Export screen** and **Import screens** in the saved screens menu to share a JSON template. A single imported screen opens in its saved section with its columns, sort, moving averages and view settings. If a different screen already has the same name, the import gets a numbered name. Reimporting the same template reuses its entry. The chosen feed, watchlist, ticker lists and credentials stay on this computer. Importing a template makes no requests.

## Scan a watchlist

1. Choose the data provider. In the menu beside it, choose **Watchlist**. The sidebar’s selected list is offered first. Pick any other local list by name.
2. Check the eligible and skipped counts. Only US stocks and funds saved on the selected feed with a supported ticker are eligible. Duplicates, derivatives, other markets, other providers and portfolio cards are skipped. Hover over the preview to see the exact symbols.
3. A watchlist does not supply market caps. **Run** stays disabled while a market cap filter is active or no eligible stocks are available. Choose **Remove market cap filter** when appropriate, or use **Custom** with explicit values to retain a cap requirement.
4. For lists with over 50 eligible stocks, choose a range such as **1–50**. Press **Run** for each range you want to check. No other range starts automatically. Opening the menu and reviewing a list use no broker requests.

## Compare scans

After two completed manual scans of the same feed, filters and universe, hover over the **+ / −** counts beside the screen name. **Entered** means a previously failing stock passed. **Exited** means a previously passing stock definitively failed. The **?** count shows matches without a reliable result on the other pass, including changes to the broker’s shortlist and missing required history, extended-hours data or filing values. Hover over **Unavailable** at the bottom to see affected tickers. Stopped scans and provider refusals do not replace the last completed comparison. Comparisons stay in memory for the 32 most recently used scan configurations and cover provider scans only.

## Edit a filter

Choose **Add filter** or press **Shift+F**. Search by name or abbreviation, or browse alphabetically in the sidebar. Select a field, set its comparison in the adjacent editor and click **Apply**.

Applied filters stay above the results even when the sidebar is closed. Click a name to change the period or condition. Click a single amount to type a new threshold, then press Enter to save or Escape to cancel. Select **×** to remove one condition or **Reset** to restore the current preset. Use **Run** or **Refresh** when you are ready to fetch results.

- **ADR** counts trading days. For RSI, ATR, moving averages and other compatible studies, **Interval** selects daily, weekly or monthly candles. **Length** counts candles. The latest incomplete candle is included. The calculation uses calendar weeks and months, including holiday-shortened weeks.
- **Amounts** accept K, M, B and T in either case, including fractional values. In the native market-cap and price-times-volume fields a bare number means millions of USD. In a CSV, unsuffixed values are in the original column units.
- **MA distance** shows all 12 levels with gaps. The SMA menu chooses which levels can win the Closest MA column. Sort by Δ % or Δ USD for absolute proximity. Red and green indicate the side of the level. A dash means missing history.
- **Near selected MAs** starts with the levels checked in the SMA menu. Pick daily, weekly or monthly averages, set a percent or dollar distance, and choose either side, above or below. Choose **Any**, **All** or **At least** with a minimum count. Only levels with enough history count. If daily levels already satisfy **Any** or the requested count, missing monthly history leaves gaps in the table and the match stays visible. Separate **MA distance** rules still have to pass individually. **Matching MAs** shows the count, nearest qualifying level and signed gaps. Sort it by proximity or hover to see every match. The **Closest MA** ranking stays independent after you apply the filter. Saving or exporting the screen preserves the selected levels, match rule and **Matching MAs** sort.
- **Fundamentals** use an optional SEC contact configured in Market Data. Some valuations also depend on corporate actions. Missing statements, growth baselines and estimates are never assumed to be zero. An active condition excludes a row without a usable value.

## Compare periods

Choose **Performance** to see the percentage change over **1W, 1M, 3M, 6M, 1Y, 3Y and 5Y**, ordered from shortest to longest. Select a heading to sort. Each return uses the latest regular-session price and the close on or just before the reference date. Missing history appears as a dash. These are price changes based on the supplied bars, with no separate dividend calculation.

![Seven side-by-side returns in the Windows screener with synthetic stock prices](images/windows-performance.png)

To keep the six-month filter and add a second one, select **Return 6M → Add another copy**. Choose **1M**, set the threshold and click **Apply**. Both thresholds must pass. Edit or remove either without changing the other. Choose **Custom** for a different number of weeks or months. You can also compare compatible studies at different lengths or intervals, such as a 20-day and 50-day SMA or daily and weekly RSI. An exact duplicate is disabled.

The seven standard columns reuse daily history already requested for the screen and moving averages. They do not need seven quotes. A short price history can still show every period it covers. A required filter with no usable reading excludes the stock.

## Local files

Open **CSV → Screener export** for a comma-separated UTF-8 file with one row per stock and a Symbol or Ticker heading. All other headings become filters, including sector, exchange, analyst rating, target price or future earnings. Numbers, ISO dates and text are detected from populated cells. Use a vertical bar between alternative text values. The limit is 50,000 symbols, two million cells and 64 MiB of field contents. Files are snapshots. Only the supplied fields are available.

```csv
Symbol,Sector,Market cap,Next results,Rating
EXM,Technology,1.5B,2027-02-03,Hold
```

Open **CSV → Daily history** to calculate native studies on up to 50,000 symbols with up to 25,000 daily bars each. Group by ticker, with one row per date in ascending order. Use consistent USD prices and supply market cap in dollars when filtering on it. The last populated value for that ticker is used even if the final row is blank. Remove the cap filter when that column is absent. Use enough history for the selected lookbacks. Intraday and SEC filters require other data. **Run** rereads the file until you close it. The file path stays in memory only.

```csv
symbol,date,open,high,low,close,volume,market_cap
EXM,2026-04-13,42,44,41,43,2000000,1.5B
EXM,2026-04-14,43,45,42,44,2300000,1.6B
```

Local screening sends no broker requests. Selecting a result can request its chart from the selected provider. Only use files that you are permitted to use.

## Coverage

- **Interactive Brokers → US stocks** asks the signed-in Gateway for US corporate shares on major exchanges. An [IBKR scanner subscription](https://www.interactivebrokers.com/docs/tws-api/doc/market-scanner/understanding-market-scanners) supplies at most 50 contracts per scan. The app releases it after the first batch. A full result set may omit other matches. The ratio below the table counts checked candidates, including symbols with no usable data. With few or no matches, try another preset or use a list.
- **Custom** evaluates the specified symbols with the selected provider's own data. Separate lists are kept for each provider. Use at most 50 tickers, separated by commas or spaces. Supply current market caps in millions as `ABC:450 XYZ:1900` or set the minimum cap to zero. Only the ticker goes to the provider. When the provider supports only regular hours, leave extended hours off.
- IBKR screens apply the cap in millions on the server. A displayed **≥ 300M** means the stock cleared that filter. Only explicit list values are shown as exact caps. The API's own ranking, rounding, sessions, exchange coverage, splits and history can produce different results from another website.
- Runs are manual. Quote histories may be delayed or frozen. The time below the table is the start of the scan in New York. The Date column identifies the regular trading day of each quote. The app ignores price data older than the most recently closed session, allowing a 15-minute reporting delay. It keeps each screen's bars in memory for up to 60 seconds for reuse and does not publish results.

## Presets

All presets start with a $2 minimum price, a $300 million market-cap minimum and a regular-session price times volume above $2 million. The controls use USD. The screens span sectors. Thresholds are editable starting points for research. They have no tested return assumptions and never place orders.

| Preset | Additional criteria | IBKR candidate ranking |
| --- | --- | --- |
| KK_6M | ADR20 ≥ 5%, gain > 100%, 0–30% below six-month high | Six-month performance |
| KK_3M | ADR20 ≥ 5%, gain > 50%, 0–30% below three-month high | Three-month performance |
| KK_1M | ADR20 ≥ 5%, gain > 25%, 0–30% below one-month high | One-month performance |
| 52W leaders | Positive 12-month return and within 5% of the 12-month high | Proximity to 52-week high |
| 20D breakout | Price above the previous 20 sessions' high with relative volume ≥ 1.5 | Unusual volume |
| Gap up | Open ≥ 10% above previous close with relative volume ≥ 1.5 | Largest opening gaps |
| 20D pullback | Within 2% of rising SMA20, both price and SMA20 above SMA50 | Six-month performance |
| Tight range | Last five sessions' high ÷ low ≤ 1.08, three-month gain > 20%, within 15% of period high | Three-month performance |
| High relative volume | Volume ≥ 2× the prior ten-session mean | Unusual volume |
| Oversold | RSI14 below 30 | Percentage losers |
| Most liquid | Base filters only | Average dollar volume |

If the opening-gap or unusual-volume ranking is empty, the app checks percentage gainers against the same local rules. A gap or breakout hit only identifies a candidate. Confirm news, spreads, liquidity and the actual price pattern separately.

The breakout, pullback, gap and consolidation screens draw on [Kristjan Kullamägi's descriptions of his setups](https://qullamaggie.com/my-3-timeless-setups-that-have-made-me-tens-of-millions/). The leaders screen uses the proximity measure discussed by [George and Hwang](https://onlinelibrary.wiley.com/doi/10.1111/j.1540-6261.2004.00695.x). These numeric filters are simplified implementations. The one- and three-month defaults are assumptions that can be changed independently.

## Calculations

- Regular-session daily bars include the latest partial trading day when supplied. A month is a calendar month. Performance uses the last close on or before the anniversary within seven calendar days. Distance to high uses the high after that reference date. Missing history fails a required test.
- ADR is the mean of 100 × (high ÷ low − 1) over 20 bars. [ATR](https://www.fidelity.com/learning-center/trading-investing/technical-analysis/technical-indicator-guide/atr) uses Wilder smoothing on 14 true ranges in dollars including gaps. [RSI](https://www.fidelity.com/learning-center/trading-investing/technical-analysis/technical-indicator-guide/rsi) uses Wilder's gains and losses over 14 changes.
- Vol 30D excludes the latest daily bar. RVol divides that bar's volume by the average volume of the previous ten sessions. A partial day can look low. RVol @ compares cumulative regular volume through the same completed 15-minute interval with ten prior sessions.
- Pre and post volume use bars on the latest US session date. The premarket begins at 04:00 Eastern. Postmarket runs from the scheduled close to 20:00. Pre % compares the last available premarket trade with the prior regular close. These columns exclude overnight volume. Empty values stay missing. An early close follows the exchange calendar.
