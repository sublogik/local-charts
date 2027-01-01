package com.sublogik.localcharts.sync

import java.util.UUID

/** Pure delta algebra for ordered string favorite lists (drawing.favorites and
 * indicatorPicker.favorites). Preserves desktop-only entries, cursors, bundled
 * indicators, and ordering across concurrent offline edits and lost replies. */
internal data class FavoriteDelta(
    val add: List<String> = emptyList(),
    val remove: List<String> = emptyList()
) {
    init {
        require(add.all { it.isNotBlank() && !it.startsWith("script:") })
        require(remove.all { it.isNotBlank() && !it.startsWith("script:") })
        require(add.toSet().size == add.size && remove.toSet().size == remove.size)
        require(add.none { it in remove })
    }

    val isEmpty get() = add.isEmpty() && remove.isEmpty()

    /** Apply this phone's delta to the latest desktop favorites list. Existing
     * desktop entries stay in their exact order; newly starred entries append. */
    fun apply(stored: List<String>): List<String> {
        val removed = remove.toHashSet()
        val kept = stored.filterNot { it in removed }
        val present = kept.toHashSet()
        val appended = add.filterNot { it in present }
        return kept + appended
    }

    /** Record one explicit star or unstar. If nothing is in flight and the
     * toggle returns to the stored state, the delta clears completely. */
    fun toggle(
        item: String,
        favorite: Boolean,
        stored: List<String>,
        inFlight: Boolean
    ): FavoriteDelta {
        require(item.isNotBlank() && !item.startsWith("script:"))
        val nextAdd = add.toMutableList()
        val nextRemove = remove.toMutableList()
        if (favorite) {
            nextRemove.remove(item)
            if (item !in nextAdd && (item !in stored || inFlight)) {
                nextAdd.add(item)
            }
        } else {
            nextAdd.remove(item)
            if (item !in nextRemove && (item in stored || inFlight)) {
                nextRemove.add(item)
            }
        }
        return FavoriteDelta(nextAdd, nextRemove)
    }

    /** Remove only the exact changes that just committed on the PC, keeping any
     * newer local edits made after a lost reply without resurrecting old state. */
    fun afterCommit(committed: FavoriteDelta): FavoriteDelta {
        val sentAdd = committed.add.toHashSet()
        val sentRemove = committed.remove.toHashSet()
        return FavoriteDelta(
            add = add.filterNot { it in sentAdd },
            remove = remove.filterNot { it in sentRemove }
        )
    }
}

/** Snapshot of synced drawing tool favorites bound to the displayed version. */
internal data class SyncedFavoriteTools(
    val items: List<String>,
    val tag: Fields?,
    val draft: String?
) {
    val phoneTools: List<PhoneDrawingTool>
        get() = items.mapNotNull(PhoneDrawingTool::fromDesktopName).distinct()

    val desktopOnlyCount: Int
        get() = items.count { PhoneDrawingTool.fromDesktopName(it) == null }

    operator fun contains(tool: PhoneDrawingTool): Boolean = tool.desktopName in items
}

/** Snapshot of synced indicator favorites bound to the displayed version. */
internal data class SyncedFavoriteIndicators(
    val items: List<String>,
    val tag: Fields?,
    val draft: String?
) {
    val desktopOnly: List<String>
        get() = items.filter { it != KEY_EMA && it != KEY_VOLUME }

    operator fun contains(key: String): Boolean = key in items

    companion object {
        const val KEY_EMA = "native:ema"
        const val KEY_VOLUME = "native:volume"
        val phoneSupported = setOf(KEY_EMA, KEY_VOLUME)

        /** Human-readable fallback label for desktop-only native/bundled keys. */
        fun displayName(key: String): String = when (key) {
            "native:ema" -> "EMA"
            "native:volume" -> "Volume"
            "native:bollinger" -> "Bollinger Bands"
            "native:trend_flips" -> "Trend Flips"
            "native:vrvp" -> "VRVP"
            else -> key.substringAfter(':').split('-', '_').joinToString(" ") { part ->
                when (part.lowercase()) {
                    "rsi", "macd", "vwap", "cci", "obv", "atr", "ema", "sma", "vrvp", "sar" -> part.uppercase()
                    else -> part.replaceFirstChar { it.uppercase() }
                }
            }
        }
    }
}

internal data class ToolFavoriteChange(
    val seen: SyncedFavoriteTools,
    val tool: PhoneDrawingTool,
    val favorite: Boolean
)

internal data class IndicatorFavoriteChange(
    val seen: SyncedFavoriteIndicators,
    val key: String,
    val favorite: Boolean
) {
    init {
        require(key in SyncedFavoriteIndicators.phoneSupported)
    }
}

/** Offline delta edits for drawing tool favorites (`drawing.favorites`) and
 * indicator favorites (`indicatorPicker.favorites`). Keeps at most one compact
 * draft per setting in WorkspaceDb and merges against desktop ordering on sync. */
internal class WorkspaceFavorites(private val db: WorkspaceDb) {
    private fun readStrings(key: String, bytes: ByteArray): List<String> =
        (WorkspaceSetting.validate(key, ExactJson.read(bytes)) as List<*>).map { it as String }

    private fun parseDraft(raw: Fields): FavoriteDelta {
        val add = (raw["add"] as List<*>).map { it as String }
        val remove = (raw["remove"] as List<*>).map { it as String }
        return FavoriteDelta(add, remove)
    }

    fun snapshotTools(): SyncedFavoriteTools {
        val row = db.record(DRAWING_RECORD)
        val stored = row?.bytes?.let { readStrings(DRAWING_KEY, it) } ?: emptyList()
        val rawDraft = db.get(DRAWING_DRAFT)
        val draft = rawDraft?.let(::parseDraft) ?: FavoriteDelta()
        return SyncedFavoriteTools(
            items = draft.apply(stored),
            tag = row?.tag,
            draft = rawDraft?.get("id") as? String
        )
    }

    fun snapshotIndicators(): SyncedFavoriteIndicators {
        val row = db.record(INDICATOR_RECORD)
        val stored = row?.bytes?.let { readStrings(INDICATOR_KEY, it) } ?: emptyList()
        val rawDraft = db.get(INDICATOR_DRAFT)
        val draft = rawDraft?.let(::parseDraft) ?: FavoriteDelta()
        return SyncedFavoriteIndicators(
            items = draft.apply(stored),
            tag = row?.tag,
            draft = rawDraft?.get("id") as? String
        )
    }

    private fun ensureWritable(record: String) {
        val page = db.get("page")
        if (db.get("accepted") == null || page?.get("review") != false) throw WorkspaceFailure("review")
        if ("preferences" !in (page["sharing"] as? List<*>).orEmpty()) throw WorkspaceFailure("paused")
        if (db.get(WorkspaceBatch.key(record)) != null) throw WorkspaceFailure("conflict")
    }

    fun changeTool(edit: ToolFavoriteChange) {
        ensureWritable(DRAWING_RECORD)
        db.write {
            val current = snapshotTools()
            if (current != edit.seen) throw WorkspaceFailure("conflict")
            if ((edit.tool in current) == edit.favorite) return@write
            val stored = db.record(DRAWING_RECORD)?.bytes?.let { readStrings(DRAWING_KEY, it) } ?: emptyList()
            val draft = db.get(DRAWING_DRAFT)?.let(::parseDraft) ?: FavoriteDelta()
            val inFlight = (db.get("pending")?.get("favorites") as? Map<*, *>)?.containsKey(DRAWING_RECORD) == true
            val next = draft.toggle(edit.tool.desktopName, edit.favorite, stored, inFlight)
            saveDraft(DRAWING_DRAFT, next)
        }
    }

    fun changeIndicator(edit: IndicatorFavoriteChange) {
        ensureWritable(INDICATOR_RECORD)
        db.write {
            val current = snapshotIndicators()
            if (current != edit.seen) throw WorkspaceFailure("conflict")
            if ((edit.key in current) == edit.favorite) return@write
            val stored = db.record(INDICATOR_RECORD)?.bytes?.let { readStrings(INDICATOR_KEY, it) } ?: emptyList()
            val draft = db.get(INDICATOR_DRAFT)?.let(::parseDraft) ?: FavoriteDelta()
            val inFlight = (db.get("pending")?.get("favorites") as? Map<*, *>)?.containsKey(INDICATOR_RECORD) == true
            val next = draft.toggle(edit.key, edit.favorite, stored, inFlight)
            saveDraft(INDICATOR_DRAFT, next)
        }
    }

    private fun saveDraft(draftKey: String, delta: FavoriteDelta) {
        if (delta.isEmpty) {
            db.set(draftKey, null)
        } else {
            db.set(draftKey, mapOf(
                "id" to UUID.randomUUID().toString(),
                "add" to delta.add,
                "remove" to delta.remove
            ))
        }
    }

    /** Emit at most one favorite setting per edit request so a policy refusal on
     * private desktop script entries in indicatorPicker.favorites never discards
     * a concurrent valid drawing.favorites edit. */
    fun next(page: Fields): Fields? {
        val sharing = page["sharing"] as List<*>
        if ("preferences" !in sharing) return null
        val now = System.currentTimeMillis()
        fun buildOne(settingKey: String, recordName: String, draftKey: String): Fields? {
            val rawDraft = db.get(draftKey) ?: return null
            val draft = parseDraft(rawDraft)
            if (draft.isEmpty) {
                db.set(draftKey, null)
                return null
            }
            val row = db.record(recordName)
            val stored = row?.bytes?.let { readStrings(settingKey, it) } ?: emptyList()
            val nextList = draft.apply(stored)
            val changed = nextList != stored || (row == null && nextList.isNotEmpty())
            if (!changed) {
                db.set(draftKey, null)
                return null
            }
            val doc = mapOf("value" to nextList)
            WorkspaceSetting.validate(settingKey, doc)
            require(ExactJson.write(doc).size - "{\"value\":}".length <= 100_000)
            val body = mapOf("record" to doc, "parent" to null)
            val change = mapOf(
                "name" to recordName,
                "expected" to row?.tag,
                "value" to WorkspaceWire.envelope(body, now)
            )
            val sent = mapOf(
                recordName to mapOf(
                    "draftKey" to draftKey,
                    "id" to rawDraft["id"],
                    "add" to draft.add,
                    "remove" to draft.remove
                )
            )
            val edit = mapOf("turn" to page["turn"], "id" to WorkspaceWire.newId(), "changes" to listOf(change))
            return mapOf("favorites" to sent, "request" to mapOf("edit" to edit))
        }
        return buildOne(DRAWING_KEY, DRAWING_RECORD, DRAWING_DRAFT)
            ?: buildOne(INDICATOR_KEY, INDICATOR_RECORD, INDICATOR_DRAFT)
    }

    fun committed(pending: Fields, first: Fields) {
        val sentMap = ExactJson.obj(pending["favorites"])
        val edit = ExactJson.obj(ExactJson.obj(pending["request"])["edit"])
        val changes = edit["changes"] as List<*>
        changes.forEachIndexed { index, raw ->
            val change = ExactJson.obj(raw)
            val name = change["name"] as String
            val tag = first + ("seq" to Math.addExact(first["seq"] as Long, index.toLong()))
            val body = ExactJson.read(WorkspaceWire.payload(ExactJson.obj(change["value"])))
            require("record" in body)
            db.remember(name, tag, body["record"]?.let(ExactJson::write))
            val sent = ExactJson.obj(sentMap[name])
            val draftKey = sent["draftKey"] as String
            val rawDraft = db.get(draftKey) ?: return@forEachIndexed
            if (rawDraft["id"] == sent["id"]) {
                db.set(draftKey, null)
            } else {
                val remaining = parseDraft(rawDraft).afterCommit(parseDraft(sent))
                if (remaining.isEmpty) {
                    db.set(draftKey, null)
                } else {
                    db.set(draftKey, mapOf(
                        "id" to rawDraft["id"],
                        "add" to remaining.add,
                        "remove" to remaining.remove
                    ))
                }
            }
        }
        db.set("installed", mapOf("first" to first, "count" to changes.size))
    }

    /** Discard only the exact rejected favorite draft versions (e.g. when the PC
     * refuses an edit because desktop holds private script favorites). */
    fun discard(pending: Fields) {
        val sentMap = ExactJson.obj(pending["favorites"])
        db.write {
            for ((_, rawSent) in sentMap) {
                val sent = ExactJson.obj(rawSent)
                val draftKey = sent["draftKey"] as String
                val rawDraft = db.get(draftKey)
                if (rawDraft?.get("id") == sent["id"]) db.set(draftKey, null)
            }
            db.set("pending", null)
        }
    }

    companion object {
        const val DRAWING_KEY = "drawing.favorites"
        const val INDICATOR_KEY = "indicatorPicker.favorites"
        const val DRAWING_RECORD = "setting.$DRAWING_KEY"
        const val INDICATOR_RECORD = "setting.$INDICATOR_KEY"
        const val DRAWING_DRAFT = "fav:drawing"
        const val INDICATOR_DRAFT = "fav:indicator"
    }
}
