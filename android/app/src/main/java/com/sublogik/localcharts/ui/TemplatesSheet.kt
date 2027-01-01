package com.sublogik.localcharts.ui

import android.app.Activity
import android.text.InputFilter
import android.view.inputmethod.EditorInfo
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.sync.PreferenceChange
import com.sublogik.localcharts.sync.SyncedPreferences
import com.sublogik.localcharts.sync.TemplateChange
import com.sublogik.localcharts.sync.WorkspaceTemplate

internal fun Activity.showTemplateNamePanel(
    title: String,
    initial: String,
    onSave: (String) -> Unit
) {
    val panel = Panel(this, title)
    val input = field(getString(R.string.template_name)).apply {
        filters = arrayOf(InputFilter.LengthFilter(48))
        setText(initial)
        setSelectAllOnFocus(true)
        contentDescription = getString(R.string.template_name)
        imeOptions = EditorInfo.IME_ACTION_DONE
    }
    panel.body.pad(16, 16)
    panel.body.append(input)
    fun save() {
        val clean = input.text.toString().trim()
        if (clean.isEmpty() || clean.any(Char::isISOControl)) return
        panel.close()
        onSave(clean)
    }
    val save = button(getString(R.string.save), true) { save() }
    input.setOnEditorActionListener { _, action, _ ->
        if (action == EditorInfo.IME_ACTION_DONE) { save(); true } else false
    }
    panel.footer.pad(16, 8)
    panel.footer.append(save)
    panel.show(input)
}

internal fun Activity.showTemplatesSheet(
    store: MobileState,
    templates: List<WorkspaceTemplate>,
    preferences: SyncedPreferences?,
    applyOptions: (ChartOptions) -> Unit,
    editTemplate: ((TemplateChange, () -> Unit) -> Unit)?,
    editPreference: ((PreferenceChange, () -> Unit) -> Unit)?,
    onThemeChanged: (ThemeMode) -> Unit
) {
    val sheet = BottomSheet(this, getString(R.string.sync_templates))
    val canEditTemplates = preferences?.sharingTemplates == true && editTemplate != null
    val canEditPrefs = preferences?.sharingPreferences == true && editPreference != null
    val chartTemplates = templates.filter { it.isChart }
    val drawingTemplates = templates.filter { it.isDrawing }
    val appThemes = templates.filter { it.isAppTheme }
    val defaultId = preferences?.defaultTemplateId

    sheet.body.append(section(getString(R.string.templates_chart)))
    if (canEditTemplates) {
        sheet.body.append(row(getString(R.string.template_save_current), image = R.drawable.lc_plus) {
            sheet.close()
            showTemplateNamePanel(getString(R.string.template_save_current), "") { name ->
                val created = WorkspaceTemplate.createChartTemplate(name, store.options)
                editTemplate!!(TemplateChange.Create(created)) {}
            }
        })
        sheet.body.line()
    }
    if (chartTemplates.isEmpty()) {
        sheet.body.append(description(getString(R.string.template_none)))
    } else {
        for (tpl in chartTemplates) {
            val preview = tpl.applyToChartOptions(ChartOptions())
            val details = buildList {
                if (tpl.idString == defaultId) add(getString(R.string.template_default))
                add(getString(if (preview.candles) R.string.candle_chart else R.string.line_chart))
                if (preview.grid) add(getString(R.string.grid))
            }.joinToString(" · ")
            sheet.body.append(row(tpl.title, details, R.drawable.lc_forward) {
                sheet.close()
                showChartTemplateActions(
                    tpl, tpl.idString == defaultId, store, preferences,
                    canEditTemplates, canEditPrefs, applyOptions, editTemplate, editPreference
                )
            })
            sheet.body.line()
        }
    }

    if (drawingTemplates.isNotEmpty()) {
        sheet.body.append(section(getString(R.string.templates_drawing)))
        for (tpl in drawingTemplates) {
            val toolText = tpl.phoneTool?.let(::toolLabel) ?: tpl.toolName.orEmpty()
            sheet.body.append(row(tpl.title, toolText, if (canEditTemplates) R.drawable.lc_forward else 0) {
                if (canEditTemplates) {
                    sheet.close()
                    showSimpleTemplateActions(tpl, editTemplate!!)
                }
            })
            sheet.body.line()
        }
    }

    if (appThemes.isNotEmpty()) {
        sheet.body.append(section(getString(R.string.templates_themes)))
        for (theme in appThemes) {
            val baseIsLight = theme.themeBase?.contains("light", ignoreCase = true) == true
            val detail = getString(if (baseIsLight) R.string.theme_light else R.string.theme_dark)
            sheet.body.append(row(theme.title, detail, R.drawable.lc_forward) {
                sheet.close()
                showThemeTemplateActions(theme, baseIsLight, store, canEditTemplates, editTemplate, onThemeChanged)
            })
            sheet.body.line()
        }
    }
    sheet.show()
}

private fun Activity.showChartTemplateActions(
    template: WorkspaceTemplate,
    isDefault: Boolean,
    store: MobileState,
    preferences: SyncedPreferences?,
    canEditTemplates: Boolean,
    canEditPrefs: Boolean,
    applyOptions: (ChartOptions) -> Unit,
    editTemplate: ((TemplateChange, () -> Unit) -> Unit)?,
    editPreference: ((PreferenceChange, () -> Unit) -> Unit)?
) {
    val actions = BottomSheet(this, template.title, fitContent = true)
    actions.body.append(row(getString(R.string.template_apply)) {
        actions.close()
        val updated = template.applyToChartOptions(store.options)
        store.options = updated
        applyOptions(updated)
    })
    actions.body.line()
    val numericId = template.idString.toLongOrNull()
    if (canEditPrefs && numericId != null && !isDefault && editPreference != null) {
        actions.body.append(row(getString(R.string.template_set_default)) {
            actions.close()
            editPreference(PreferenceChange.SetDefaultTemplate(preferences?.defaultTemplate, numericId)) {}
        })
        actions.body.line()
    }
    if (canEditTemplates && editTemplate != null) {
        actions.body.append(row(getString(R.string.template_update)) {
            actions.close()
            editTemplate(TemplateChange.Replace(template, template.updatedChartOptions(store.options))) {}
        })
        actions.body.line()
        actions.body.append(row(getString(R.string.template_rename)) {
            actions.close()
            showTemplateNamePanel(getString(R.string.template_rename), template.title) { next ->
                editTemplate(TemplateChange.Replace(template, template.renamed(next))) {}
            }
        })
        actions.body.line()
        actions.body.append(row(getString(R.string.template_delete), image = R.drawable.lc_remove) {
            actions.close()
            editTemplate(TemplateChange.Replace(template, null)) {}
        })
    }
    actions.show()
}

private fun Activity.showSimpleTemplateActions(
    template: WorkspaceTemplate,
    editTemplate: (TemplateChange, () -> Unit) -> Unit
) {
    val actions = BottomSheet(this, template.title, fitContent = true)
    actions.body.append(row(getString(R.string.template_rename)) {
        actions.close()
        showTemplateNamePanel(getString(R.string.template_rename), template.title) { next ->
            editTemplate(TemplateChange.Replace(template, template.renamed(next))) {}
        }
    })
    actions.body.line()
    actions.body.append(row(getString(R.string.template_delete), image = R.drawable.lc_remove) {
        actions.close()
        editTemplate(TemplateChange.Replace(template, null)) {}
    })
    actions.show()
}

private fun Activity.showThemeTemplateActions(
    theme: WorkspaceTemplate,
    baseIsLight: Boolean,
    store: MobileState,
    canEditTemplates: Boolean,
    editTemplate: ((TemplateChange, () -> Unit) -> Unit)?,
    onThemeChanged: (ThemeMode) -> Unit
) {
    val actions = BottomSheet(this, theme.title, fitContent = true)
    actions.body.append(row(getString(R.string.template_theme_apply)) {
        actions.close()
        val mode = if (baseIsLight) ThemeMode.LIGHT else ThemeMode.DARK
        if (store.themeMode != mode) {
            store.themeMode = mode
            onThemeChanged(mode)
            recreate()
        }
    })
    if (canEditTemplates && editTemplate != null) {
        actions.body.line()
        actions.body.append(row(getString(R.string.template_rename)) {
            actions.close()
            showTemplateNamePanel(getString(R.string.template_rename), theme.title) { next ->
                editTemplate(TemplateChange.Replace(theme, theme.renamed(next))) {}
            }
        })
        actions.body.line()
        actions.body.append(row(getString(R.string.template_delete), image = R.drawable.lc_remove) {
            actions.close()
            editTemplate(TemplateChange.Replace(theme, null)) {}
        })
    }
    actions.show()
}
