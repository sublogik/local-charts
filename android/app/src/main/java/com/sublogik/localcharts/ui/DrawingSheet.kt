package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Context
import android.text.InputFilter
import android.view.inputmethod.EditorInfo
import com.sublogik.localcharts.R
import com.sublogik.localcharts.sync.DrawingChange
import com.sublogik.localcharts.sync.PhoneDrawingTool
import com.sublogik.localcharts.sync.SyncedFavoriteTools
import com.sublogik.localcharts.sync.ToolFavoriteChange
import com.sublogik.localcharts.sync.WorkspaceArtwork
import com.sublogik.localcharts.sync.WorkspaceDrawing
import com.sublogik.localcharts.sync.WorkspaceTemplate

internal fun Context.toolLabel(tool: PhoneDrawingTool): String = getString(
    when (tool) {
        PhoneDrawingTool.HORIZONTAL_LINE -> R.string.drawing_tool_hline
        PhoneDrawingTool.TREND_LINE -> R.string.drawing_tool_trend
        PhoneDrawingTool.RECTANGLE -> R.string.drawing_tool_rect
        PhoneDrawingTool.NOTE -> R.string.drawing_tool_note
        PhoneDrawingTool.TEXT -> R.string.drawing_tool_text
        PhoneDrawingTool.PRICE_LABEL -> R.string.drawing_tool_price
    }
)

internal fun Context.drawingTitle(drawing: WorkspaceDrawing): String {
    if (drawing.filingName.isNotBlank()) return drawing.filingName
    val snippet = drawing.text.trim().replace('\n', ' ').take(40)
    if (snippet.isNotEmpty()) return snippet
    return when (drawing.geometryKind) {
        "horizontal_line" -> getString(R.string.drawing_tool_hline)
        "trend_line" -> getString(R.string.drawing_tool_trend)
        "rectangle" -> getString(R.string.drawing_tool_rect)
        "leader" -> when (drawing.subKind) {
            "note" -> getString(R.string.drawing_tool_note)
            else -> drawing.subKind?.replace('_', ' ')?.replaceFirstChar(Char::uppercase) ?: getString(R.string.drawing_tool_note)
        }
        "annotation" -> when (drawing.subKind) {
            "text" -> getString(R.string.drawing_tool_text)
            "price_label" -> getString(R.string.drawing_tool_price)
            else -> drawing.subKind?.replace('_', ' ')?.replaceFirstChar(Char::uppercase) ?: getString(R.string.drawing_tool_text)
        }
        else -> drawing.geometryKind.replace('_', ' ').replaceFirstChar(Char::uppercase)
    }
}

internal fun Activity.showDrawingTextPanel(
    title: String,
    initial: String,
    maxLength: Int,
    onSave: (String) -> Unit
) {
    val panel = Panel(this, title)
    val input = field(getString(R.string.drawing_text_hint)).apply {
        filters = arrayOf(InputFilter.LengthFilter(maxLength.coerceIn(1, 2_000)))
        setText(initial)
        setSelectAllOnFocus(true)
        contentDescription = getString(R.string.drawing_text_hint)
        imeOptions = EditorInfo.IME_ACTION_DONE
    }
    panel.body.pad(16, 16)
    panel.body.append(input)
    fun save() {
        val text = input.text.toString()
        panel.close()
        onSave(text)
    }
    val save = button(getString(R.string.save), true) { save() }
    input.setOnEditorActionListener { _, action, _ ->
        if (action == EditorInfo.IME_ACTION_DONE) { save(); true } else false
    }
    panel.footer.pad(16, 8)
    panel.footer.append(save)
    panel.show(input)
}

internal fun Activity.showDrawingActions(
    item: WorkspaceArtwork.Item,
    edit: (DrawingChange) -> Unit,
    drawingTemplates: List<WorkspaceTemplate> = emptyList(),
    canSaveTemplate: Boolean = false,
    onSaveTemplate: ((WorkspaceTemplate) -> Unit)? = null
) {
    val drawing = item.drawing
    val sheet = BottomSheet(this, drawingTitle(drawing), fitContent = true)
    if (drawing.supportsText) {
        sheet.body.append(row(getString(R.string.drawing_edit_text), image = R.drawable.lc_forward) {
            sheet.close()
            showDrawingTextPanel(getString(R.string.drawing_edit_text), drawing.text, drawing.textLimit) { text ->
                edit(DrawingChange.Replace(item, drawing.withText(text)))
            }
        })
        sheet.body.line()
    }
    val toolName = drawing.desktopToolName
    val compatible = if (toolName != null && !drawing.isBrush) {
        drawingTemplates.filter { it.isDrawing && it.toolName == toolName }
    } else emptyList()
    if (compatible.isNotEmpty()) {
        sheet.body.append(row(getString(R.string.template_apply_drawing), compatible.size.toString(), R.drawable.lc_forward) {
            sheet.close()
            val picker = BottomSheet(this, getString(R.string.template_apply_drawing), fitContent = true)
            for (tpl in compatible) {
                picker.body.append(row(tpl.title) {
                    picker.close()
                    edit(DrawingChange.Replace(item, tpl.applyToDrawing(drawing)))
                })
                picker.body.line()
            }
            picker.show()
        })
        sheet.body.line()
    }
    if (canSaveTemplate && onSaveTemplate != null && toolName != null && !drawing.isBrush) {
        sheet.body.append(row(getString(R.string.template_save_drawing), image = R.drawable.lc_plus) {
            sheet.close()
            showTemplateNamePanel(getString(R.string.template_save_drawing), drawingTitle(drawing).take(48)) { name ->
                onSaveTemplate(WorkspaceTemplate.createDrawingTemplate(name, drawing))
            }
        })
        sheet.body.line()
    }
    sheet.body.append(row(getString(if (drawing.locked) R.string.drawing_unlock else R.string.drawing_lock)) {
        sheet.close()
        edit(DrawingChange.Replace(item, drawing.withLocked(!drawing.locked)))
    })
    sheet.body.line()
    sheet.body.append(row(getString(if (drawing.hidden) R.string.drawing_show else R.string.drawing_hide)) {
        sheet.close()
        edit(DrawingChange.Replace(item, drawing.withHidden(!drawing.hidden)))
    })
    sheet.body.line()
    sheet.body.append(row(getString(R.string.drawing_delete), image = R.drawable.lc_remove) {
        sheet.close()
        edit(DrawingChange.Replace(item, null))
    })
    sheet.show()
}

internal fun Activity.showDrawingsSheet(
    items: List<WorkspaceArtwork.Item>,
    layoutId: String?,
    canEdit: Boolean,
    place: (PhoneDrawingTool, Boolean) -> Unit,
    select: (WorkspaceArtwork.Item) -> Unit,
    edit: (DrawingChange) -> Unit,
    defaultGlobalScope: Boolean = false,
    onDefaultScopeChanged: ((Boolean) -> Unit)? = null,
    favoriteTools: () -> SyncedFavoriteTools? = { null },
    onToggleToolFavorite: ((ToolFavoriteChange, () -> Unit) -> Unit)? = null,
    drawingTemplates: List<WorkspaceTemplate> = emptyList(),
    canSaveTemplate: Boolean = false,
    onSaveTemplate: ((WorkspaceTemplate) -> Unit)? = null
) {
    val sheet = BottomSheet(this, getString(R.string.sync_drawings))
    var layoutOnly = layoutId != null && !defaultGlobalScope
    if (canEdit) {
        sheet.body.append(section(getString(R.string.drawing_add)))
        if (layoutId != null || onDefaultScopeChanged != null) {
            sheet.body.append(
                segmented(
                    listOf(getString(R.string.draw_sync_global), getString(R.string.draw_sync_layout)),
                    if (layoutOnly) 1 else 0
                ) { idx ->
                    layoutOnly = idx == 1
                    onDefaultScopeChanged?.invoke(idx == 0)
                }
            )
        }
        val favSnapshot = favoriteTools()
        val orderedTools = if (favSnapshot == null) PhoneDrawingTool.entries else {
            val starred = favSnapshot.phoneTools
            starred + PhoneDrawingTool.entries.filterNot { it in starred }
        }
        for (tool in orderedTools) {
            val title = toolLabel(tool)
            if (favSnapshot != null && onToggleToolFavorite != null) {
                var starred = tool in favSnapshot
                val container = box()
                container.append(row(title, image = R.drawable.lc_plus) {
                    sheet.close()
                    place(tool, layoutOnly && layoutId != null)
                }, 1f)
                lateinit var starBtn: android.widget.ImageView
                fun syncStar() {
                    starBtn.setImageResource(if (starred) R.drawable.lc_star_on else R.drawable.lc_star)
                    val desc = getString(if (starred) R.string.favorite_tool_remove else R.string.favorite_tool_add, title)
                    starBtn.contentDescription = desc
                    starBtn.tooltipText = desc
                    starBtn.isSelected = starred
                }
                starBtn = icon(R.drawable.lc_star, "") {
                    val latest = favoriteTools() ?: return@icon
                    val next = tool !in latest
                    starBtn.isEnabled = false
                    onToggleToolFavorite(ToolFavoriteChange(latest, tool, next)) {
                        val updated = favoriteTools()
                        starred = updated?.let { tool in it } ?: next
                        syncStar()
                        starBtn.isEnabled = true
                    }
                }
                syncStar()
                container.append(starBtn)
                sheet.body.append(container)
            } else {
                sheet.body.append(row(title, image = R.drawable.lc_plus) {
                    sheet.close()
                    place(tool, layoutOnly && layoutId != null)
                })
            }
        }
        if (favSnapshot != null && favSnapshot.desktopOnlyCount > 0) {
            sheet.body.append(description(getString(R.string.favorites_desktop_tools, favSnapshot.desktopOnlyCount)))
        }
        sheet.body.line()
    }
    if (items.isEmpty()) {
        sheet.body.append(description(getString(R.string.drawing_none)))
    } else {
        for (item in items.asReversed()) {
            val d = item.drawing
            val details = buildList {
                add(getString(if (d.layout != null) R.string.drawing_scope_layout else R.string.drawing_scope_global))
                if (d.hidden) add(getString(R.string.drawing_hidden))
                if (d.locked) add(getString(R.string.drawing_locked))
            }.joinToString(" · ")
            sheet.body.append(row(drawingTitle(d), details, R.drawable.lc_forward) {
                sheet.close()
                if (canEdit) {
                    select(item)
                    showDrawingActions(item, edit, drawingTemplates, canSaveTemplate, onSaveTemplate)
                }
            })
            sheet.body.line()
        }
    }
    sheet.show()
}
