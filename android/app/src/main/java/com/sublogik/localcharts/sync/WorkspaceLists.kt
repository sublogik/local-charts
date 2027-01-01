package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Instrument

/**
 * Offline edits to ordinary lists. Keep the observed ids only for a list with
 * outstanding changes. More edits to the same list replace that one draft.
 * The PC keeps sections, cards and every other field that wasn't edited.
 */
internal class WorkspaceLists(private val db: WorkspaceDb) {
    private val prefix = "list:"
    private fun key(name: String) = prefix + name
    private fun names() = db.keys(prefix).map { it.removePrefix(prefix) }

    private fun read(name: String) = db.record(name)?.bytes?.let(WorkspaceList::read)
    private fun instrument(key: String) = Instrument(key.substringBefore(':'), key.substringAfter(':'))

    /** One key per market in the observed list, plus the membership delta. */
    private fun wanted(draft: Fields): List<Instrument> {
        val remove = (draft["remove"] as List<*>).toHashSet()
        return buildList {
            for (key in ExactJson.obj(draft["base"]).keys) if (key !in remove) add(instrument(key))
            for (key in draft["add"] as List<*>) add(instrument(key as String))
        }
    }

    private fun save(
        name: String, base: Fields, title: String, next: String, items: List<Instrument>, force: Boolean
    ) {
        val keys = items.mapTo(linkedSetOf()) { it.key }
        require(keys.size <= WorkspaceList.MAX_ENTRIES && keys.size == items.size)
        require(next.isNotBlank() && next.codePointCount(0, next.length) <= 200 && next.none(Char::isISOControl))
        val add = keys.filter { it !in base }
        val remove = base.keys.filter { it !in keys }
        val clean = add.isEmpty() && remove.isEmpty() && title == next
        db.set(key(name), if (clean && !force) null else mapOf(
            "base" to base, "title" to title, "next" to next, "add" to add, "remove" to remove
        ))
    }

    /** The caller supplies only changes made by the user, never a replacement
     * snapshot from a stale screen or from a filtered list of symbols. */
    fun change(edit: ListChange) {
        val (seen, add, remove, rename) = edit
        val name = seen.id
        require(name != WorkspaceList.FAVORITES && name.matches(Regex("watchlist\\.[0-9]{1,20}")))
        require(add.none { it in remove })
        val page = db.get("page")
        if (db.get("accepted") == null || page?.get("review") != false) throw WorkspaceFailure("review")
        if ("watchlists" !in (page["sharing"] as? List<*>).orEmpty()) {
            throw WorkspaceFailure("paused")
        }
        db.write {
            val draft = db.get(key(name))
            val stored = db.record(name) ?: throw WorkspaceFailure("deleted")
            if (seen.tag != stored.tag) throw WorkspaceFailure("conflict")
            val current = WorkspaceList.read(stored.bytes ?: throw WorkspaceFailure("deleted"))
            val base = draft?.let { ExactJson.obj(it["base"]) } ?: current.baseline()
            val was = draft?.get("title") as? String ?: current.title
            val title = rename?.trim() ?: draft?.get("next") as? String ?: was
            val shown = draft?.let(::wanted) ?: current.items
            if (seen.title != (draft?.get("next") ?: current.title) || seen.symbols != shown) {
                throw WorkspaceFailure("conflict")
            }
            val items = (shown.filterNot { it in remove } + add).distinct()
            if (items.size > WorkspaceList.MAX_ENTRIES) throw WorkspaceFailure("full")
            // A lost reply may have committed already. Keep a later undo
            // even if the local result is identical to the original list.
            val busy = db.get("pending")?.get("list") == name || db.get("sentList")?.get("list") == name
            save(name, base, was, title, items, busy)
        }
    }

    fun snapshot(): List<NamedList> {
        val result = mutableListOf<NamedList>()
        val drafts = names().toMutableSet()
        db.watchlists { name, bytes, tag ->
            val current = WorkspaceList.read(bytes)
            val draft = if (drafts.remove(name)) db.get(key(name)) else null
            result.add(if (draft == null) NamedList(name, current.title, current.items, current.labels, tag)
                else NamedList(name, draft["next"] as String, wanted(draft), current.labels, tag))
        }
        // A desktop deletion still needs review if this phone edited that list.
        // Keep the phone's changes recoverable without recreating the PC list.
        for (name in drafts) {
            val draft = checkNotNull(db.get(key(name)))
            result.add(NamedList(name, draft["next"] as String, wanted(draft)))
        }
        return result
    }

    /** Resolve a confirmed write before comparing any further phone edits.
     * Changes since submission are relative to what the PC actually received. */
    fun settle() {
        val sent = db.get("sentList") ?: return
        val name = sent["list"] as String
        val draft = checkNotNull(db.get(key(name)))
        val row = db.record(name)
        val ids = if (row?.tag == sent["tag"]) read(name)?.baseline() else null
        val base = ExactJson.obj(sent["target"]).mapValues { (key, value) ->
            if ((value as List<*>).isEmpty()) ids?.get(key) ?: value else value
        }
        db.write {
            save(name, base, sent["title"] as String, draft["next"] as String, wanted(draft), false)
            db.set("sentList", null)
        }
    }

    /** Merge membership by observed row id. A rename on both devices is an
     * explicit conflict. A deleted list is never treated as permission to create. */
    fun next(page: Fields): Fields? {
        settle()
        for (name in names()) {
            val draft = checkNotNull(db.get(key(name)))
            val row = db.record(name)
            val visible = row?.bytes?.let(WorkspaceList::read) ?: throw WorkspaceFailure("deleted")
            val local = wanted(draft)
            val base = ExactJson.obj(draft["base"])
            val ids = visible.baseline()
            val target = local.associate { it.key to (base[it.key] ?: ids[it.key] ?: emptyList<Number>()) }
            val patch = visible.patch(base, local, false)
            val next = draft["next"] as String
            val rename = next != draft["title"] && next != visible.title
            if (rename && visible.title != draft["title"]) throw WorkspaceFailure("conflict")
            if (!rename && patch == null) {
                db.set(key(name), null)
                continue
            }
            val edit = (patch ?: mapOf("add" to emptyList<Any>(), "remove" to emptyList<Any>())).toMutableMap()
            if (rename) edit["rename"] = next
            val change = mapOf(
                "name" to name, "expected" to row.tag,
                "value" to WorkspaceWire.envelope(edit, System.currentTimeMillis())
            )
            val batch = mapOf("turn" to page["turn"], "id" to WorkspaceWire.newId(), "changes" to listOf(change))
            return mapOf("list" to name, "request" to mapOf("edit" to batch), "target" to target, "title" to next)
        }
        return null
    }

    /** Discard only list drafts whose remote list was deleted or concurrently renamed,
     * keeping non-conflicting offline list edits intact and never resurrecting deleted lists. */
    fun discardStale(): Int {
        settle()
        var removed = 0
        db.write {
            for (name in names()) {
                val draft = db.get(key(name)) ?: continue
                val row = db.record(name)
                val visible = row?.bytes?.let(WorkspaceList::read)
                if (visible == null) {
                    db.set(key(name), null)
                    removed++
                    continue
                }
                val next = draft["next"] as String
                val rename = next != draft["title"] && next != visible.title
                if (rename && visible.title != draft["title"]) {
                    db.set(key(name), null)
                    removed++
                }
            }
        }
        return removed
    }
}
