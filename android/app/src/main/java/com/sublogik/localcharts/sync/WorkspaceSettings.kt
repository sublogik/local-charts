package com.sublogik.localcharts.sync

import com.sublogik.localcharts.ui.ThemeMode

internal data class SyncedPreferences(
    val appTheme: WorkspaceSetting?,
    val defaultTemplate: WorkspaceSetting?,
    val drawingPrefs: WorkspaceSetting?,
    val sharingTemplates: Boolean,
    val sharingPreferences: Boolean
) {
    val defaultTemplateId: String?
        get() = (defaultTemplate?.value as? Number)?.toString()

    val defaultDrawingScopeGlobal: Boolean
        get() = (drawingPrefs?.value as? Map<*, *>)?.get("sync") == "global"
}

internal sealed class PreferenceChange {
    data class SetAppTheme(val seen: WorkspaceSetting?, val value: String) : PreferenceChange()
    data class SetDefaultTemplate(val seen: WorkspaceSetting?, val templateId: Long) : PreferenceChange()
    data class SetDrawingScope(val seen: WorkspaceSetting?, val global: Boolean) : PreferenceChange()
}

/** Keep one value per shared key. The PC projects out local-only details
 * such as an upload destination before a setting crosses the connection. */
internal data class WorkspaceSetting(val key: String, val value: Any, val tag: Fields?, val draft: String?) {
    val name get() = "setting.$key"

    companion object {
        private val lists = setOf("drawing.favorites", "indicatorPicker.favorites", "timeframePicker.pinned",
            "timeframePicker.favorites", "timeframePicker.hidden")
        private val objects = setOf("app.themeSlots", "drawing.defaults", "drawing.prefs",
            "editor.prefs", "workspace.bottomBar.v1", "chart.alertLook")

        fun scope(key: String): String = when (key) {
            "watchlist.flags", "watchlist.symbolDisplay" -> "watchlists"
            in lists, in objects, "appTheme", "chart.defaultTemplate", "snapshot.prefs" -> "preferences"
            else -> throw WorkspaceFailure("newer")
        }

        fun themeModeOf(setting: WorkspaceSetting?): ThemeMode? = when (setting?.value as? String) {
            "System" -> ThemeMode.SYSTEM
            "Dark" -> ThemeMode.DARK
            "Light" -> ThemeMode.LIGHT
            else -> null
        }

        fun desktopThemeName(mode: ThemeMode): String? = when (mode) {
            ThemeMode.SYSTEM -> "System"
            ThemeMode.DARK -> "Dark"
            ThemeMode.LIGHT -> "Light"
            ThemeMode.OUTDOOR -> null
        }

        fun tagKey(tag: Fields?): String? {
            if (tag == null) return null
            val seq = tag["seq"] ?: return null
            val nonce = (tag["nonce"] as? List<*>)?.joinToString(",") ?: return null
            return "$seq:$nonce"
        }

        fun validate(key: String, doc: Fields): Any {
            require(doc.size == 1)
            val value = requireNotNull(doc["value"])
            when (key) {
                "appTheme" -> require(value in listOf("Light", "Dark", "System"))
                "chart.defaultTemplate" -> require(value is Number && value.toString().toULongOrNull() != null)
                "watchlist.flags" -> require(ExactJson.obj(value).values.all {
                    it in setOf("Red", "Orange", "Yellow", "Green", "Blue", "Purple")
                })
                "watchlist.symbolDisplay" -> require(ExactJson.obj(value).values.all {
                    it == "Ticker" || it == "CompanyName"
                })
                "snapshot.prefs" -> {
                    val fields = ExactJson.obj(value)
                    require(fields.keys.all { it == "scale" || it == "studio" })
                    if ("scale" in fields) require(fields["scale"] == "X1" || fields["scale"] == "X2")
                    if ("studio" in fields) ExactJson.obj(fields["studio"])
                }
                in objects -> ExactJson.obj(value)
                in lists -> require(value is List<*> && value.all {
                    it is String && it.isNotBlank() && !it.startsWith("script:")
                })
                else -> throw WorkspaceFailure("newer")
            }
            return value
        }
    }
}

internal class WorkspaceSettings(private val db: WorkspaceDb) {
    /** The caller asks for the setting it is using, never all user preferences. */
    fun get(key: String): WorkspaceSetting? {
        val name = "setting.$key"
        val edit = db.get(WorkspaceBatch.key(name))
        if (edit != null) {
            val doc = edit["record"] ?: return null
            return WorkspaceSetting(key, WorkspaceSetting.validate(key, ExactJson.obj(doc)),
                edit["expected"]?.let(WorkspaceWire::tag), edit["id"] as String)
        }
        val row = db.record(name) ?: return null
        val doc = row.bytes?.let(ExactJson::read) ?: return null
        return WorkspaceSetting(key, WorkspaceSetting.validate(key, doc), row.tag, null)
    }

    fun snapshotPreferences(sharing: List<*>): SyncedPreferences {
        val prefs = "preferences" in sharing
        return SyncedPreferences(
            appTheme = if (prefs) get("appTheme") else null,
            defaultTemplate = if (prefs) get("chart.defaultTemplate") else null,
            drawingPrefs = if (prefs) get("drawing.prefs") else null,
            sharingTemplates = "templates" in sharing,
            sharingPreferences = prefs
        )
    }

    fun apply(change: PreferenceChange) {
        val page = db.get("page")
        if (db.get("accepted") == null || page?.get("review") != false) throw WorkspaceFailure("review")
        if ("preferences" !in (page["sharing"] as? List<*>).orEmpty()) throw WorkspaceFailure("paused")
        when (change) {
            is PreferenceChange.SetAppTheme -> put("appTheme", change.seen, change.value)
            is PreferenceChange.SetDefaultTemplate -> put("chart.defaultTemplate", change.seen, change.templateId)
            is PreferenceChange.SetDrawingScope -> {
                val merged = (change.seen?.value as? Map<*, *>)?.let(ExactJson::obj)?.toMutableMap() ?: linkedMapOf()
                merged["sync"] = if (change.global) "global" else "layout"
                put("drawing.prefs", change.seen, merged)
            }
        }
    }

    fun put(key: String, seen: WorkspaceSetting?, value: Any) {
        val name = "setting.$key"
        val doc = mapOf("value" to value)
        WorkspaceSetting.validate(key, doc)
        // Android's strict writer requires an array or object at the root.
        // Count the setting itself against the desktop's 100,000 byte limit.
        require(ExactJson.write(doc).size - "{\"value\":}".length <= 100_000)
        if (seen == null) {
            val stored = db.version(name)
            if (stored?.live == true || db.get(WorkspaceBatch.key(name)) != null) throw WorkspaceFailure("conflict")
            WorkspaceBatch.stage(db, name, stored?.tag, doc)
        } else {
            require(seen.key == key)
            WorkspaceBatch.replace(db, name, seen.tag, seen.draft, mapOf("value" to seen.value), doc)
        }
    }
}
