# Panels in slots, tabs and windows

A place of a layout's grid holds charts and panels. A panel is one view (`workspace::panel::view::PanelView`)
wherever it is drawn: in a slot, in a tab of its own, or in a window of its own. The last two are a
tab with one slot (`Panels::alone`); its bar is the same bar.

| Where | What |
| --- | --- |
| `model::panel` | `PanelKind`, `Panel` (a kind and its settings), `slot` (`Content`, `Slot`, `Arrangement`), `record` (what is written), `sleep` (`Wakefulness`, `Kept`, `Larder`) |
| `store::panel` | The tables `panel_layout`, `panel_template`, `panel_drawing`, conversion, and the one way to any layout (`layouts`, `put_layout`, `edit_layout`, `delete_layout`) |
| `ui::panel` | The slot bar, the link badge and its menu, the sleeping table, the question |
| `workspace::panel` | The changes, links, moves, sleep and drawing of a tab's panels |
| `workspace::panel::home` | What a slot in a tab of its own still has of the layout it left |
| `app::panels` | Moving a content between tabs and windows, having the slots that left agree with their layouts, sleep of hidden tabs, and window places after an older version ran |

## Slots

A chart alone in its place with the usual link is just its id in the columns, as it always was. Every
other place is a `Slot` whose id stands in the columns. `Arrangement::settle` keeps that rule after
each change, so a layout whose last panel is closed is written like any chart layout. The tab still
owns every chart, stacked ones included; what is behind another content is not fetched for.

`Content` is matched exhaustively, without `_`.

## Adding a kind

1. Give it a `PanelView` in `workspace::panel::view` and open it in `view::open`.
2. List it in `PanelKind::OFFERED`. Kinds not listed there exist in the format and are offered nowhere.
3. Its settings are kept through `PanelAction::Keep`. What this version cannot read stays as raw JSON.
4. `show` takes no lock another panel or the paper host holds (`render_grid` runs under the latter).

The watchlist and the screener have one set of egui ids for the whole window, so one of each is live in
a tab. The others say where it is and offer "Show here".

## Saving

No row that older versions read has a new field. A layout with a panel, a stack or a slot link is a
row of its own kind:

- **Layouts, templates, drawings within such a layout**: the three tables above. Older versions neither
  list nor rewrite them. A row says its `version`; one of a newer version is not listed, not written
  over and not deleted. A save carries over every field it does not know (`record::carry_unknown`).
  Conversion preserves any existing drawing version and rolls back if a destination id is taken.
  A drawing with a newer record version or an unreadable body keeps its id and raw fields. It
  stays out of the shared list and cannot be replaced or removed, even on a change of scope.
  Deleting a layout leaves a drawing of a newer version where it is, and takes a chart layout of the
  same id along (an old copy another device brought back, which the list does not show).
- **Tabs**: a row of the `tab` table with `"kind": "panels"` and its charts under `workspace`, so that
  older versions read it as `Unknown` and write it back as it is.
- **Windows**: an older version saves the windows without those tabs. `session.panels.v1` has the last
  arrangement of this version, and `app::panels::stored_desktop` puts the tabs back in their places.

A saved layout of charts alone takes no panel before the person answers: a new layout (the default), or
convert this one. Converting writes the new row before the old one goes, in one transaction, and moves
the drawings shared within it. Until sync carries these kinds (`record::SYNCED`), a layout that sync
knows is not converted (`Store::can_convert_layout`): not while sync is on, not while it is switched
off, and not after unpairing, as the links in `sync_entity` and the note of the workspace that was left
(`localCharts.deviceSync.left`) come back into force later. The other devices would then delete the
layout and get nothing for it. This check includes the separate records of chart drawings and
shared drawings, even when the layout itself has no record. An unreadable sync history also stops
conversion.

`app/panel_tests.rs` plays the older version, with its row types copied field for field.

## Links

`SlotLink::AsTab` (the default) leaves a slot in the layout's switches and the tab's colour.
`Group(n)` and `Unlinked` take it out of both. Groups belong to the layout and have no upper number;
the first nine have the colours of [Tab Linking](tab-linking.md). A slot that left for a tab of its own
is still in the groups of the layout it left. Only the content in front speaks and is told; panels take
part in the symbol alone.

## Sleep

| State | When | What stays |
| --- | --- | --- |
| Live | Drawn | Everything |
| Warm | Hidden under 30 s | The data; every request is given up at once |
| Asleep | Longer | `Kept`: rows in view, scroll, sort, selection. 256 KB each, 8 MB for all, oldest dropped |
| Closed | | The settings |

A hidden chart sleeps after 10 minutes, once its candles are in the disk cache. It stays awake while a
script alert, a reader of its series or a script that would not say the same again needs it
(`workspace::chart::rest`). The screener does not run by itself on waking: its old results stay until
"Run again". A view whose `Kept` holds something the person may have hidden since takes it out before
each drawing (`PanelView::censor`). Portfolio amounts stay masked while the host or its privacy
preference cannot be read.

What reads a chart without drawing it (the MCP tools and Doji) wakes it first
(`ChartWorkspace::rouse_for_reading`). Its candles are back at once; results of its scripts are not until
it is drawn.

## Moving

The app moves a content within one update, between two saves of the session, so it is always in exactly
one saved tab. A chart with a script alert cannot move: the alert names its tab.

A slot in a tab of its own stays part of the layout it left, its home (`panel::home`): it is in its link
groups and shows and edits the drawings shared within it. A saved layout's are in the store. Those of a
layout never saved are held by its tab, and `TabState::meet_homes` carries them once a frame: what was
done in the slot's tab first, then what home says. Home is a layout and not just a tab: once the tab
shows another one, nothing goes back there until the layout is open there again. A first save gives an
unnamed home its id. Save a Copy opens a different layout, even if a return is already pending.
If the home layout is deleted or an unnamed home is gone, the slot keeps copies of the drawings.
Saving the slot as its own layout also gives it independent copies. A chart that needs no slot goes
back into a chart layout without a question.
