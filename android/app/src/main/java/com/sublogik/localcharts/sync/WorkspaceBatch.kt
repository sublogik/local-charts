package com.sublogik.localcharts.sync

/**
 * Versioned replacements can travel together. One receipt covers a contiguous
 * sequence of versions with the same nonce. Keep both wire and expanded sizes
 * bounded. Never grow a pending write into a second workspace snapshot.
 */
internal class WorkspaceBatch(private val page: Fields) {
    private val ids = linkedMapOf<String, String>()
    private val changes = mutableListOf<Fields>()
    private var wire = 0
    private var expanded = 0

    fun include(name: String, draft: Fields, value: Fields): Boolean {
        if (changes.size >= 128) return false
        val raw = ExactJson.write(value)
        if (expanded + raw.size > 4 * 1024 * 1024) return false
        val change = mapOf("name" to name, "expected" to draft["expected"],
            "value" to WorkspaceWire.envelope(raw, System.currentTimeMillis()))
        val bytes = ExactJson.write(change).size + 1
        // Leave room for identifiers, the envelope, and the SQLite cursor window.
        if (wire + bytes > 1536 * 1024) return false
        check(ids.put(name, draft["id"] as String) == null)
        changes += change
        expanded += raw.size
        wire += bytes
        return true
    }

    fun request(): Fields? {
        if (changes.isEmpty()) return null
        val edit = mapOf("turn" to page["turn"], "id" to WorkspaceWire.newId(), "changes" to changes)
        return mapOf("batch" to ids, "request" to mapOf("edit" to edit))
    }

    companion object {
        fun key(name: String) = when (name.substringBefore('.')) {
            in WorkspaceTemplate.kinds -> "template:$name"
            "layout" -> "layout:$name"
            "setting" -> if (WorkspaceSetting.scope(name.substringAfter('.')) == "watchlists") "flags:$name" else "prefs:$name"
            else -> "art:$name"
        }

        fun stage(db: WorkspaceDb, name: String, tag: Fields?, record: Fields?,
                  layout: String? = null, parent: Fields? = null): String {
            val value = mapOf("parent" to parent, "record" to record)
            // Refuse an oversized edit before it can block other writes.
            require(ExactJson.write(value).size <= 1024 * 1024)
            val id = java.util.UUID.randomUUID().toString()
            db.set(key(name), value + mapOf("id" to id,
                "expected" to tag, "layout" to layout))
            return id
        }

        fun replace(db: WorkspaceDb, name: String, tag: Fields?, id: String?, seen: Fields, next: Fields?,
                    layout: String? = null, parent: Fields? = null): String? {
            val key = key(name)
            val stored = db.record(name)
            val edit = db.get(key)
            val selfPromoted = edit == null && db.wasPromoted(name, id, stored?.tag)
            val effectiveTag = if (selfPromoted) stored?.tag else tag
            if ((!selfPromoted && (edit?.get("id") != id || stored?.tag != tag)) ||
                layout?.let { db.liveTag("layout.$it") } != parent) {
                throw WorkspaceFailure("conflict")
            }
            val base = stored?.bytes?.let(ExactJson::read)
            val displayed = if (edit != null) edit["record"] else base
            if (displayed != seen) throw WorkspaceFailure("conflict")
            if (seen == next) return if (selfPromoted) null else id
            // An undo is a no-op unless a previous write may have landed.
            if (!inFlight(db, name) && base == next) {
                db.set(key, null)
                return null
            }
            return stage(db, name, effectiveTag, next, layout, parent)
        }

        fun next(db: WorkspaceDb, page: Fields): Fields? {
            val batch = WorkspaceBatch(page)
            val sharing = page["sharing"] as List<*>
            val prefixes = buildList {
                if ("layouts" in sharing) add("art:")
                if ("templates" in sharing) add("template:")
                if ("preferences" in sharing) add("prefs:")
                if ("watchlists" in sharing) add("flags:")
                if ("layouts" in sharing) add("layout:")
            }
            for (prefix in prefixes) {
                // A layout and its drawings need distinct receipts. Commit
                // changes to known drawing parents before a layout rename.
                if (prefix == "layout:" && batch.changes.isNotEmpty() && db.keys(prefix).isNotEmpty()) {
                    return batch.request()
                }
                // Content-addressed pictures sort before the drawings that refer to them.
                for (key in db.keys(prefix)) {
                    val name = key.removePrefix(prefix)
                    val draft = requireNotNull(db.get(key))
                    val stored = db.version(name)
                    if (name.startsWith("drawingasset.") && stored?.live == true) {
                        db.set(key, null)
                        continue
                    }
                    if (stored?.tag != draft["expected"]) {
                        if (stored?.live != true && draft["record"] == null) {
                            db.set(key, null)
                            continue
                        }
                        throw WorkspaceFailure(if (stored?.live != true) "deleted" else "conflict")
                    }
                    val layout = draft["layout"] as? String
                    val parent = layout?.let { db.liveTag("layout.$it") }
                    if (layout != null && draft["parent"] == null) {
                        if (parent != null || !creating(db, layout)) throw WorkspaceFailure("conflict")
                        continue
                    }
                    if (parent != draft["parent"]) throw WorkspaceFailure("conflict")
                    val value = mapOf("record" to draft["record"], "parent" to parent)
                    if (!batch.include(name, draft, value)) return batch.request()
                }
            }
            return batch.request()
        }

        private fun inFlight(db: WorkspaceDb, name: String): Boolean =
            (db.get("pending")?.get("batch") as? Map<*, *>)?.containsKey(name) == true

        fun creating(db: WorkspaceDb, layout: String): Boolean {
            val draft = db.get("layout:layout.$layout") ?: return false
            return draft["expected"] == null && draft["record"] != null
        }

        fun removing(db: WorkspaceDb, layout: String): Boolean {
            val draft = db.get("layout:layout.$layout") ?: return false
            return draft["record"] == null
        }

        fun scopes(db: WorkspaceDb, pending: Fields): Set<String> =
            ExactJson.obj(pending["batch"]).keys.mapTo(mutableSetOf()) { db.scopeOf(it) }

        /** Discard only the exact rejected draft versions named in [pending]. */
        fun discard(db: WorkspaceDb, pending: Fields) {
            val ids = ExactJson.obj(pending["batch"])
            db.write {
                for ((name, expectedId) in ids) {
                    val key = key(name)
                    val draft = db.get(key)
                    if (draft?.get("id") == expectedId) db.set(key, null)
                }
                db.set("pending", null)
            }
        }

        /** Discard only drafts whose expected version or parent no longer matches
         * the latest fetched state, keeping all non-conflicting offline edits intact. */
        fun discardStale(db: WorkspaceDb): Int {
            var removed = 0
            db.write {
                for (prefix in listOf("layout:", "art:", "template:", "prefs:", "flags:")) {
                    for (key in db.keys(prefix)) {
                        val name = key.removePrefix(prefix)
                        val draft = db.get(key) ?: continue
                        val stored = db.version(name)
                        val layout = draft["layout"] as? String
                        val parent = layout?.let { db.liveTag("layout.$it") }
                        val staleTag = stored?.tag != draft["expected"]
                        val staleParent = layout != null && (
                            (draft["parent"] == null && (parent != null || !creating(db, layout))) ||
                            (draft["parent"] != null && parent != draft["parent"])
                        )
                        if (staleTag || staleParent) {
                            db.set(key, null)
                            removed++
                        }
                    }
                }
            }
            return removed
        }

        /** Run in the transaction that clears the saved request. A draft can
         * be newer than the write whose lost response we just recovered. */
        fun committed(db: WorkspaceDb, pending: Fields, first: Fields) {
            val ids = ExactJson.obj(pending["batch"])
            val edit = ExactJson.obj(ExactJson.obj(pending["request"])["edit"])
            val list = edit["changes"] as List<*>
            require(list.size == ids.size)
            val created = mutableMapOf<String, Fields>()
            list.forEachIndexed { index, raw ->
                val change = ExactJson.obj(raw)
                val name = change["name"] as String
                val id = ids[name] as String
                val tag = first + ("seq" to Math.addExact(first["seq"] as Long, index.toLong()))
                val body = ExactJson.read(WorkspaceWire.payload(ExactJson.obj(change["value"])))
                require("record" in body)
                db.remember(name, tag, body["record"]?.let(ExactJson::write))
                if (name.startsWith("layout.") && change["expected"] == null && body["record"] != null) {
                    created[name.substringAfter('.')] = tag
                }
                val key = key(name)
                val draft = db.get(key) ?: return@forEachIndexed
                if (draft["id"] == id) {
                    db.set(key, null)
                    db.markPromoted(name, id, tag)
                } else {
                    db.set(key, draft + ("expected" to tag))
                }
            }
            // Bind offline drawings only to the receipt for our own creation.
            for ((layout, tag) in created) {
                for (key in db.dependentDrafts(layout)) {
                    val item = requireNotNull(db.get(key))
                    if (item["parent"] == null) db.set(key, item + ("parent" to tag))
                }
            }
            // All exact records and their versions are durable together. On
            // the next delta the PC can skip this specific batch, even after a restart.
            db.set("installed", mapOf("first" to first, "count" to list.size))
        }
    }
}
