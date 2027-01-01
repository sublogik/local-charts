package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Interval
import java.util.UUID

/** Snapshot of the synced timeframe favorites setting, bound to the exact
 * versions and local draft displayed to the user. */
internal data class SyncedIntervals(
    val favorites: List<Interval>,
    val favoritesTag: Fields?,
    val hiddenTag: Fields?,
    val draft: String?
)

internal data class IntervalChange(
    val seen: SyncedIntervals,
    val interval: Interval,
    val favorite: Boolean
)

/** Pure delta algebra for timeframePicker.favorites and timeframePicker.hidden.
 * Preserves desktop-only presets, custom labels, hidden presets, ordering, and
 * entries beyond the phone's visible choices across concurrent offline edits. */
internal data class TimeframeDelta(
    val add: List<String> = emptyList(),
    val remove: List<String> = emptyList()
) {
    init {
        require(add.all { Interval.parse(it) != null } && remove.all { Interval.parse(it) != null })
        require(add.toSet().size == add.size && remove.toSet().size == remove.size)
        require(add.none { it in remove })
    }

    val isEmpty get() = add.isEmpty() && remove.isEmpty()

    /** Apply this phone's delta to the latest desktop favorites list.
     * Existing desktop entries (including custom, desktop-only, and >8 items)
     * stay in place; newly starred phone intervals append in shortest-first order. */
    fun applyFavorites(stored: List<String>): List<String> {
        val removed = remove.toHashSet()
        val kept = stored.filterNot { it in removed }
        val present = kept.toHashSet()
        val appended = add.filterNot { it in present }
            .sortedBy { Interval.parse(it)!!.ordinal }
        return kept + appended
    }

    /** A hidden desktop preset returns when explicitly starred on the phone.
     * Unstarring never hides a preset, and unrelated hidden presets stay hidden. */
    fun applyHidden(stored: List<String>): List<String> {
        if (add.isEmpty() || stored.isEmpty()) return stored
        val starred = add.toHashSet()
        return stored.filterNot { it in starred }
    }

    /** Phone-known intervals currently starred, shortest-first, without truncating at 8. */
    fun displayed(stored: List<String>): List<Interval> =
        applyFavorites(stored).mapNotNull(Interval::parse).distinct().sorted()

    /** Record one explicit star or unstar. If nothing is in flight and the toggle
     * returns to the stored state (without needing to unhide), the delta clears. */
    fun toggle(
        interval: Interval,
        favorite: Boolean,
        storedFavorites: List<String>,
        storedHidden: List<String>,
        inFlight: Boolean
    ): TimeframeDelta {
        val label = interval.label
        val nextAdd = add.toMutableList()
        val nextRemove = remove.toMutableList()
        if (favorite) {
            nextRemove.remove(label)
            if (label !in nextAdd && (label !in storedFavorites || label in storedHidden || inFlight)) {
                nextAdd.add(label)
            }
        } else {
            nextAdd.remove(label)
            if (label !in nextRemove && (label in storedFavorites || inFlight)) {
                nextRemove.add(label)
            }
        }
        nextAdd.sortBy { Interval.parse(it)!!.ordinal }
        nextRemove.sortBy { Interval.parse(it)!!.ordinal }
        return TimeframeDelta(nextAdd, nextRemove)
    }

    /** Remove only the exact changes that just committed on the PC, keeping any
     * newer local edits made after a lost reply without resurrecting older adds. */
    fun afterCommit(committed: TimeframeDelta): TimeframeDelta {
        val sentAdd = committed.add.toHashSet()
        val sentRemove = committed.remove.toHashSet()
        return TimeframeDelta(
            add = add.filterNot { it in sentAdd },
            remove = remove.filterNot { it in sentRemove }
        )
    }
}

/**
 * Offline delta edits for interval Favorites. Keeps a single compact draft in
 * WorkspaceDb regardless of how many toggles happen offline, merges against the
 * latest desktop settings on reconnect, and unhides any explicitly starred preset
 * in the same atomic edit batch.
 */
internal class WorkspaceTimeframes(private val db: WorkspaceDb) {
    private fun readStrings(key: String, bytes: ByteArray): List<String> =
        (WorkspaceSetting.validate(key, ExactJson.read(bytes)) as List<*>).map { it as String }

    private fun parseDraft(raw: Fields): TimeframeDelta {
        val add = (raw["add"] as List<*>).map { it as String }
        val remove = (raw["remove"] as List<*>).map { it as String }
        return TimeframeDelta(add, remove)
    }

    fun snapshot(): SyncedIntervals {
        val favRow = db.record(FAVORITES_RECORD)
        val hiddenTag = db.version(HIDDEN_RECORD)?.tag
        val storedFavs = favRow?.bytes?.let { readStrings(FAVORITES_KEY, it) } ?: emptyList()
        val rawDraft = db.get(DRAFT_KEY)
        val draft = rawDraft?.let(::parseDraft) ?: TimeframeDelta()
        return SyncedIntervals(
            favorites = draft.displayed(storedFavs),
            favoritesTag = favRow?.tag,
            hiddenTag = hiddenTag,
            draft = rawDraft?.get("id") as? String
        )
    }

    /** Stage one version-bound star/unstar edit. Rejects stale UI snapshots so an
     * incoming PC update cannot be overwritten silently by an outdated sheet. */
    fun change(edit: IntervalChange) {
        val page = db.get("page")
        if (db.get("accepted") == null || page?.get("review") != false) throw WorkspaceFailure("review")
        if ("preferences" !in (page["sharing"] as? List<*>).orEmpty()) throw WorkspaceFailure("paused")
        if (db.get(WorkspaceBatch.key(FAVORITES_RECORD)) != null ||
            db.get(WorkspaceBatch.key(HIDDEN_RECORD)) != null) {
            throw WorkspaceFailure("conflict")
        }
        db.write {
            val current = snapshot()
            if (current != edit.seen) throw WorkspaceFailure("conflict")
            if ((edit.interval in current.favorites) == edit.favorite) return@write
            val storedFavs = db.record(FAVORITES_RECORD)?.bytes?.let { readStrings(FAVORITES_KEY, it) } ?: emptyList()
            val storedHidden = db.record(HIDDEN_RECORD)?.bytes?.let { readStrings(HIDDEN_KEY, it) } ?: emptyList()
            val draft = db.get(DRAFT_KEY)?.let(::parseDraft) ?: TimeframeDelta()
            val inFlight = db.get("pending")?.containsKey("timeframes") == true
            val next = draft.toggle(edit.interval, edit.favorite, storedFavs, storedHidden, inFlight)
            if (next.isEmpty) {
                db.set(DRAFT_KEY, null)
            } else {
                db.set(DRAFT_KEY, mapOf(
                    "id" to UUID.randomUUID().toString(),
                    "add" to next.add,
                    "remove" to next.remove
                ))
            }
        }
    }

    /** Build an atomic edit batch applying our delta onto the latest desktop
     * records. Touches timeframePicker.hidden only when an explicitly starred
     * interval is currently hidden. */
    fun next(page: Fields): Fields? {
        val sharing = page["sharing"] as List<*>
        if ("preferences" !in sharing) return null
        val rawDraft = db.get(DRAFT_KEY) ?: return null
        val draft = parseDraft(rawDraft)
        if (draft.isEmpty) {
            db.set(DRAFT_KEY, null)
            return null
        }
        val favRow = db.record(FAVORITES_RECORD)
        val storedFavs = favRow?.bytes?.let { readStrings(FAVORITES_KEY, it) } ?: emptyList()
        val hiddenRow = db.record(HIDDEN_RECORD)
        val storedHidden = hiddenRow?.bytes?.let { readStrings(HIDDEN_KEY, it) } ?: emptyList()
        val nextFavs = draft.applyFavorites(storedFavs)
        val nextHidden = draft.applyHidden(storedHidden)
        val favChanged = nextFavs != storedFavs || (favRow == null && nextFavs.isNotEmpty())
        val hiddenChanged = hiddenRow?.bytes != null && nextHidden != storedHidden
        if (!favChanged && !hiddenChanged) {
            db.set(DRAFT_KEY, null)
            return null
        }
        val now = System.currentTimeMillis()
        val changes = mutableListOf<Fields>()
        if (favChanged) {
            val doc = mapOf("value" to nextFavs)
            WorkspaceSetting.validate(FAVORITES_KEY, doc)
            require(ExactJson.write(doc).size - "{\"value\":}".length <= 100_000)
            val body = mapOf("record" to doc, "parent" to null)
            changes += mapOf(
                "name" to FAVORITES_RECORD,
                "expected" to favRow?.tag,
                "value" to WorkspaceWire.envelope(body, now)
            )
        }
        if (hiddenChanged) {
            val doc = mapOf("value" to nextHidden)
            WorkspaceSetting.validate(HIDDEN_KEY, doc)
            require(ExactJson.write(doc).size - "{\"value\":}".length <= 100_000)
            val body = mapOf("record" to doc, "parent" to null)
            changes += mapOf(
                "name" to HIDDEN_RECORD,
                "expected" to hiddenRow?.tag,
                "value" to WorkspaceWire.envelope(body, now)
            )
        }
        val edit = mapOf("turn" to page["turn"], "id" to WorkspaceWire.newId(), "changes" to changes)
        val sent = mapOf("id" to rawDraft["id"], "add" to draft.add, "remove" to draft.remove)
        return mapOf("timeframes" to sent, "request" to mapOf("edit" to edit))
    }

    /** Run in the transaction that clears the saved pending request. Remembers
     * the exact committed records and keeps any newer local delta made after a
     * lost reply. */
    fun committed(pending: Fields, first: Fields) {
        val sent = ExactJson.obj(pending["timeframes"])
        val edit = ExactJson.obj(ExactJson.obj(pending["request"])["edit"])
        val changes = edit["changes"] as List<*>
        changes.forEachIndexed { index, raw ->
            val change = ExactJson.obj(raw)
            val name = change["name"] as String
            val tag = first + ("seq" to Math.addExact(first["seq"] as Long, index.toLong()))
            val body = ExactJson.read(WorkspaceWire.payload(ExactJson.obj(change["value"])))
            require("record" in body)
            db.remember(name, tag, body["record"]?.let(ExactJson::write))
        }
        val rawDraft = db.get(DRAFT_KEY)
        if (rawDraft != null) {
            if (rawDraft["id"] == sent["id"]) {
                db.set(DRAFT_KEY, null)
            } else {
                val remaining = parseDraft(rawDraft).afterCommit(parseDraft(sent))
                if (remaining.isEmpty) {
                    db.set(DRAFT_KEY, null)
                } else {
                    db.set(DRAFT_KEY, mapOf(
                        "id" to rawDraft["id"],
                        "add" to remaining.add,
                        "remove" to remaining.remove
                    ))
                }
            }
        }
        db.set("installed", mapOf("first" to first, "count" to changes.size))
    }

    companion object {
        const val FAVORITES_KEY = "timeframePicker.favorites"
        const val HIDDEN_KEY = "timeframePicker.hidden"
        const val FAVORITES_RECORD = "setting.$FAVORITES_KEY"
        const val HIDDEN_RECORD = "setting.$HIDDEN_KEY"
        const val DRAFT_KEY = "tf:favorites"
    }
}
