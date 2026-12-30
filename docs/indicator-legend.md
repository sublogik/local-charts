# Indicator legend

Every indicator on a chart has a row naming it, on the price chart or at the top of its pane, as on
TradingView. Rows replaced the header's indicator chips
([issue 1054](https://github.com/degenview/degenview/issues/1054)).

## Where things are

| What | Where |
| --- | --- |
| What a row says (title, inputs, values, formats) | `model/chart/legend/` |
| Gathering both indicator systems into rows | `ui/chart/card/legend.rs` |
| Layout, painting, pointer and keyboard | `ui/chart/legend/` |
| The values line above the rows | `ui/chart/card/values_line.rs` |
| The `…` menu's entries | `model/chart/context` (`Target::Indicator`) |
| Menu beside the fold arrow | `model/chart/context` (`Target::Legends`), `workspace/chart/context/legends.rs` |
| Chart and script destinations | `ui/chart/scope/`, `workspace/chart/scope.rs` |
| What controls ask the workspace | `ui/chart/indicator_action.rs`, `apply_indicator_action` |

## One chart, a subset or the whole layout

Click the arrow below the indicator rows to fold or unfold just this chart. Studies keep
running and their plots keep showing. The arrow works for a separate pane such as RSI even
when nothing is overlaid on the price chart. A folded legend counts the rows it hides when
there is more than one. A pane minimized to its title strip still has its label.

Click **…** beside that arrow, right-click the arrow, or right-click the plot and choose
**Indicators**. **Collapse legends…**, **Expand legends…** and **Clear indicators…** each
open a chooser. This works while folded. Only applicable charts in this layout are listed.
The number follows the grid's navigation order even with one chart maximized. The symbol,
provider and interval help distinguish copies. Click individual rows or use **Current only**,
**All** and **None**. If the current chart is ineligible, make a selection before applying.

**Clear** removes built-in indicators (including VRVP), Pine indicators and strategies, including hidden ones,
only after confirmation. Drawings, alerts, compared symbols, saved scripts, templates and
other tabs stay untouched. A compared symbol moved to a script pane remains a comparison.
The separate **Remove indicators and comparisons…** command also
removes the clicked chart's comparisons. Each selection is a single Undo or Redo step.
The chooser uses stable chart and script IDs. A changed legend destination list requires
a fresh choice. Pine Studio's preview has no layout menu and snapshots omit both buttons.

## TradingView, as measured (web app, 2026-12-04)

- Rows 24px, 13px text, 4px in from the pane's edge, half-transparent background.
- Name and inputs in the scale's colour, each value in its plot's. The bar under the crosshair,
  else the last; no value reads `∅`.
- Under the pointer the values give way to a bordered pill: eye, gear, `{}`, bin, `…`, 28x22 each.
- A hidden indicator keeps its pane, a dimmed name and its crossed eye.
- On TradingView the toggle under the price chart's rows folds the rows of every pane. Folded it shows how many
  rows the price chart has, only when more than one; with no price row there is no toggle and nothing
  stays folded. TradingView also gives another pane a toggle for two or more rows.
  Local Charts uses the layout controls described above. Read from TradingView's `visibleDataSourceCount`,
  `showCollapserWithOneIndicator` and `onlyOneSourceShown` (2026-12-04).

## What a row does

- Click selects (a script then shows its [points](interactive-inputs.md)), as a click on one of the
  indicator's lines does, and a selected indicator is drawn over the candles
  ([draw order](chart-canvas.md#the-price-charts-sources)); double click opens the
  settings. Tab reaches rows and buttons.
- Buttons: Hide/Show, Settings, Source code (saved scripts only), Remove, More.
  Where the row has no room, source, bin and gear go in that order (the menu offers them all), then
  the name is cut: nothing reaches past the plot.
- Right-click an indicator's row for that indicator's menu (`…` below).
- Right-click the title or the values row to open **Status line**. The menu
  includes Symbol title, Chart values, Bar change values, Volume, Last day change values, Market
  session, Show Buy/Sell buttons, Indicator titles, Indicator inputs and Indicator values.
  **Title format** offers Name, Symbol, or Symbol and name. A missing name falls back to the
  ticker. A symbol with an internal ID keeps its readable label. Logo, Interval, and Exchange
  are independent. A brokerage routing code such as SMART is never shown as a listing exchange.
  IBKR names come from the selected market, the existing recent picks or a known US ticker.
  Matching uses the complete broker contract ID. Restoring a title needs no quote subscription or
  extra Gateway lookup. If the feed gives only a US ticker, Exchange stays blank.
  **Settings…** opens the same switches in chart settings. A blank title strip still works when
  every optional item has been hidden. Data delay, stale data, continuous-contract and replay
  warnings stay independent of the title. Show Buy/Sell buttons controls only the existing
  ticket shortcuts, with the same broker and paper permissions as before.
  The switches are the chart's own (`ChartCanvas::ohlc_readout` and `status_line`), so templates
  and layouts carry them. With multiple charts, **Apply status line to charts…** copies just
  these settings to the chosen charts in the current layout. The fold state stays independent.
  Inputs are nested under titles (`StatusItem::parent`): while titles are off, the inputs switch
  is greyed out in the menu and on the settings page, keeping its choice.
- `…`, the same menu as a right-click on what the indicator draws: Create Alert (scripts), Add to
  other charts…, Add to or Remove from favorites; Visual order (overlay scripts), EMA period,
  Visibility on intervals…, Move tables; Source code, Reset points…, Pine logs; Hide/Show,
  Remove; Object tree; Settings….
- Rows take the pointer from the plot (no pan, no drawing, the crosshair stays where it was); the
  wheel still zooms. They answer nothing while a point or a bar is being picked, during Select
  portion, during a drag begun on the plot, or while a drawing or a measurement waits for its next
  point: that point can be placed on a row. A press belongs to what it was made on until it is let go
  (`PressClaim`).
- Rows that do not fit their pane are left out. A folded pane keeps one compact row, with its values, as TradingView does.

## On the chart

What an indicator draws answers as its row does (`ChartCard::watch_indicators`,
`source_order::Click`):

| Gesture | Does |
| --- | --- |
| Click | Selects it. |
| Double-click | Opens its settings. A second one leaves them open, edits and all. |
| Right-click | Opens its menu. |
| Middle-click | Removes it. |
| Drag | Pans the chart, as anywhere on the plot. |

This covers built-ins and every Pine output with a line or a mark, on the price chart and in panes;
[what counts as a hit](chart-canvas.md#the-price-charts-sources) is what is painted. Tables answer a
double-click and a right-click only. A click would take what the pointer shows a hand over, and that
indicator's legend row is lit to name it, in a pane as on the price chart. `bgcolor()` and `barcolor()` cover the whole plot or the
candles, so an indicator that has nothing else is reached from its legend row. A compared market's
line opens its style on a double-click.

Script input points, then drawings, come before indicators; indicators come before the chart. So a
double-click on a line in a pane opens settings, and one beside it enlarges the pane. Nothing
answers with a drawing tool or Zoom In armed, while measuring, during Select portion or a pick, or
under the Eraser or Demonstration cursor.

## Timeframe visibility and linked copies

Every applied indicator has **Visibility** in settings. **… → Visibility on
intervals…** opens it directly. Choose groups or exact intervals as in the
[indicator picker](indicator-picker.md#layout-and-timeframe-choices). A script
with no editable inputs or plots still has this page. The chart's timeframe
gate comes before Pine execution and any requests the study would make. A
script's own timeframe inputs continue to decide what it plots when allowed.

An excluded indicator has a marked row on the main chart. There is no last
value, pane, table or point handle from the previous interval. The eye is a
separate per-chart choice. Hiding with the eye keeps a pane's scale for its
drawings. **Script alerts stay active on hidden timeframes.** The alert
subscription runs its own copy of the script.

**Whole layout** links the interval choice, reusable inputs and style. Turning
it on from script settings adds copies to the other compatible charts and
leaves independent instances intact. A script that needs confirmation asks
on each chart. Turning it off detaches just the edited copy. Removing a
study also acts on that chart. Linked edits reach the group together,
including live edits. Undo restores the group in one step. Chart-specific
points, confirmed inputs, symbol inputs, eyes, pane heights, table positions
and alerts remain local. The ordinary **Apply to** controls below are for
independent copies.

## Settings for this chart, some or all

Both settings windows (built-in: `workspace/chart/context/profile.rs`; scripts:
`workspace/pine/preset_editor`) end in the same strip, `ui/chart/scope/strip.rs`: **Apply to This
chart / All n charts / Choose…**, a radio group to a screen reader. **Presets** is at the top of
both. The button names the count. It is left out when no other chart
could take the settings.

- **Same indicator**: the same built-in, or the same script id with the same source. One with
  another source is listed, disabled, as a different version.
- **All** changes one copy on each chart, its *counterpart* (`model/pine/counterpart.rs`): with
  several copies on a chart, the one whose settings match, else the only one, else the one in the same place when
  both charts have as many. Where none is clearly meant the chart is left out, the strip says so,
  and Choose… lists its copies.
- **Also add to n charts without it** is its own switch, off each time. A new copy gets every
  reusable setting and starts visible. Charts that take no indicators, have no volume for a volume
  study, or would need points set for a script are listed with the reason.
- **Only the settings you changed** is the default; **All settings** copies inputs and style
  and the interval choice. Never copied: chart points, symbol inputs, confirmed inputs,
  hidden state, pane height, order, table placement, alerts.
- The tab remembers This or All for the next indicator, and a choice of charts for the same
  indicator while the same charts are there. Nothing is saved. Settings that apply at once (Auto
  apply, a docked script panel) always open on this chart.
- Edits to a built-in are drawn on every chart they would go to before Apply and stored by Apply.
  Live script edits reach their own chart at once and the others 300 ms after the last one.
- Return applies, once a field being typed in has taken its number; not from the chooser, the presets or a
  field of several lines. Esc leaves the chooser first, then the settings; in the **Discard changes?**
  question it only answers the question, and the settings stay with their edits. A menu, sheet or
  dialog over the settings has both keys to itself (`popover::is_covered`, `focus::any_menu_open`).
- Open settings follow a change made to their indicator elsewhere (its menu, an undo, MCP): what was
  edited in them stays, the rest is taken over. They close when the indicator is taken off the chart.
- Apply is one undo step for all charts, and so is one session of live edits. A study template,
  market or trading hours picked meanwhile is a step after it (`settle_live_settings`).

## Visible range volume profile

Hover over **VRVP** to show its eye, settings, remove and more buttons. The settings
button, double-click, **… → Settings** and the Object tree’s settings action all open the
same editor. Hidden profiles keep their row, style and position on the price scale.

The three values are up, down and total volume in the price row under the crosshair.
When the crosshair is away from the price plot, the last visible close supplies the price.
Outside the profile’s range the readout is blank. With no usable volume, hover over its
information icon to see **No volume data**. The profile estimates volume at each price
by spreading each visible bar’s volume over its high–low range.

## Values

Built-ins: volume, EMA, Bollinger basis/upper/lower; trend flips have none. Scripts: `plot()`,
`plotarrow()`, `plotcandle()` and `plotbar()` whose `display` includes the status line; a plot
switched off in Style is left out. `indicator(format, precision)` set the format (`ValueFormat`, in
`model/chart/value_format`); otherwise the price chart's format on the price chart and automatic
places in a pane. A pane's scale ticks and crosshair tag follow the same format: percent with a `%`
(two places unless `precision` says), volume compact (`precision` ignored), `precision` alone as
fixed places. As on TradingView (2026-12-04, built-in Volume and Volume Oscillator); there, percent
without `precision` takes the chart's precision, which here is always two. The format does not touch
the price chart's own scale. The title is `shorttitle`, else the
`indicator()` title. Inputs follow `input(display=…)`; bools and colours are listed only when asked.

Chart values, Volume and Last day change values work independently. The values line leaves
volume to the Volume row when it already shows the reading. The **1D** field compares the
latest actual market bar with the previous trading day's close. It ignores pointer movement.
Daily candles and intraday U.S. equity candles that capture the previous regular close can
supply the reference. A dash indicates an unavailable close, including during replay. This
switch never requests an extra quote. Scripts' own candles stay in their indicator rows.

The built-in daily, weekly and monthly SMA groups and ADR show a small information icon when a visible plot has no value at the selected bar. Hover over the name to see the configured lookbacks for just those missing values. Each length uses its requested timeframe. A monthly SMA of 200 needs 200 monthly bars even on a one-minute chart. The chart does not infer how much history a provider holds from the number of candles on screen.

While the indicator is still calculating, a slow run shows the loading indicator. A failed calculation has a warning. Neither state is treated as a completed study with insufficient history. Hidden plots and snapshots omit these hints. Hovering never requests more bars.

## State

`PersistedChart.legend_collapsed` (left out while rows show). Hiding a script keeps its pane from the
script's declaration, with no run: alerts and MCP are as before. A snapshot has the rows at rest,
without the toggle or the run's marks; frozen outputs freeze the scripts with them, so what is
hidden or changed afterwards does not reach the picture.

## Tables below the chart

A script that has produced a nonempty table offers **Move tables below chart** on its legend menu and
its pane menu. All of that script's tables move together. The workspace shows one resizable panel for
all visible, docked scripts across its charts. Its header selects the chart and script, then the table.
**Move tables to chart** is available even when the script has stopped producing values. A hidden
indicator keeps its setting. The separate candle **Table view** takes precedence while open.

**Copy table** copies tab-separated cell text, with quotes around fields containing a tab, quote or
line break. Empty positions stay empty. Spreadsheet formatting and merged-cell styling stay in the app.
The clipboard limit is 4 MiB. Tables on the chart and in the panel support at most 4,096 rows, 4,096
columns and 65,536 grid positions. Larger grids show a message before layout.

## Not done

- No name or value tags on the price scale.
- No move-to-pane, merged panes or pin-to-scale.
- The menu has no indicator-on-indicator, "About" or copy entries and no alerts on built-ins.
  It removes from one chart at a time.
- The legend background opacity and per-indicator "Values/Inputs in status line" switches are not available.
- Not probed on TradingView: script tables against the legend, whether `plotshape`/`plotchar` list
  values (they do not here), pane precision for low-priced markets, long rows on a narrow chart.
