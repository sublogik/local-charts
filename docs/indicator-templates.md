# Indicator templates

For candlesticks, use **Green & red** or **Hollow gray** on the start page. Switch a single chart in **Chart Settings → Appearance**. This choice is separate from the indicator colors below. A default chart appearance template takes precedence for new charts.

Choose **Customize** on the start screen or **Templates** above a chart. You can create several sets before connecting a provider. **Skip** leaves your saved choices intact.

1. Choose a preset, **Price only**, or **On this chart**. Search **Add** to find an indicator.
2. Select a study to change its inputs, colors or style. Review the preview. A preview is illustrative and uses no brokerage connection.
3. Enter a name and choose **Save template**. Use **Update** to edit a saved set or **Save as new** to keep both versions. If you skip the name for a new set, the app suggests a numbered name. Repeat for other setups.
4. **Use for new charts** sets the starting point for future charts. **Apply** replaces indicators on the current chart. Open **Charts** first to choose a different chart, several charts or all eligible charts in this layout. Confirm a group replacement to apply it. Undo restores the previous indicators together. Replacing unfinished interactive setups requires confirmation because Undo cannot bring back pending inputs.
5. In an indicator’s settings, choose **Copy to templates…**. Pick one or more saved templates, or choose **All**. No templates are preselected. Templates with identical settings are hidden. **Add** means the indicator is missing. **Update** replaces its matching copy and preserves other indicators. Select **Review changes** to check the names and actions, then **Copy** to save. **Back** lets you adjust the selection. Open charts and built-in presets stay unchanged. Other unsaved changes in the editor still need to be saved separately.

A template keeps a study's [timeframe choices](indicator-picker.md#layout-and-timeframe-choices).
It drops the link to its original layout. Applying that template makes independent
copies. To keep changes in step, use **Whole layout** in the indicator's
**Visibility** settings or in the chart picker. The template book keeps a
local recovery copy of these choices in `stock.keptIndicatorRules.v1`, so
editing a template with an older build cannot erase the choices on the
others. The normal settings export includes the choices for portable
indicators and leaves out layout links.

Removing a template does not delete the charts that used it.

Symbols, intervals, drawings and other layouts stay unchanged. On a chart without volume, a template skips the built-in volume studies. A template containing only unavailable volume studies leaves the existing indicators untouched. **Price only** clears indicators on the selected charts.

## Save settings for one indicator

Open a Pine indicator's settings on the chart, adjust **Inputs** or **Style**, then choose **Presets → Save as…**. Save several versions of the same indicator under different names. Select a name to load it. The pencil renames it, the circular arrow updates it from the current settings and the trash icon deletes it.

- Select the star **Use for new indicators** to make that preset the default for this indicator across tabs and windows. Select the star again to clear the preference. New copies and starter templates use the preference. Existing charts and restored layouts keep their values. Saved templates also keep their own settings unless you turn on **Use preferred preset with saved templates** for the starred preset. This applies the preference when loading a template and leaves the saved template intact. Deleting a preset leaves those charts intact.
- **Reset to defaults** restores the script's original inputs and style on this copy. It keeps the preset library and the star. Chart points, symbol inputs and values requiring confirmation stay specific to each chart.
- **Apply to** above the buttons chooses where the settings go: **This chart**, **All charts** or **Choose…** for some of them. All changes one matching copy on each chart. The button shows how many charts change. By default only the settings you edited change on the others. An explicit reset clears its matching override. Choose **All settings** to replace all reusable inputs and styles. **Also add to charts without it** puts the indicator on charts that lack it. Copies running a different script revision are listed but cannot be chosen.
- In manual mode, **Apply** saves the edits to this indicator and the preset library. **Cancel** discards pending edits. With **Auto apply** enabled or the settings panel docked, edits take effect immediately.

Presets are local to this device. They stay out of cloud sync and settings exports. If the code of a saved script changes, review the preset in the updated indicator's settings and use **Update preset** before it takes effect automatically again.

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

You can add it separately by searching for **VRVP** in **Indicators**. Double-click the
profile or its **VRVP** row, or choose **Settings…** from its menu. Under **Inputs**, set a row count
or ticks per row, a volume mode and the value area percentage. Under **Style**, choose
width, placement, colors, labels, values and developing lines. **Visibility** limits
the intervals where the profile appears. **Presets** saves named versions and lets you
restore the defaults. **Apply to** chooses this chart, all charts with a profile or some of
them, including charts hidden in a maximized layout. The charts show your edits before you
apply them. **Apply** changes just the profile on those charts and keeps hidden profiles
hidden. Turn on **Also add to charts without it** to add a missing profile. Existing profiles
receive just your edits unless you choose **All settings**. Undo reverses the whole edit in one step.

The histogram estimates volume by price from the visible candles. It distributes volume
across each candle’s price range, so the result depends on your chart interval and data
feed. It cannot identify actual buyers and sellers at every price.

In the template editor you can also hide the profile, save its settings with the other
studies or copy it to all saved templates. Each template holds at most one profile.

**Session VWAP** uses intraday bars. On a weekly, monthly or daily chart, the empty symbol **∅** is expected. Switch to an intraday interval such as **15m** to see it. Three dots beside a study mean it is still calculating.

A 200-month average needs 200 monthly observations. A newly listed company, a short history plan or a failed data request may leave a line absent. Check **F1 → Missing data** and the active feed, then try a daily chart. Turn off **Scale price chart only** to include distant overlays.
