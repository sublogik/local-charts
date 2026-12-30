# Indicator picker, catalog and bundled indicators

The picker modal that adds an indicator to a chart and opens a script in Pine Studio, the one
catalog every add-indicator surface draws from, the Pine indicators that ship inside the app, and the
rules for adding one.

## One picker, two hosts

`ui::indicator_picker` draws the modal and keeps its search, selection and section. What choosing an
entry means belongs to a `Host` (`host.rs`): the words, the sidebar rows, a card's badge and button,
what activation does, a card's right-click menu, footer buttons and the empty state. The shared module
imports neither `ui::chart` nor `pine_studio`; add what differs to `Host`, not a flag to the picker.

| Host | Lists | Choosing an entry |
| --- | --- | --- |
| `ui::chart::indicator_host` | native built-ins, bundled indicators, saved indicators and strategies | adds it to the focused chart |
| `pine_studio::library::picker` | saved scripts (libraries too, newest first), then bundled indicators | opens it in the editor |

## On a chart

The toolbar's **Indicators** pill (left of the timeframe selector, `ToolbarAction::OpenIndicators`)
opens the picker, owned by `ChartWorkspace::indicator_picker` and shown beside
the symbol picker. It starts on the focused chart. In a layout, **Charts** in the footer shows
the selected count and the number of available charts. Open it to choose one chart, a subset or all
eligible charts in this tab. The original chart is optional. Chart positions identify duplicate
symbols and intervals, including charts outside the current solo view. Portfolio cards, gauges
and prediction markets are excluded.

- Choosing charts changes the destination only. **Apply** confirms the list. **Cancel** keeps
  the previous list. Shift+Return adds an indicator and keeps that selection for another pick.
  Closing the picker resets the scope.
- On a mixed selection, **Add missing** fills gaps and preserves existing copies and their inputs.
  Once every eligible chart has the script, **Add another copy** adds a fresh instance to each.
  A native indicator can be removed only with the explicit remove button. Volume and visible
  range volume profile additions require volume on that chart.
- Immediate changes across charts share a single Undo entry. Scripts with interactive inputs
  ask for each chart in turn. The next chart comes into focus after confirmation or cancellation.
  Only confirmed instances are saved, each with its own Undo step.

- **Sidebar**: Yours (Favorites, Recents, My scripts, Open Pine Studio), Built-in
  (Overlays, Separate pane), Library (Discover, All indicators), Families. Counts sit on the right.
  Searching lists matches across every section (`sections::search_blocks`) and ignores the sidebar.
  Discover is a fixed "Popular" row and the rest in a seeded order (the Shuffle button bumps the
  seed, so a shuffle is repeatable and needs no random source). `sections` is pure and tested.
- **Cards** show a generated chart over fixed synthetic bars (`preview.rs`). Visible native
  indicators compute on the spot. A visible bundled script runs on the work queue
  (`host::pine::batch`). The card and detail pane share the job and the result. A card that
  leaves both views drops any pending work. Idle previews share the cache budget and can be
  computed again on demand. Saved scripts and failed runs get a glyph. Never run a script on
  the UI thread.
- **Detail panel** (dropped below 900pt of window): preview, description, author and license, a
  neutral "Add to chart" (never the accent colour), Favorite. A native indicator already on the
  chart offers "Remove from chart"; a script or bundled one "Add another copy".
- **Keys**: ↑/↓ move a row, ←/→ a card (left to the search field while it holds text), Return adds
  and closes, Shift-Return adds and stays open, F stars the selected one (only when the search
  field is not focused), Esc or the Done button (bottom right) closes. Return never removes. The keys are taken before the search
  field is drawn (`read_keys`), like the chart-type menu's.
- **Availability** (`availability`): no focused market chart, or a chart that takes no indicators (a
  prediction market or a CoinMarketCap gauge, `DataSource::takes_indicators`), is blocked with the
  reason shown; blocked entries are dimmed and Return does nothing. The toolbar's Indicators button
  is disabled on such a chart too.

## Layout and timeframe choices

In the chart picker, open **Layout & timeframes** in the footer (the clock on a
small window). Choose **15m**, **1h** and **1D**, for example. **Apply** returns
to the picker. Adding a study now shows it on each of those intervals and
suspends it on the others. A chart switched from 5m to 15m starts showing it.
Choose **All timeframes** or clear the last tick to reset. **Groups** offers the
volume profile's existing categories for all lengths of a unit. The first
individual tick replaces a group choice and the first group edit replaces
individual ticks. The list includes the chart presets, custom intervals in
the layout and earlier selections. An exchange day and a 24-hour bar can
start at different times and remain separate choices.

- Leave **Whole layout** off for independent copies on the selected charts.
  Choosing all charts once still fills missing copies first.
- Turn **Whole layout** on to link this addition across the layout. Eligible
  charts get a copy even if its interval is currently hidden. A new eligible
  chart inherits the linked studies. An index or future with intraday
  volume can receive a linked volume study on a daily chart. The actual
  bars still determine whether there is volume to display.
  Each script addition gets its own group,
  even for two copies of the same source. A built-in fits once per chart.
  Linking takes the focused chart's existing style, or the first existing
  one, and uses the chosen timeframes.
- The picker keeps these choices until it closes. Escape in the dialog
  discards the draft. **Visibility** in an applied indicator's settings
  edits the same choices and can link or detach the copy. See
  [the legend](indicator-legend.md#timeframe-visibility-and-linked-copies).

## Compatibility

The optional fields `study_rules` on the existing indicator configuration
and `study_rule` on a script hold interval choices and a layout-local link.
An untouched old study writes neither. Group visibility on VRVP stays in
its original field. Charts, sessions and unsaved comparisons use the same
types. The link is separate from the per-chart id that identifies alerts,
drawings and settings. No new field is needed on `PersistedChart`.

A build from before these choices ignores them and displays the studies
independently on every timeframe, subject to its eye and VRVP group settings.
Saving there can drop unknown fields from *every* layout. In the same
transaction that saves layouts and tabs, `store/chart/kept_studies` keeps
a narrow recovery copy in the local setting `chart.keptIndicatorRules.v1`.
An older build leaves that key alone. On return, missing choices on matching
layouts and script instances are restored, including the unsaved baseline.
New choices and explicit resets win. A study removed there stays removed.
The recovery copy contains no bars, script source or inputs. The ordinary
layout carries the choices to another current build. A file that has already
been stripped on an old build and arrives on a device with no recovery copy
cannot supply those choices.

## Visible Range Volume Profile

Search **Indicators** for **VRVP**, **VPVR** or **Visible Range Volume Profile**. This native
study is in **Overlays** and **Volume & Flow**. A chart can have one profile. Its retained
settings and eye state use the existing chart and indicator template data. Favorites and
recents use `native:vrvp`.

The profile stays on the price pane so its rows follow the chart’s price scale. Pan, zoom
or replay to change the visible range. The chart and catalog preview share the histogram
painter in `ui/volume_profile.rs`. On the chart the visible bars provide one distribution
for painting, picking and the [legend readout](indicator-legend.md#visible-range-volume-profile).
No additional data request is needed. This study is available in the chart UI only.

## In Pine Studio

The bar's script button (⌃⌘S / Ctrl+B) opens it with the open script badged "In editor", and selected
if the section lists it. It is the only place to list, open, rename or delete scripts.

- **Sidebar**: Yours (Favorites, Recents, My scripts, Indicators, Strategies, Libraries), Built-in
  (Overlays, Separate pane: the bundled ones), Library (Discover, All scripts), Families. No native
  built-ins: they have no source to edit.
- Search also reads script sources (`catalog::Depth::Sources`), ranked after name and alias matches.
  Saved scripts come before bundled ones, so typing "rsi" and Return opens yours.
- A **bundled** indicator is read only, so choosing it saves an editable copy in the Scripts folder
  and opens that ("Edit a copy"). A copy whose source is still the bundled one is opened again
  instead of making another ("Open your copy").
- A card's right-click menu is the script's actions (`library::script_actions`); the footer has New
  Script and the community scripts link; an empty library shows `library::empty_library::short`.
- The picker is drawn before the toolbar and editor so it gets arrows, Return and Esc first, and it
  closes if a sheet or prompt comes up.

## Where it opens

A picker opens on the sidebar section last clicked there, kept per `PickerPlace`
(`indicatorPicker.chartSection`, `indicatorPicker.editorSection`; this computer only). Before a click,
charts start on Discover and Pine Studio on My scripts. Every chart tab shares the chart one.

## Favorites and Recents

One list each for every chart tab and Pine Studio (`store/indicator_picker.rs`).

- **Favorites** of built-in and bundled indicators are `native:ema` / `bundled:macd` strings in the
  `indicatorPicker.favorites` setting (portable, last writer wins, see `sync::record::policy`); a key
  this build no longer knows is dropped on load. Not verified against real CloudKit.
- A saved script's star is the script's own (`LocalScript::is_favorite`) and travels with it.
  `ScriptStore::save` and `rename` keep the star on disk, so a store that has been open for a while
  cannot undo one set elsewhere. Earlier builds put `script:<id>` in the setting;
  `Store::adopt_script_favorites` moves those at startup and after a sync.
- **Recents** (`indicatorPicker.recents`, newest first, 24, this computer only) records what a person
  used: adding to a chart (picker, chart settings, Pine Studio's "Add to Chart") and opening a script
  in Pine Studio. MCP calls, refused adds and the script reopened at startup do not count. The picker
  reads the list when it opens, so cards do not move under the pointer.

Pictures: `DEGENVIEW_GALLERY_DIR=<dir> cargo test --lib -- --ignored indicator_picker::tests::gallery
pine_studio::tests::the_picker_gallery` (a minute or two: it gives the preview worker time to finish).

## The catalog

`model::indicators::catalog` is pure data and search. A `CatalogEntry` is one row: a native built-in
(`BuiltIn`), a bundled Pine indicator (`model::pine::bundled`) or a saved script. Its `EntryKey`
(`Native`, `Bundled`, `Script`) is the stable identity that tells one row from another;
`EntryKey::stored`/`parse` is the text the favorites and recents keep.

`search` is case-insensitive and ignores surrounding spaces. A title that starts with the query comes
first, then a title or alias that contains it, each group in catalog order. Surfaces that group rows
into sections (the picker's sections) partition stably afterwards, so the rank survives inside a
section.

The chart header's "+" menu (`ui::add_indicator_menu`) is gone: the toolbar's Indicators button opens
the picker for the current selection. The picker lists native built-ins, bundled indicators and
saved scripts. When there are no eligible charts, adding is disabled. A bundled row's tooltip is its family and summary, and it shows "On chart"
when the chart already has an instance (a bundled indicator can be added again). A pick is an
`Action` (`Add`, `AddScript`, `AddBundled`). The chart host resolves the chosen IDs.
`ChartWorkspace::apply_picker_choice` handles groups, `apply_indicator_action` handles a
single chart, and both use the same native and Pine placement helpers. MCP tools and Pine
Studio's "Add to Chart" continue to use
`apply_indicator`, `insert_script` and `add_script_on_focused`. Replacing a chart's market with one
that takes none removes its indicators and scripts in the same undo step as the replacement, and a layout
saved before this rule drops them when it opens.

Families (`Family`: Trend, Momentum, Volatility, Volume & Flow, Structure) are what an indicator
measures. Every family must have at least one entry (a test checks it). Natives get their family,
summary and aliases in `CatalogEntry::native`.

**Placement is a promise.** A native built-in is drawn by the chart inside the price plot (volume as a
band under the candles, the others over the candles) and never has a pane of its own: anything that
needs a pane and a scale of its own is a bundled Pine indicator. Volume is the one native the
catalog still lists under "Separate pane", for want of a third placement for a band. RSI was a native one drawn as a band
of the price plot while the catalog called it "Separate pane"; it is now the bundled `rsi`. The
favorite `native:rsi` that was stored then is read as `bundled:rsi` (`EntryKey::parse`), and a layout
that kept RSI as the `show_rsi` flag of its built-in indicators gets the bundled RSI when the chart
opens (`Chart::adopt_legacy_rsi`, hidden if its eye was off); the flag is still written, always
false, so an older build can read the row. A test draws every bundled indicator and checks that its
pane count matches its `overlay` flag.

## Bundled indicators

`model/pine/bundled/mod.rs` lists 21 Pine indicators, each a `.pine` file in `model/pine/bundled/`
included with `include_str!`. They are not the demo scripts (`pine_studio::library::demo`, which are copied
once into the user's library and then belong to the user): a bundled indicator is always available
and is never written to the Scripts folder.

Adding one to a chart makes an ordinary Pine instance (own pane or overlay, inputs, styles,
visibility, undo, persistence, the MCP Pine tools). Its script id is `builtin:<id>`
(`indicators::script_id`). The instance stores the source it was added with, like every script, so
a later release that changes a bundled script does not change charts that already have it.

Rules for a bundled indicator:

- Original work written from the published definition of the study, under the app's license. Do not
  paste code from TradingView, a community script or another project. Vela (Apache-2.0) was read for
  names and default lengths only.
- It compiles with **zero diagnostics, warnings included**, and draws something on the test bars. Both
  are tests in `model::pine::bundled`; the overlay flag in the table must agree with the script's
  `indicator(overlay = ...)`.
- An `id` is stable for ever: favorites and instances on saved charts refer to it. Never rename or
  reuse one.
- If a `ta.*` it needs is missing from the engine, write it out in the script. Do not extend the
  engine for a bundled indicator.
- `author` and `license` are shown in the picker's detail panel. They exist so a differently
  licensed pack can sit beside these later.

## Not bundled: LuxAlgo's Library scripts

LuxAlgo publishes its Pine indicators under CC BY-NC-SA 4.0. That cannot go into a GPL-3.0-only
program (the license forbids added restrictions, and share-alike needs the same Creative Commons
license), their Terms of Service forbid crawling and storing site material without written
permission, and there is no bulk source API. LuxAlgo's license page asks to be emailed
(partners@luxalgo.com) about redistribution or embedding. Until that is settled none is included.
