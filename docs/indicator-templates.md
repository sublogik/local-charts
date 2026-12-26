# Indicator templates

For candlesticks, use **Green & red** or **Hollow gray** on the start page. Switch a single chart in **Chart Settings → Appearance**. This choice is separate from the indicator colors below. A default chart appearance template takes precedence for new charts.

Choose **Customize** on the start screen or **Templates** above a chart. You can create several sets before connecting a provider. **Skip** leaves your saved choices intact.

1. Choose a preset, **Price only**, or **On this chart**. Search **Add** to find an indicator.
2. Select a study to change its inputs, colors or style. Review the preview. A preview is illustrative and uses no brokerage connection.
3. Enter a name and choose **Save template**. Use **Update** to edit a saved set or **Save as new** to keep both versions. If you skip the name for a new set, the app suggests a numbered name. Repeat for other setups.
4. **Use for new charts** sets the starting point for future charts. **Apply** changes the current chart. Enable **Apply to all charts** to apply the set across the open layout. Undo restores the previous chart settings.
5. **Apply to all templates** copies just the selected indicator and its options to your saved sets after confirmation. Built-in presets stay available. Removing a template does not delete the charts that used it.

## Choose a starting point

The ten named presets are adaptations of published techniques. The links describe the underlying ideas. The sets include only the indicators and calculations implemented in Local Charts. No trader endorsement or performance claim is implied.

| Starting point | What to look at |
| --- | --- |
| Price only | Start with candles. Add studies whenever you want. |
| Multiple timeframes | Daily, weekly and monthly averages keep their own periods as you zoom. The profile follows the visible bars. |
| RSI + MACD | Compare momentum with the gap between two exponential averages. |
| [Kristjan Kullamägi](https://qullamaggie.com/my-3-timeless-setups-that-have-made-me-tens-of-millions/) | Watch how price consolidates around the 10, 20 and 50-day averages. ADR measures the typical daily range. |
| [Mark Minervini](https://www.incrediblecharts.com/stock_screener/stock_screener-minervini-trend-template.php) | Compare the 50, 150 and 200-day averages with the 52-week range. This covers the price portion of the Trend Template. |
| [Stan Weinstein](https://www.ebc.com/forex/stan-weinstein-stage-analysis) | On a weekly chart, compare the slope of the 30-week average with price and volume. |
| [William O’Neil](https://get.investors.com/wp-content/uploads/2023/05/MS-How-to-Read-Stock-Charts.pdf) | Use a daily chart to compare price with the 50 and 200-day averages and volume with its 50-day average. |
| [Brian Shannon](https://cmtassociation.org/wp-content/uploads/2024/01/Shannon-Specific-Anchored-VWAP-Strategies-1.pdf#page=24) | Compare session VWAP with a daily anchored VWAP. Start at the new year or choose a date in Inputs. |
| [Linda Bradford Raschke](https://lindaraschke.net/wp-content/uploads/2013/12/raschke_pt2_0304.pdf#page=3) | The oscillator subtracts the 10-bar SMA from the 3-bar SMA. Its signal line averages that difference over 16 bars. |
| [Alexander Elder](https://chartschool.stockcharts.com/table-of-contents/chart-analysis/chart-types/elder-impulse-system) | Candles turn green when the 13-bar EMA and MACD histogram both rise, red when both fall and blue otherwise. |
| [John Bollinger](https://www.bollingerbands.com/bollinger-band-rules) | Bands sit two standard deviations above and below a 20-bar average. %b locates the close between them. |
| [J. Welles Wilder](https://chartschool.stockcharts.com/table-of-contents/technical-indicators-and-overlays/technical-indicators/relative-strength-index-rsi) | Compare momentum, range and trend strength with 14-period RSI, ATR and ADX. |
| [Richard Donchian](https://chartschool.stockcharts.com/table-of-contents/technical-indicators-and-overlays/technical-overlays/price-channels) | The channel marks the previous 20 bars’ high and low. The current bar is excluded. |

## Multiple timeframes

The purple, yellow, white and green lines are 20, 50, 100 and 200-period simple moving averages respectively. Each family is computed on its own daily, weekly or monthly bars. Higher-timeframe values change less frequently on an intraday chart. A longer chart interval can only show values sampled at its own bars. The 8, 12 and 21 exponential averages follow the chart interval.

**Visible range volume profile** uses 24 price rows by default. Each candle contributes its volume across the price levels it spans. Up/down is based on candle direction. Treat this as an estimate of traded volume by price. The template includes volume and adds ADR on daily and longer charts.

**Session VWAP** uses intraday bars. On a weekly, monthly or daily chart, the empty symbol **∅** is expected. Switch to an intraday interval such as **15m** to see it. Three dots beside a study mean it is still calculating.

A 200-month average needs 200 monthly observations. A newly listed company, a short history plan or a failed data request may leave a line absent. Check **F1 → Missing data** and the active feed, then try a daily chart. Turn off **Scale price chart only** to include distant overlays.
