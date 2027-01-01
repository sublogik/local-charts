package com.sublogik.localcharts.drawing

import android.app.Activity
import android.content.ClipboardManager
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.BitmapFactory
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.Toast
import com.sublogik.localcharts.R
import com.sublogik.localcharts.ui.*

/** Localized display strings for drawing families, magnet modes, and point hints. */
internal object DrawingLabels {
    fun familyTitle(context: Context, family: DrawingFamily): String = context.getString(
        when (family) {
            DrawingFamily.LINES_CHANNELS -> R.string.draw_family_lines
            DrawingFamily.PITCHFORKS -> R.string.draw_family_pitchforks
            DrawingFamily.FIBONACCI -> R.string.draw_family_fibonacci
            DrawingFamily.GANN -> R.string.draw_family_gann
            DrawingFamily.PATTERNS_WAVES -> R.string.draw_family_patterns
            DrawingFamily.FORECAST_VOLUME -> R.string.draw_family_forecast
            DrawingFamily.SHAPES_BRUSHES -> R.string.draw_family_shapes
            DrawingFamily.ANNOTATIONS_CONTENT -> R.string.draw_family_annotations
            DrawingFamily.MEASURE -> R.string.draw_ruler
        }
    )

    fun toolTitle(context: Context, tool: DrawingTool): String =
        if (tool == DrawingTool.RULER) context.getString(R.string.draw_ruler) else tool.defaultLabel

    fun placementBadge(context: Context, tool: DrawingTool): String = when (val p = tool.placement) {
        PlacementMode.Single -> context.getString(R.string.draw_pts_single)
        is PlacementMode.FixedPoints -> context.getString(R.string.draw_pts_fixed, p.count)
        PlacementMode.Freehand -> context.getString(R.string.draw_pts_freehand)
        is PlacementMode.Open -> context.getString(R.string.draw_pts_open)
    }

    fun magnetLabel(context: Context, mode: MagnetMode): String = context.getString(
        when (mode) {
            MagnetMode.OFF -> R.string.draw_magnet_off
            MagnetMode.WEAK -> R.string.draw_magnet_weak
            MagnetMode.STRONG -> R.string.draw_magnet_strong
        }
    )
}

/**
 * Contextual 48 dp flat drawing bar shown above the chart toolbar when a drawing tool is armed,
 * a drawing is selected, or a temporary ruler measurement is active.
 */
internal class DrawingOverlayBar(
    private val host: Activity,
    private val engine: DrawingEngine,
    private val onOpenToolbox: () -> Unit,
    private val onOpenEditor: (ChartDrawing) -> Unit,
    private val onOpenList: () -> Unit,
    private val onFinishDraft: (Boolean) -> Unit,
    private val onPrefsChanged: () -> Unit,
    private val isReadOnly: () -> Boolean = { false }
) {
    val root: LinearLayout = host.box(true).apply {
        setBackgroundColor(host.palette.panel)
        visibility = View.GONE
    }
    private val strip = host.box().apply {
        minimumHeight = host.d(48)
        setPaddingRelative(host.d(6), 0, host.d(6), 0)
    }
    private val scroll = HorizontalScrollView(host).apply {
        isHorizontalScrollBarEnabled = false
        addView(strip)
    }

    init {
        root.line()
        root.addView(scroll, LinearLayout.LayoutParams(-1, host.d(48)))
    }

    fun refresh() {
        val prompt = engine.placementPrompt()
        val selected = engine.selectedDrawing
        val ruler = engine.ruler
        if (prompt == null && selected == null && ruler == null) {
            root.visibility = View.GONE
            return
        }
        root.visibility = View.VISIBLE
        strip.removeAllViews()

        when {
            prompt != null -> renderArmed(prompt)
            selected != null -> renderSelected(selected)
            ruler != null -> renderRuler(ruler)
        }
    }

    private fun renderArmed(prompt: PlacementPrompt) = with(host) {
        // Tool chip + step instruction
        val header = box(true).apply {
            pad(8, 2)
            append(label(DrawingLabels.toolTitle(host, prompt.tool), 13, strong = true).single())
            append(label(prompt.stepText, 11, palette.muted).single())
            action(getString(R.string.draw_tools), color = palette.fill, click = onOpenToolbox)
        }
        strip.addView(header, LinearLayout.LayoutParams(-2, d(48)).apply { marginEnd = d(4) })

        if (prompt.canUndoPoint) {
            strip.append(icon(R.drawable.lc_undo, getString(R.string.draw_undo_point)) {
                engine.undoDraftPoint()
            })
        }
        if (prompt.canFinish) {
            strip.append(button(getString(R.string.draw_finish), primary = true) { onFinishDraft(false) })
        }
        if (prompt.canClose) {
            strip.append(button(getString(R.string.draw_close_shape)) { onFinishDraft(true) })
        }
        // Magnet toggle
        strip.append(chipButton(DrawingLabels.magnetLabel(host, engine.magnetMode), engine.magnetMode != MagnetMode.OFF) {
            engine.cycleMagnet()
            onPrefsChanged()
        })
        // Repeat drawing toggle
        strip.append(chipButton(
            getString(if (engine.keepDrawing) R.string.draw_repeat_on else R.string.draw_repeat_off),
            engine.keepDrawing
        ) {
            engine.toggleKeepDrawing()
            onPrefsChanged()
        })
        if (engine.canUndo) {
            strip.append(icon(R.drawable.lc_undo, getString(R.string.draw_undo)) { engine.undo() })
        }
        if (engine.canRedo) {
            strip.append(icon(R.drawable.lc_redo, getString(R.string.draw_redo)) { engine.redo() })
        }
        strip.append(icon(R.drawable.lc_close, getString(R.string.cancel)) { engine.cancelDraft() })
    }

    private fun renderSelected(d: ChartDrawing) = with(host) {
        if (isReadOnly()) {
            strip.append(label(DrawingLabels.toolTitle(host, d.tool), 13, strong = true).apply {
                pad(10, 0)
                minimumHeight = d(48)
            })
            strip.append(icon(R.drawable.lc_close, getString(R.string.done)) { engine.clearSelection() })
            return@with
        }
        strip.append(chipButton(DrawingLabels.toolTitle(host, d.tool), true) { onOpenEditor(d) })
        strip.append(icon(if (d.locked) R.drawable.lc_lock else R.drawable.lc_unlock,
            getString(if (d.locked) R.string.draw_unlock else R.string.draw_lock)) {
            engine.toggleLock(d.id)
        })
        strip.append(icon(R.drawable.lc_eye_off, getString(R.string.draw_hide)) {
            engine.toggleHidden(d.id)
        })
        strip.append(icon(R.drawable.lc_copy, getString(R.string.draw_duplicate)) {
            engine.duplicate(d.id)
        })
        strip.append(icon(R.drawable.lc_remove, getString(R.string.draw_delete)) {
            engine.delete(d.id)
        })
        if (engine.canUndo) {
            strip.append(icon(R.drawable.lc_undo, getString(R.string.draw_undo)) { engine.undo() })
        }
        if (engine.canRedo) {
            strip.append(icon(R.drawable.lc_redo, getString(R.string.draw_redo)) { engine.redo() })
        }
        strip.append(icon(R.drawable.lc_layers, getString(R.string.draw_list_title, engine.drawings.size)) { onOpenList() })
        strip.append(icon(R.drawable.lc_close, getString(R.string.done)) { engine.clearSelection() })
    }

    private fun renderRuler(m: RulerMeasurement) = with(host) {
        val summary = DrawingGeometry.formatMeasureSummary(m)
        strip.append(label("${getString(R.string.draw_ruler)} · $summary", 13, strong = true).apply {
            pad(10, 0)
            minimumHeight = d(48)
        })
        strip.append(icon(R.drawable.lc_close, getString(R.string.done)) { engine.dismissRuler() })
    }

    private fun chipButton(caption: String, active: Boolean, click: () -> Unit) =
        host.label(caption, 12, if (active) host.palette.text else host.palette.muted, strong = active).apply {
            gravity = Gravity.CENTER
            pad(10, 4)
            action(caption, color = if (active) host.palette.fill else 0, click = click)
        }
}

/** Optional Device Sync drawing scope toggle displayed in the Drawing Toolbox & Editor when paired. */
internal data class DrawingSyncScopeControl(
    val isGlobal: () -> Boolean,
    val hasActiveLayout: Boolean,
    val onChange: (Boolean) -> Unit
)

/** Opens the complete 86-tool + temporary Ruler toolbox BottomSheet with search, favorites, magnet, and repeat controls. */
internal fun Activity.showDrawingToolbox(
    engine: DrawingEngine,
    onPrefsChanged: () -> Unit,
    onOpenList: () -> Unit,
    readOnly: Boolean = false,
    syncScope: DrawingSyncScopeControl? = null
) {
    if (readOnly) {
        engine.selectTool(DrawingTool.RULER)
        return
    }
    val sheet = BottomSheet(this, getString(R.string.draw_tools), fraction = 0.84f)
    var query = ""
    var selectedTab = 0 // 0 = All, 1 = Favorites, 2..9 = DrawingFamily.CATALOG

    val searchBox = field(getString(R.string.draw_search_hint)).apply {
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
    }
    val tabHost = box(true)
    val listHost = box(true)

    fun renderTools() {
        listHost.removeAllViews()
        val tools: List<DrawingTool> = when {
            query.isNotBlank() -> DrawingTool.search(
                query,
                includeRuler = true,
                titleOf = { DrawingLabels.toolTitle(this, it) },
                familyTitleOf = { DrawingLabels.familyTitle(this, it) }
            )
            selectedTab == 1 -> engine.favoriteTools
            selectedTab >= 2 -> DrawingTool.inFamily(DrawingFamily.CATALOG[selectedTab - 2])
            else -> DrawingTool.ALL_86
        }

        // Quick-access controls when not actively searching
        if (query.isBlank() && selectedTab == 0) {
            listHost.append(box().apply {
                pad(12, 4)
                append(button(getString(R.string.draw_ruler)) {
                    engine.selectTool(DrawingTool.RULER)
                    sheet.close()
                })
                append(button(DrawingLabels.magnetLabel(this@showDrawingToolbox, engine.magnetMode)) {
                    engine.cycleMagnet()
                    onPrefsChanged()
                    renderTools()
                })
                append(button(getString(if (engine.keepDrawing) R.string.draw_repeat_on else R.string.draw_repeat_off)) {
                    engine.toggleKeepDrawing()
                    onPrefsChanged()
                    renderTools()
                })
            })
            if (engine.drawings.isNotEmpty()) {
                listHost.append(row(getString(R.string.draw_list_title, engine.drawings.size), image = R.drawable.lc_forward) {
                    sheet.close()
                    onOpenList()
                })
            }
            listHost.line()
            if (engine.favoriteTools.isNotEmpty()) {
                listHost.append(section(getString(R.string.draw_favorites)))
                for (fav in engine.favoriteTools) {
                    listHost.append(toolRow(fav, engine, onPrefsChanged) {
                        engine.selectTool(fav)
                        sheet.close()
                    })
                }
                listHost.line()
            }
        }

        if (tools.isEmpty()) {
            listHost.append(description(getString(R.string.no_results)))
            return
        }

        var lastFamily: DrawingFamily? = null
        for (tool in tools) {
            if (query.isBlank() && selectedTab == 0 && tool.family != lastFamily) {
                lastFamily = tool.family
                listHost.append(section(DrawingLabels.familyTitle(this, tool.family)))
            }
            listHost.append(toolRow(tool, engine, onPrefsChanged) {
                engine.selectTool(tool)
                sheet.close()
            })
        }
    }

    fun renderTabs() {
        tabHost.removeAllViews()
        val names = buildList {
            add(getString(R.string.draw_all_tools))
            add(getString(R.string.draw_favorites))
            for (fam in DrawingFamily.CATALOG) add(DrawingLabels.familyTitle(this@showDrawingToolbox, fam))
        }
        tabHost.append(tabs(names, selectedTab) { idx ->
            selectedTab = idx
            renderTabs()
            renderTools()
        }.apply { pad(12, 4) })
    }

    sheet.header.append(box().apply {
        pad(16, 6)
        append(searchBox, 1f)
    })
    if (syncScope != null) {
        val scopeNote = label(getString(R.string.draw_sync_outside_layout_note), 12, palette.muted).apply {
            pad(16, 2)
            visibility = if (!syncScope.hasActiveLayout && !syncScope.isGlobal()) View.VISIBLE else View.GONE
        }
        sheet.header.append(segmented(
            listOf(getString(R.string.draw_sync_global), getString(R.string.draw_sync_layout)),
            if (syncScope.isGlobal()) 0 else 1
        ) { idx ->
            val global = idx == 0
            syncScope.onChange(global)
            scopeNote.visibility = if (!syncScope.hasActiveLayout && !global) View.VISIBLE else View.GONE
        })
        sheet.header.append(scopeNote)
    }
    sheet.header.append(tabHost)
    sheet.header.line()
    sheet.body.append(listHost)

    searchBox.changes { text ->
        query = text
        tabHost.visibility = if (query.isBlank()) View.VISIBLE else View.GONE
        renderTools()
    }

    renderTabs()
    renderTools()
    sheet.show()
}

private fun Activity.toolRow(
    tool: DrawingTool,
    engine: DrawingEngine,
    onPrefsChanged: () -> Unit,
    onPick: () -> Unit
): View = box().apply {
    minimumHeight = d(52)
    setPaddingRelative(d(16), d(4), d(8), d(4))
    val detail = if (tool.isTemporary) getString(R.string.draw_ruler_temporary)
    else "${DrawingLabels.familyTitle(this@toolRow, tool.family)} · ${DrawingLabels.placementBadge(this@toolRow, tool)}"
    val main = box(true).apply {
        append(label(DrawingLabels.toolTitle(this@toolRow, tool), 15, strong = engine.activeTool == tool).single())
        append(label(detail, 12, palette.muted).single())
        action(DrawingLabels.toolTitle(this@toolRow, tool), click = onPick)
    }
    append(main, 1f)
    if (!tool.isTemporary) {
        val starBtn = ImageView(this@toolRow).apply {
            scaleType = ImageView.ScaleType.CENTER
            fun syncIcon() {
                val starred = engine.isFavorite(tool)
                setImageResource(if (starred) R.drawable.lc_star_on else R.drawable.lc_star)
                imageTintList = ColorStateList.valueOf(if (starred) palette.amber else palette.muted)
                contentDescription = getString(if (starred) R.string.draw_star_remove else R.string.draw_star_add)
            }
            syncIcon()
            action {
                engine.toggleFavorite(tool)
                onPrefsChanged()
                syncIcon()
            }
        }
        addView(starBtn, LinearLayout.LayoutParams(d(48), d(48)))
    }
}

/** Live-applying Drawing Style & Properties BottomSheet (no Save button). */
internal fun Activity.showDrawingEditor(
    drawingId: Long,
    engine: DrawingEngine,
    store: DrawingStore,
    onImageSaved: (String, ByteArray) -> Unit = { _, _ -> },
    syncScope: DrawingSyncScopeControl? = null
) {
    val initial = engine.drawings.firstOrNull { it.id == drawingId } ?: return
    val sheet = BottomSheet(this, DrawingLabels.toolTitle(this, initial.tool), fraction = 0.78f)
    val body = sheet.body

    fun current(): ChartDrawing? = engine.drawings.firstOrNull { it.id == drawingId }

    if (syncScope != null) {
        val drawingScopeDetail = getString(
            if (initial.scopeLayout != null) R.string.draw_sync_layout else R.string.draw_sync_global
        )
        body.append(section(getString(R.string.draw_sync_scope_title)))
        body.append(description(drawingScopeDetail))
        body.append(segmented(
            listOf(getString(R.string.draw_sync_global), getString(R.string.draw_sync_layout)),
            if (syncScope.isGlobal()) 0 else 1
        ) { idx ->
            syncScope.onChange(idx == 0)
        })
        body.line()
    }

    // 1. Color swatches (8 high-contrast data colors)
    val swatches = intArrayOf(
        0xFF2962FF.toInt(), 0xFF089981.toInt(), 0xFFF23645.toInt(), 0xFFFF9F0A.toInt(),
        0xFF9C27B0.toInt(), 0xFF00BCD4.toInt(), 0xFFE91E63.toInt(), 0xFFF4F5F3.toInt()
    )
    body.append(section(getString(R.string.draw_color)))
    body.append(HorizontalScrollView(this).apply {
        isHorizontalScrollBarEnabled = false
        val strip = box().apply { pad(12, 4) }
        for (color in swatches) {
            val cell = android.widget.FrameLayout(this@showDrawingEditor).apply {
                val dot = View(this@showDrawingEditor).apply {
                    background = plate(color, 18, palette.edge)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                }
                addView(dot, android.widget.FrameLayout.LayoutParams(d(32), d(32), Gravity.CENTER))
                action(getString(R.string.draw_color)) {
                    engine.updateStyle(drawingId) { st ->
                        val alpha = (st.fillColor ushr 24) and 0xFF
                        st.copy(
                            strokeColor = color,
                            fillColor = (color and 0x00FFFFFF) or (alpha shl 24),
                            textColor = color
                        )
                    }
                }
            }
            strip.addView(cell, LinearLayout.LayoutParams(d(48), d(48)))
        }
        addView(strip)
    })

    // 2. Stroke width
    body.append(section(getString(R.string.draw_width)))
    val widths = listOf(1f, 1.5f, 2f, 3f, 4f, 6f)
    body.append(box().apply {
        pad(12, 4)
        for (w in widths) {
            val txt = if (w == w.toInt().toFloat()) "${w.toInt()}px" else "${w}px"
            append(button(txt) {
                engine.updateStyle(drawingId) { it.copy(strokeWidth = w) }
            }, 1f)
        }
    })

    // 3. Line dash
    body.append(section(getString(R.string.draw_dash)))
    body.append(segmented(
        listOf(getString(R.string.draw_solid), getString(R.string.draw_dashed), getString(R.string.draw_dotted)),
        initial.style.dash.ordinal
    ) { idx ->
        engine.updateStyle(drawingId) { it.copy(dash = LineDash.entries[idx]) }
    })

    // 4. Fill & Extension toggles
    if (initial.tool.supportsFill) {
        body.append(toggle(getString(R.string.draw_fill), initial.style.fillEnabled) { on ->
            engine.updateStyle(drawingId) { it.copy(fillEnabled = on) }
        }.apply { pad(12) })
    }
    if (initial.tool.supportsExtend) {
        body.append(toggle(getString(R.string.draw_extend_left), initial.style.extendLeft) { on ->
            engine.updateStyle(drawingId) { it.copy(extendLeft = on) }
        }.apply { pad(12) })
        body.append(toggle(getString(R.string.draw_extend_right), initial.style.extendRight) { on ->
            engine.updateStyle(drawingId) { it.copy(extendRight = on) }
        }.apply { pad(12) })
    }

    // 5. Text / Note / Callout / Signpost content
    if (initial.tool.supportsText) {
        body.append(section(getString(R.string.draw_text_label)))
        val textField = field(getString(R.string.draw_text_hint)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
            setText(initial.text)
            changes { engine.updateText(drawingId, it) }
        }
        body.append(box().apply { pad(16, 4); append(textField, 1f) })
    }

    // 6. Specialized content editors (Position reverse, Image clipboard paste, Post URL, Table cell 0,0)
    if (initial.tool == DrawingTool.LONG_POSITION || initial.tool == DrawingTool.SHORT_POSITION) {
        body.append(row(getString(R.string.draw_reverse_position)) {
            engine.reversePosition(drawingId)
        })
    }
    if (initial.tool == DrawingTool.IMAGE) {
        body.append(row(getString(R.string.draw_paste_image)) {
            val pasted = pasteImageFromClipboard(this, store)
            if (pasted != null) {
                onImageSaved(pasted.first.asset, pasted.second)
                engine.updateImage(drawingId, pasted.first)
                Toast.makeText(this, R.string.draw_paste_image_ok, Toast.LENGTH_SHORT).show()
            } else {
                Toast.makeText(this, R.string.draw_paste_image_none, Toast.LENGTH_SHORT).show()
            }
        })
    }
    if (initial.tool == DrawingTool.POST) {
        body.append(section(getString(R.string.draw_post_url)))
        val urlField = field("https://x.com/.../status/...").apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI
            setText(initial.post?.url.orEmpty())
            changes { raw ->
                val parsed = PostRef.parse(raw)
                if (parsed != null) {
                    error = null
                    engine.updatePost(drawingId, parsed)
                } else if (raw.isNotBlank()) {
                    error = getString(R.string.draw_post_invalid)
                }
            }
        }
        body.append(box().apply { pad(16, 4); append(urlField, 1f) })
    }
    if (initial.tool == DrawingTool.TABLE) {
        val tbl = initial.table ?: TableContent()
        body.append(section(getString(R.string.draw_table_cell, 1, 1)))
        val cellField = EditText(this).apply {
            setTextColor(palette.text)
            setHintTextColor(palette.muted)
            background = surface(palette.fill, 9)
            pad(12, 8)
            minimumHeight = d(48)
            setText(tbl.cellAt(0, 0))
            changes { v ->
                val latest = current()?.table ?: TableContent()
                engine.updateTable(drawingId, latest.withCell(0, 0, v))
            }
        }
        body.append(box().apply { pad(16, 4); append(cellField, 1f) })
    }

    // 7. Stacking order
    body.line()
    body.append(section(getString(R.string.draw_order)))
    body.append(box().apply {
        pad(12, 4)
        append(button(getString(R.string.draw_front)) { engine.bringToFront(drawingId) }, 1f)
        append(button(getString(R.string.draw_forward)) { engine.bringForward(drawingId) }, 1f)
        append(button(getString(R.string.draw_backward)) { engine.sendBackward(drawingId) }, 1f)
        append(button(getString(R.string.draw_back)) { engine.sendToBack(drawingId) }, 1f)
    })

    // 8. Lock / Visibility / Duplicate / Delete
    body.line()
    body.append(toggle(getString(R.string.draw_lock), initial.locked) { _ ->
        engine.toggleLock(drawingId)
    }.apply { pad(12) })
    body.append(toggle(getString(R.string.draw_hide), initial.hidden) { _ ->
        engine.toggleHidden(drawingId)
    }.apply { pad(12) })
    body.append(box().apply {
        pad(12, 8)
        append(button(getString(R.string.draw_duplicate)) {
            engine.duplicate(drawingId)
            sheet.close()
        }, 1f)
        append(button(getString(R.string.draw_delete)) {
            engine.delete(drawingId)
            sheet.close()
        }, 1f)
    })
    sheet.show()
}

/** Shows the chart's Object List (topmost first) so hidden/locked drawings stay manageable. */
internal fun Activity.showDrawingList(
    engine: DrawingEngine,
    onEdit: (ChartDrawing) -> Unit
) {
    val sheet = BottomSheet(this, getString(R.string.draw_list_title, engine.drawings.size), fraction = 0.72f)
    val listHost = box(true)
    sheet.body.append(listHost)

    fun render() {
        listHost.removeAllViews()
        val items = engine.drawings.reversed() // Topmost first
        if (items.isEmpty()) {
            listHost.append(description(getString(R.string.draw_list_empty)))
            return
        }
        for (d in items) {
            val status = buildList {
                if (d.locked) add(getString(R.string.draw_locked_badge))
                if (d.hidden) add(getString(R.string.draw_hidden_badge))
                if (d.text.isNotBlank()) add(d.text.take(20))
            }.joinToString(" · ")
            val rowView = box().apply {
                minimumHeight = d(54)
                setPaddingRelative(d(16), d(4), d(8), d(4))
                append(box(true).apply {
                    append(label(DrawingLabels.toolTitle(this@showDrawingList, d.tool), 15,
                        if (d.hidden) palette.muted else palette.text, strong = d.id == engine.selectedId).single())
                    if (status.isNotEmpty()) append(label(status, 12, palette.muted).single())
                    action {
                        engine.select(d.id)
                        sheet.close()
                        onEdit(d)
                    }
                }, 1f)
                append(icon(if (d.hidden) R.drawable.lc_eye_off else R.drawable.lc_eye,
                    getString(if (d.hidden) R.string.draw_show else R.string.draw_hide)) {
                    engine.toggleHidden(d.id)
                    render()
                })
                append(icon(if (d.locked) R.drawable.lc_lock else R.drawable.lc_unlock,
                    getString(if (d.locked) R.string.draw_unlock else R.string.draw_lock)) {
                    engine.toggleLock(d.id)
                    render()
                })
                append(icon(R.drawable.lc_remove, getString(R.string.draw_delete)) {
                    engine.delete(d.id)
                    render()
                })
            }
            listHost.append(rowView)
            listHost.line()
        }
        listHost.append(box().apply {
            pad(12, 8)
            append(button(getString(R.string.draw_clear_all)) {
                engine.clearAll()
                sheet.close()
            }, 1f)
        })
    }

    render()
    sheet.show()
}

/** Reads a PNG or JPEG image URI from Android's clipboard and stores it in [DrawingStore]. */
internal fun pasteImageFromClipboard(context: Context, store: DrawingStore): Pair<ImageRef, ByteArray>? {
    val cm = context.getSystemService(ClipboardManager::class.java) ?: return null
    val clip = cm.primaryClip ?: return null
    if (clip.itemCount == 0) return null
    val uri = clip.getItemAt(0).uri ?: return null
    val bytes = runCatching {
        context.contentResolver.openInputStream(uri)?.use { it.readBytes() }
    }.getOrNull() ?: return null
    val hash = store.saveImageAsset(bytes).getOrNull() ?: return null
    val opts = BitmapFactory.Options().apply { inJustDecodeBounds = true }
    BitmapFactory.decodeByteArray(bytes, 0, bytes.size, opts)
    if (opts.outWidth !in 1..2000 || opts.outHeight !in 1..2000) return null
    return ImageRef.defaultFor(hash, "pasted.png", opts.outWidth, opts.outHeight) to bytes
}
