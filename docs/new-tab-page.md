# New-tab page

What a chart tab shows before it has a chart: `ui/workspace/empty_state/` draws it,
`workspace/empty_page/` feeds it. Read this before changing either.

## Layout

A compact, flat launcher centred in the tab (`CONTENT_WIDTH` 760 pt max, adapting cleanly down to
narrow windows) with no decorative images, no animated backdrop, and no provider-first chooser:

1. **Header & symbol search.** A plain `New tab` title, a compact `1D` / `1m · 15m · 1W` chart
   layout selector on the right, and a full-width symbol search field (`kit::TextEdit`) paired with
   a neutral **Search** button.
   - Pressing Enter or clicking **Search** with an empty box opens the
     [symbol picker](symbol-picker.md) in Add mode.
   - Typing directly on an empty tab, or typing a ticker, company name, numeric listing, or provider
     prefix (such as `IBKR:MESH7` or `BINANCE:BTCUSDT`) into the search box and pressing Enter or
     clicking **Search**, opens the symbol picker with that query submitted, preserving the saved
     feed order, fallback choices, and contract resolution.
   - Picking a stock from a launcher search honours the selected `1D` or linked three-pane
     (`1m · 15m · 1W`) desk layout. Cancelling the picker releases that choice for unrelated
     pickers.
   - A blank tab makes no market or sparkline network requests and runs no background animation
     timer (idle CPU stays at zero).
2. **Recent** *(shown only when recent markets exist)*. Up to six compact flat chips (`RECENT_LIMIT`)
   showing symbol and source as plain text, with a **Remove from Recent** context menu and a
   **Clear** link.
3. **Saved layouts.** A responsive grid of compact flat cards (`Icon::ChartGrid`, layout name,
   `N charts · TF` with up to three preview symbols as plain text, no thumbnails). Clicking a card
   opens that saved layout. When no layouts are saved yet, a single compact note explains how to
   save one.
4. **Available tools.** A responsive grid of flat neutral buttons using small bare native icons
   (`icons::Icon`) and plain labels. Every visible tool works end-to-end on a blank tab via the
   shared `ChartWorkspace::launch_tool` path (including reclaiming detached panels):
   - **Watchlists** — opens, closes, or reclaims the Watchlist sidebar.
   - **Stock screener** — opens, closes, or reclaims the Screener sidebar in place.
   - **News** — opens, closes, or reclaims the News sidebar in place.
   - **Alerts** — opens, closes, or reclaims the Alerts sidebar.
   - **Economic calendar** — opens, closes, or reclaims the Calendar sidebar.
   - **Portfolio Tracker** — opens or focuses the Portfolio tab.
   - **Pine Studio** — opens or focuses the Pine Studio tab.
   - **Indicator templates** — opens the Indicator templates editor.
5. **Secondary setup & settings footer.** Under a hairline divider: quiet neutral actions for
   **Settings** (in-window Settings overlay), **Market Data** (Market Data section in Settings),
   **Setup Assistant**, **Import from TradingView…**, and **Help & FAQ**. Setup stays one click
   away without making providers the first decision.

## Caching

`EmptyPageCache` (`workspace/empty_page/mod.rs`) loads recent markets and saved layouts when the
page first draws, when the window regains focus, or when a hidden tab returns to the front
(`EMPTY_PAGE_REVEAL_GAP`), avoiding per-frame SQLite reads. `EmptyPageCache::reset` clears the
cache and transient query once a chart replaces the page.

## Checking it

`DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib empty_state::tests::gallery_of_the_page -- --ignored`
writes dark and light, normal (`1200×760`) and narrow (`680×640`), empty and populated pictures.
