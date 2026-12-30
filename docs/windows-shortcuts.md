# Windows shortcuts

This guide covers Local Charts for Windows. The defaults follow the [TradingView shortcut reference](https://www.tradingview.com/support/shortcuts/) where the two apps share an action. Local Charts uses the digit row for symbols, opens order drafts for review and keeps image hosting optional.

## Assign a shortcut

Open **Settings → Keyboard shortcuts** with **Ctrl+,**. Search for the action, select its binding and press your new combination. A conflict identifies the existing action before anything changes. **Move shortcut** transfers the keys. **Esc** cancels. You can also clear a binding, reset one action or restore the defaults.

For example, search for **Copy window**, press **Ctrl+Shift+S** and confirm the move. The camera menu will show those keys beside **Copy window**. If you still want a key for **Copy selected chart**, assign a second combination. The camera's **Include sidebar** switch is saved separately and applies every time you copy the window.

<img src="images/windows-shortcut-remap.png" width="580" alt="Keyboard shortcuts asks before moving Ctrl+Shift+S from Copy selected chart to Copy window">

Bindings in Settings are for the workspace. Other shortcuts depend on focus. Click a chart to use its commands, click a list row to navigate that list, or click the editor to edit a script. While you type into a field, the field gets your keystrokes. System shortcuts, typing, panel-specific keys and pointer gestures have fixed behavior.

## Start from a chart

| Action | Windows default |
| --- | --- |
| Find a ticker or company | Start typing, or **Ctrl+K**. The top-row digits preserve leading zeros such as **000660**. |
| Change interval | Use the numeric keypad with Num Lock on, or press **,** and type the interval. |
| Choose indicators | **/** |
| Open a layout · save the current one | **.** · **Ctrl+S** |
| Show chart values · object tree | **Alt+D** · **Alt+O** |
| Show or hide the status bar | **Ctrl+Shift+B** or **All tools → Status bar**. When both bars are hidden, find **All tools** in the lower-right corner. |
| Open the economic calendar | **Ctrl+Shift+E** |
| Cycle the current feed's available intraday sessions | **Alt+Shift+E** |
| Jump to a date · write a note for this symbol | **Alt+G** · **Alt+N** |
| Show or hide Doji | **Alt+K**. The assistant has its own setup. |
| Toggle full screen | **Shift+F** |
| Undo · redo | **Ctrl+Z** · **Ctrl+Y** or **Ctrl+Shift+Z** |
| New tab · close tab · exit the app | **Ctrl+T** · **Ctrl+W** · **Ctrl+Q** or **Ctrl+Shift+Q** |
| Open Help & FAQ | **F1** |

### Tabs and windows

| Action | Windows default |
| --- | --- |
| Open a blank window | **Ctrl+N** |
| Duplicate the active chart tab | **Ctrl+U** |
| Reopen the most recently closed chart in this window | **Ctrl+Shift+T** |
| Previous or next tab | **Ctrl+Shift+Tab** or **Ctrl+Tab** · **Ctrl+Page Up** or **Ctrl+Page Down** |
| Go to one of the first eight tabs | **Ctrl+1** through **Ctrl+8** |
| Go to the last tab | **Ctrl+9** |

Right-click a tab for **New Window**, **Duplicate Tab** and **Reopen Closed Chart**. A duplicate starts as an independent, unnamed layout with the same panes, symbols, intervals, indicators and chart drawings. It starts outside the original tab's link group. Drawings shared across all layouts remain shared.

Press **Ctrl+Shift+T** again to work back through the last eight chart tabs closed across all windows during this session. The chart opens in your current window. Blank tabs, Portfolio and Pine Studio stay out of this history. Exiting the app clears the history and keeps your open windows and tabs for next time.

Click the chart before using a desktop shortcut. A custom chart key takes precedence. Pine Studio keeps **Ctrl+N** for a new script and **Ctrl+U** for its cursor history. Text fields and dialogs keep their own commands.

To chart a holding, open **Portfolio → Holdings**, right-click the row or click its three dots and choose **Open Chart**. The new tab uses that holding's provider and symbol. Double-clicking the row still opens its transactions.

### Navigate and arrange charts

| Action | Windows default |
| --- | --- |
| Move one bar · move further | **← / →** · **Ctrl+← / →** |
| Reach the first loaded bar · return to the latest bar | **Alt+Shift+← / →** |
| Zoom in · zoom out | **Ctrl+↑ / ↓** |
| Scroll horizontally · zoom around the pointer | **Shift+wheel** · **Ctrl+wheel** |
| Reload prices and comparisons and recalculate indicators in the current tab | **Ctrl+R** |
| Save the workspace and restart Local Charts | **Ctrl+Alt+R** |
| Reset framing · invert the price scale | **Alt+R** · **Alt+I** |
| Toggle logarithmic · percentage scale | **Alt+L** · **Alt+P** |
| Expand or collapse the status bar | **Alt+B** |
| Focus the status bar · move to its expansion arrow | **F6** · **End** |
| Toggle the focused arrow · collapse the tray | **Enter** or **Space** · **Esc** |
| Adjust the height with the arrow focused | **Alt+↑ / ↓** for one step, **Alt+Home / End** for one line or the full tray |
| Play or pause replay · advance one bar | **Shift+↓** · **Shift+→** during replay |
| Focus the next · previous chart | **Tab** · **Shift+Tab** |
| Enlarge one chart or return to the grid | **Alt+Enter** or **Alt+click** its plot |
| Enlarge or restore a pane · collapse or expand it | **Double-click** the plot · **Ctrl+double-click** |
| Reset the grid proportions · resize aligned edges together | **Double-click** a divider · **Shift+drag** it |

The arrow counts blocks that did not fit and blocks marked **Only when expanded**. Drag the top edge and release to choose a height, or double-click it to reopen the last height. Each window remembers its own size and whether the tray is open. Under **Customize status bar → Display**, **Overlay charts** keeps the chart area the same size. If a popup is open, **Esc** closes it first.

### Copy an image

| Action | Windows default |
| --- | --- |
| Copy the selected chart · save a chart image | **Ctrl+Shift+S** · **Ctrl+Alt+S** |
| Copy a specific chart in a grid | Right-click it and choose **Copy chart image** |
| Copy all charts, the window, or the sidebar · select a region | Camera menu. Assign keys in **Settings → Keyboard shortcuts**. |
| Upload a chart and copy a link | **Alt+S**. Requires an image host and permission. |

**Copy window** leaves out the entire right sidebar by default. **Copy all charts** gives you the visible chart grid without the app controls. **Copy sidebar only** requires a visible sidebar. Local copy actions use the Windows clipboard. Check visible labels and drawings before sharing. See [snapshot privacy](snapshots.md#windows-clipboard-actions-in-local-charts).

### Draw and measure

| Action | Windows default |
| --- | --- |
| Horizontal line · ray · vertical line · crossline | **Alt+H** · **Alt+J** · **Alt+V** · **Alt+C** |
| Trend line · Fibonacci retracement · rectangle | **Alt+T** · **Alt+F** · **Alt+Shift+R** |
| Measure from a point | **Shift+click** on the plot |
| Draw a fading stroke · place a temporary dot | **Alt+drag** on a clear plot · **Alt+click** with the Demonstration cursor |
| Add or remove a drawing from the selection | **Ctrl+click** |
| Move the selection · constrain its direction | **Arrow keys** · **Shift+drag** |
| Duplicate · drag out a copy | **Ctrl+D** · **Ctrl+drag** |
| Copy · paste | **Ctrl+C** · **Ctrl+V** |
| Remove a drawing | **Delete** or **Backspace** on the selection, or **middle-click** the drawing |
| Disable a single supported Fibonacci or Gann level | **Ctrl+Eraser** or **Ctrl+middle-click** the level |
| Temporarily reverse snapping | Hold **Ctrl** while moving a point |
| Show or hide drawings | **Ctrl+Alt+H** |
| Constrain a rectangle to a square or an ellipse to a circle | Hold **Shift** during placement |
| Constrain a trend line or channel to horizontal or 45° increments | Hold **Shift** during placement |
| Snap a Gann box in steps of eight bars and eight price ticks | Hold **Shift** during placement. This step size is a Local Charts convention. |
| Next · previous table cell | **Tab** · **Shift+Tab** while editing a table |

A one-point drawing uses the plot under the pointer. Away from the plot, its key arms the tool for the next click. While a drawing is selected, arrows move it. Click empty space to return to chart navigation.

## Lists, screens and alerts

| Action | Windows default |
| --- | --- |
| Change watchlist · add the chart symbol to the active list · choose another list | **Shift+W** · **Alt+W** · **Ctrl+Alt+W** |
| Next row · previous row | **↓** or **Space** · **↑** or **Shift+Space** |
| Extend the selection · pick individual rows · select all | **Shift+↑ / ↓** · **Ctrl+click** · **Ctrl+A** |
| Toggle a flag on watchlist or screener symbols | **Alt+Enter** with the list active |
| Open the screener where it was used last · put away a docked one | **Ctrl+Shift+F** |
| Create a screen · load a saved one · save | **Shift+N** · **.** · **Ctrl+S** in the screener |
| Add a filter · add a column · maximize the screener | **Shift+F** · **Shift+C** · **Shift+M** |
| Undo · redo changes to a screen | **Ctrl+Z** · **Ctrl+Y** |
| Create an alert · edit a rule · save edits | **Alt+A** · **Double-click** the rule · **Ctrl+Enter** |
| Delete selected alert rules immediately | **Shift+Delete** or **Shift+Backspace**. This skips confirmation. History entries never delete rules. |

## Order review

Keys and depth cells open drafts. Check the market, account, size, price and order type in the ticket. Availability depends on the selected feed, trading venue and mode. The IB Gateway stock connector supplies market data only.

| Action | Windows default |
| --- | --- |
| Show or hide the ticket · order book | **Shift+T** · **Shift+D** |
| Review a market buy · sell | **Shift+B** · **Shift+S** |
| Review a limit buy · sell at the pointer price | **Alt+Shift+B** · **Alt+Shift+S** |
| Bring the chart's price menu button to the pointer | Hold **Ctrl+Alt** |
| Review a limit · stop at a depth level | **Click** · **Ctrl+click** the price cell |
| Move a working paper entry and its attached exits together | **Shift+drag**. For a filled paper position this moves the attached exits and preserves the fill price. |

## Pine Studio

In a two-step shortcut, release the first combination before pressing the second. For example, press **Ctrl+K**, release it, then press **Ctrl+I** to start an indicator.

| Action | Windows default |
| --- | --- |
| Search editor commands | **F1** or **Ctrl+Shift+P** |
| Create an indicator · strategy | **Ctrl+K** then **Ctrl+I** · **Ctrl+K** then **Ctrl+S** |
| Open a script · save it · add or update it on a chart | **Ctrl+O** · **Ctrl+S** · **Ctrl+Enter** |
| Open another editor tab · window | **Alt+Shift+T** · **Alt+Shift+W** |
| Toggle the console · open a built-in's online reference | **Ctrl+backtick** · **Ctrl+click** the built-in |
| Show suggestions · parameter hints | **Ctrl+Space** or **Ctrl+I** · **Ctrl+Shift+Space** |

### Read a strategy report

Run a strategy and open **Report** in Pine Studio, or use the compact report in the strategy's chart settings. Choose **Equity** for account value at each bar close, **Cumulative P&L** for the running net result of closed trades, or **Drawdown** for the decline from the highest closing equity so far, including starting capital. Hover over the curve to see the plotted bar or trade and its value.

Switch between money and **%** when starting capital is positive. Equity and cumulative P&L use starting capital as the reference. Drawdown uses the running peak. Cumulative P&L appears after the first trade closes. An open position can change equity before it changes cumulative P&L.

### Keep an indicator table below the charts

Open the indicator's **More** menu on the chart and choose **Move tables below chart**. Drag the panel's upper edge to resize it. If several indicators or tables are available, select the one you want in the panel header. **Copy table** puts its values on the clipboard for pasting into a spreadsheet. **Move tables to chart** restores that indicator's tables to their original positions.

The chart's candle **Table view** temporarily takes precedence. Close it to see the indicator tables again.

### Edit and navigate source

| Action | Windows default |
| --- | --- |
| Copy · cut the selection, or the current line with no selection | **Ctrl+C** · **Ctrl+X** |
| Move a line · duplicate a line above or below | **Alt+↑ / ↓** · **Alt+Shift+↑ / ↓** |
| Insert a line above · remove a line · delete to the end of the line | **Ctrl+Shift+Enter** · **Ctrl+Shift+K** · **Alt+Delete** |
| Indent · outdent | **Ctrl+]** · **Ctrl+[** |
| Toggle a comment · force comment · remove comment | **Ctrl+/** · **Ctrl+K** then **Ctrl+C** · **Ctrl+K** then **Ctrl+U** |
| Trim trailing spaces | **Ctrl+K** then **Ctrl+X** |
| Jump to a line · matching bracket | **Ctrl+G** · **Ctrl+Shift+backslash** |
| Beginning or end of line · file | **Home / End** · **Ctrl+Home / End** |
| Scroll a line · a page | **Ctrl+↑ / ↓** · **Alt+Page Up / Page Down** |
| Fold · unfold the current block | **Ctrl+Shift+[** · **Ctrl+Shift+]** |
| Fold · unfold nested blocks | **Ctrl+K** then **Ctrl+[** · **Ctrl+K** then **Ctrl+]** |
| Fold · unfold everything | **Ctrl+K** then **Ctrl+0** · **Ctrl+K** then **Ctrl+J** |
| Undo · redo | **Ctrl+Z** · **Ctrl+Shift+Z** |

### Find, select and edit multiple places

| Action | Windows default |
| --- | --- |
| Find · show replacement controls | **Ctrl+F** · **Ctrl+H** |
| Next · previous match | **F3** · **Shift+F3** |
| Toggle case, regular expression or whole word | **Alt+C**, **Alt+R** or **Alt+W** in Find |
| Select every match in Find | **Alt+Enter** |
| Add the next match · move the last selection to the next match | **Ctrl+D** · **Ctrl+K** then **Ctrl+D** |
| Select every occurrence of the selection · current word | **Ctrl+Shift+L** · **Ctrl+F2** |
| Select a line · expand or shrink the selection | **Ctrl+L** · **Alt+Shift+→ / ←** |
| Add a cursor · add one above or below | **Alt+click** · **Ctrl+Alt+↑ / ↓** |
| Add cursors at the ends of selected lines | **Alt+Shift+I** |
| Select a rectangle · extend it by a page | **Alt+Shift+drag** or **Ctrl+Alt+Shift+arrow** · **Ctrl+Alt+Shift+Page Up / Page Down** |
| Undo the last cursor change | **Ctrl+U** |
