# Right sidebar

## Inventory before the redesign

Read against the joined watch-pages code at cd3d778f7. These are the behaviours to keep.

| Area | Existing controls and behaviour | Source |
| --- | --- | --- |
| Right rail | Show or hide watchlists, alerts, object tree, data window, Doji, screener, calendar, portfolio, Pine Studio, market flow, indicators, compare, templates, replay, chart settings and help according to availability. All tools launcher on short windows and when hidden, pin or unpin, right-click to unpin, hide and restore defaults. | ui/workspace/quick_access.rs, workspace/quick_access.rs |
| Panel | Show or hide, resize, remember the tab's list and details choice, follow focused chart. Show list and stock together or fold either. Stock opened outside the list still has details. Drag the dividing line and scroll details. | workspace/watchlist/mod.rs, sidebar/mod.rs, stock.rs, detail.rs |
| Lists | Switch lists, Favorites fallback and deletion guard, create empty or seeded, rename, duplicate, confirm deletion. Keyboard list switch, add focused chart directly or choose its lists. Star and membership menus share one add path. Resolve a continuous future to its dated contract before changing a list. | header.rs, modals.rs, menus.rs, workspace/watchlist/mod.rs |
| Symbols | Plus opens the picker targeted at the chosen list. Click or open in focused chart, add chart, open in new tab, create price alert when supported, copy symbol or qualified symbol, toggle list membership, remove. Portfolio cards keep their own identity and actions. | content.rs, menus.rs, workspace/watchlist/mod.rs |
| Row selection | Follow focused market without arming Delete. Browse with arrows or space, extend with Shift, select all or toggle individuals, toggle flags as a group. Enter opens and Delete removes only a deliberately chosen single row on its page. Typing, menus, dialogs and clicks elsewhere take the keys back. | content.rs, sidebar/mod.rs, kit/row_keys.rs |
| Sections | Add, rename, collapse, expand, delete, show counts and empty drop targets. Move to a section or no section. Drag sections or symbols with insertion line, including across pages. A sorted or filtered symbol drop changes section. | menus.rs, content.rs, model/watchlist/layout |
| Search and flags | Show or dismiss filter, clear text, search whole list and inside folds in pages, restore folds. Six global flag colours per canonical market, clear a flag, filter by flag, show all. | header.rs, menus.rs, model/watchlist/layout |
| View | Scroll or page by list via View, Watchlist settings or Settings → Appearance → Long lists. Sizes 5, 10, 25 and custom 1–100. Arrows, Page Up/Down and wheel at limits. Continuation headings take no symbol slots. Selection retains details across pages. | pages.rs, kit/pages, settings/appearance.rs |
| Ordering | Manual, symbol, last, change, change %, volume, extended, exchange and status. Click to sort, reverse and restore manual order, or choose direction in Sort By. Within whole sections before paging, missing last either way. | rows.rs, header.rs, model/watchlist/layout |
| Display | Toggle each value column, subtitle, monthly sparkline, company or ticker naming and details. Logos and flags, venue-specific ticker and option titles, prediction outcomes and cards. Regular close, pre/post/overnight line with icon and session hint. Page quote status, market or receipt time, line waits and missing prices. | rows.rs, style.rs, header.rs |
| Exchange | Paste, import text or CSV with sections, skip report, file selection and cancellation, export to file, copy list as text. Unreadable lists, empty list, no matches, persistence and file errors have separate states. | modals.rs, sidebar/mod.rs, workspace/watchlist/mod.rs |
| Details | Logo, symbol, name, venue, industry, price, change, status, timestamp and zone, extended price and session, provider note, volume against 30-day average. Stock moving averages from screener selection, closest, money or percent, refresh and retry, MA alert toggle and threshold or crossing menu. | detail.rs, stock.rs, workspace/watchlist/mod.rs |
| Company | Key figures and latest report, quarterly EPS, dividends and payout, income, balance sheet and cash flow by year or quarter, Financials deep links, SEC setup and partial, loading, unavailable or stale data. | detail.rs, ui/fundamentals/summary |
| Demand | Reuse chart prices and shared quote leases. Live page, rotating off-page samples for live sorts, kept prices, selected socket, trends only when enabled, daily volume for details, stock requests only for the drawn stock. Closing releases demand. Alerts remain independent. | sidebar/mod.rs, workspace/watchlist/mod.rs |

## Appearance controls in 2.0

The sidebar header and Settings → Appearance → Sidebar appearance share the same
Slim, Compact, Comfortable, Detailed and named choices for each watchlist.
A whole preset changes the panel width, row style, columns and company blocks
for its list. Dragging the edge also remembers a width for that list. An
untouched list uses the device's former shared width until it gets its own.
The header also opens Columns and rows, Company blocks and Save as preset.
Editing one side keeps the other side intact. A combination that matches no
preset appears as Custom. The selected entry, scroll anchor, filters and page
remain in the workspace. The existing Long lists controls stay separate.

The other controls in the inventory remain in the locations above. The
rail, list and symbol actions, keyboard navigation, filters, pages, sorting,
import, export and company blocks still use their existing handlers. The
display menu and the symbol column's fit action read the new identity style.

Both windows use the same device-local preference store in `host/sidebar/mod.rs`.
Concurrent changes to different lists merge. A conflict on the same choice
preserves the saved value and reports the failure.

### Rows and company header

The **Columns and rows** and **Company blocks** sheets keep their existing order, visibility,
drag and keyboard controls. Each sheet now has a live preview. A row uses
the selection, then the first market, with its section heading when present.
The company uses its pin before the selection or focused chart. When no
market is available the sheet omits the preview. A preview reads the supplied quotes, trends
and cached company snapshot. It does not change selection or ask for a feed.

The two name controls share the renderer in `identity/paint.rs`. Ticker only,
name only, side by side, two lines and everything are starting points.
One label is always the lead. Hiding the last label selects the other one.
Logos, exchange, flags, the four marks, chart, status, label size and logo
size can be set separately. The chart switch in a row controls the existing
trend column, including its period and visibility rules. The row action menu
retains its own slot without a logo. The company chart uses the same monthly
trend source as the existing chart block.

A status switch can hide a live indicator. A saved price still carries its
age and any known delay, even while waiting for a line or with the company
folded. A calendar mark uses an explicit expected date or a report released
today. It uses the announcement date even when the report is filed later.
A dividend mark requires a known next ex-dividend date. These row marks ask
the existing host for filings or actions only for the visible markets. The day bar
counts current advancing and declining prices among the filtered section
members with known moves. Missing, waiting, stale and flat values contribute
to neither side. Only visible section headers read the quote book.

A row-style copy includes separators, change shading, section counts, day
bars, row height and the chart switch. A column copy retains the existing
scope. A company-header copy leaves the destination's blocks and pin alone.
Each copy requires confirmation. Reset restores the sheet's density defaults.
The device reads `watchlist.sidebar.v1` until its first v2 write. New edits
use `watchlist.sidebar.v2`, leaving v1 and the watchlist documents untouched.
