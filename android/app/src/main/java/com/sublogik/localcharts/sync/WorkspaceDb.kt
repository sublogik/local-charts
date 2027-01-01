package com.sublogik.localcharts.sync

import android.database.sqlite.SQLiteDatabase
import java.io.File
import java.io.InputStream
import java.nio.ByteBuffer

/** One private database per pairing. Access it only from the workspace worker.
 * Keep the current records, a checkpoint, and at most one unconfirmed write. */
internal class WorkspaceDb(file: File, private val peer: String) : AutoCloseable {
    private val db = SQLiteDatabase.openOrCreateDatabase(file, null)
    // Separate revision counters let a single list edit leave the layout
    // previews and the full Favorites list in memory untouched.
    var listRevision = 0L
        private set
    var favoriteRevision = 0L
        private set
    var layoutRevision = 0L
        private set
    var timeframeRevision = 0L
        private set
    var artworkRevision = 0L
        private set
    var templateRevision = 0L
        private set
    var preferenceRevision = 0L
        private set
    // In-memory map of drafts our own sync() just committed (name -> draftId to committedTag),
    // so an edit queued while sync() is in flight isn't falsely rejected as a conflict when no
    // remote change occurred. Zero disk bytes.
    private val promoted = HashMap<String, Pair<String, Fields>>()

    fun markPromoted(name: String, draftId: String, tag: Fields) {
        promoted[name] = draftId to tag
    }

    fun wasPromoted(name: String, expectedDraft: String?, currentTag: Fields?): Boolean {
        if (expectedDraft == null || currentTag == null) return false
        val entry = promoted[name] ?: return false
        return entry.first == expectedDraft && entry.second == currentTag
    }

    init {
        try {
            require(peer.isNotBlank())
            if (db.version == 0) {
                db.execSQL("PRAGMA auto_vacuum=FULL")
                write {
                    db.execSQL("CREATE TABLE meta(k TEXT PRIMARY KEY, data BLOB NOT NULL) WITHOUT ROWID")
                    // A drawing can fit several to a table leaf but still exceed
                    // the inline limit of a WITHOUT ROWID index. Keep the larger
                    // payloads on table leaves and only names in the index.
                    db.execSQL("CREATE TABLE records(name TEXT NOT NULL PRIMARY KEY, scope TEXT NOT NULL, tag BLOB NOT NULL, body BLOB)")
                    set("owner", mapOf("peer" to peer))
                    db.version = 1
                }
            }
            if (db.version !in 1..3) throw WorkspaceFailure("newer")
            if (get("owner")?.get("peer") != peer) throw WorkspaceFailure("unpaired")
            if (db.version == 1) write {
                db.execSQL("ALTER TABLE records ADD COLUMN market TEXT")
                // Preserve early private databases and their pending edits.
                // Backfill one row at a time, never loading the entire book.
                var cursor = ""
                while (true) {
                    val row = db.rawQuery("SELECT name,body FROM records WHERE name>? AND body IS NOT NULL " +
                        "AND (name GLOB 'syncdrawing.*' OR name GLOB 'layoutdrawing.*') ORDER BY name LIMIT 1",
                        arrayOf(cursor)).use { rows ->
                        if (rows.moveToFirst()) rows.getString(0) to rows.getBlob(1) else null
                    } ?: break
                    cursor = row.first
                    val drawing = WorkspaceDrawing.read(cursor, ExactJson.read(WorkspaceWire.unpack(row.second)))
                    db.execSQL("UPDATE records SET market=? WHERE name=?", arrayOf(drawing.market, cursor))
                }
                db.execSQL("CREATE INDEX drawing_market ON records(market) WHERE market IS NOT NULL")
                db.version = 2
            }
            // The previous private schema used incremental vacuum. Switch
            // after checking ownership, without rebuilding the whole file.
            if (db.version == 2) db.execSQL("PRAGMA auto_vacuum=FULL")
            if (db.version == 2) write {
                // Drafts are normally few. Keep the index sparse and never put
                // an image or a saved document in a second table.
                db.execSQL("ALTER TABLE meta ADD COLUMN market TEXT")
                db.execSQL("ALTER TABLE meta ADD COLUMN layout TEXT")
                for (key in keys("art:")) {
                    if (key.startsWith("art:drawingasset.")) continue
                    val fields = requireNotNull(get(key))
                    val market = draftMarket(key, fields)
                    db.execSQL("UPDATE meta SET market=?,layout=? WHERE k=?", arrayOf(market, fields["layout"], key))
                }
                db.execSQL("CREATE INDEX draft_market ON meta(market) WHERE market IS NOT NULL")
                db.version = 3
            }
            // Only names live here. A full fetch can forget obsolete records in
            // categories it actually received without deleting any paused data.
            db.execSQL("CREATE TEMP TABLE incoming(name TEXT PRIMARY KEY) WITHOUT ROWID")
        } catch (e: Exception) {
            db.close()
            throw e
        }
    }

    fun <T> write(block: () -> T): T {
        db.beginTransaction()
        return try {
            val value = block()
            db.setTransactionSuccessful()
            value
        } finally {
            db.endTransaction()
        }
    }

    private fun draftMarket(key: String, fields: Fields): String? {
        if (!key.startsWith("art:") || key.startsWith("art:drawingasset.")) return null
        val record = fields["record"] ?: return null
        val drawing = WorkspaceDrawing.read(key.removePrefix("art:"), ExactJson.obj(record))
        require(drawing.layout == fields["layout"])
        return drawing.market
    }

    fun set(key: String, fields: Fields?) {
        when {
            key.startsWith("list:") -> listRevision++
            key.startsWith("layout:") -> layoutRevision++
            key.startsWith("art:") -> artworkRevision++
            key.startsWith("template:") -> templateRevision++
            key == WorkspaceTimeframes.DRAFT_KEY -> timeframeRevision++
            key.startsWith("prefs:") || key.startsWith("fav:") -> preferenceRevision++
        }
        if (fields == null) {
            db.delete("meta", "k=?", arrayOf(key))
        } else {
            val bytes = WorkspaceWire.pack(ExactJson.write(fields))
            if (!key.startsWith("art:")) {
                db.execSQL("INSERT OR REPLACE INTO meta(k,data) VALUES(?,?)", arrayOf(key, bytes))
            } else {
                db.execSQL("INSERT OR REPLACE INTO meta(k,data,market,layout) VALUES(?,?,?,?)",
                    arrayOf(key, bytes, draftMarket(key, fields), fields["layout"] as? String))
            }
        }
    }

    fun get(key: String): Fields? =
        db.rawQuery("SELECT data FROM meta WHERE k=?", arrayOf(key)).use { rows ->
            if (!rows.moveToFirst()) null
            else ExactJson.read(WorkspaceWire.unpack(rows.getBlob(0), 4 * 1024 * 1024))
        }

    fun keys(prefix: String): List<String> =
        db.rawQuery("SELECT k FROM meta WHERE k>=? AND k<? ORDER BY k",
            arrayOf(prefix, prefix.dropLast(1) + (prefix.last() + 1))).use { rows ->
            buildList { while (rows.moveToNext()) add(rows.getString(0)) }
        }

    fun changes(): Int = db.rawQuery(
        "SELECT count(*) FROM meta WHERE k GLOB 'list:*' OR k GLOB 'art:*' OR k GLOB 'template:*' " +
            "OR k GLOB 'prefs:*' OR k GLOB 'flags:*' OR k GLOB 'layout:*' OR k GLOB 'tf:*' OR k GLOB 'fav:*'", null
    ).use { rows -> check(rows.moveToFirst()); rows.getInt(0) }

    fun count(scope: String, kind: String): Int = db.rawQuery(
        "SELECT count(*) FROM records WHERE scope=? AND name GLOB ? AND body IS NOT NULL",
        arrayOf(scope, "$kind.*")
    ).use { rows -> check(rows.moveToFirst()); rows.getInt(0) }

    data class Record(val tag: Fields, val bytes: ByteArray?)

    /** Match the PC's fixed 8-byte sequence and 16-byte nonce on disk. */
    private fun storeTag(fields: Fields): ByteArray {
        val tag = WorkspaceWire.tag(fields)
        val bytes = ByteBuffer.allocate(24).putLong(tag["seq"] as Long)
        for (part in tag["nonce"] as List<*>) bytes.put((part as Long).toByte())
        return bytes.array()
    }

    private fun loadTag(bytes: ByteArray): Fields {
        if (bytes.size != 24) return WorkspaceWire.tag(ExactJson.read(bytes))
        val buffer = ByteBuffer.wrap(bytes)
        val seq = buffer.long
        require(seq >= 0)
        return mapOf("seq" to seq, "nonce" to List(16) { buffer.get().toLong() and 255L })
    }

    data class Version(val tag: Fields, val live: Boolean)

    fun version(name: String): Version? =
        db.rawQuery("SELECT tag,body IS NOT NULL FROM records WHERE name=?", arrayOf(name)).use { rows ->
            if (rows.moveToFirst()) Version(loadTag(rows.getBlob(0)), rows.getInt(1) != 0) else null
        }

    fun liveTag(name: String): Fields? = version(name)?.takeIf { it.live }?.tag

    fun record(key: String): Record? =
        db.rawQuery("SELECT tag,body FROM records WHERE name=?", arrayOf(key)).use { rows ->
            if (!rows.moveToFirst()) null else Record(
                loadTag(rows.getBlob(0)),
                if (rows.isNull(1)) null else WorkspaceWire.unpack(rows.getBlob(1))
            )
        }

    fun each(scope: String, kind: String, consume: (String, ByteArray) -> Unit) =
        db.rawQuery("SELECT name,body FROM records WHERE scope=? AND name GLOB ? AND body IS NOT NULL ORDER BY name",
            arrayOf(scope, "$kind.*")).use { rows ->
            while (rows.moveToNext()) consume(rows.getString(0), WorkspaceWire.unpack(rows.getBlob(1)))
        }

    fun drawings(market: String, consume: (String, ByteArray, Fields) -> Unit) =
        tagged("market=? AND NOT EXISTS (SELECT 1 FROM meta WHERE k='art:'||records.name)", market, consume)

    fun editedDrawings(market: String, consume: (String, Fields) -> Unit) {
        db.rawQuery("SELECT k,data FROM meta WHERE market=?", arrayOf(market)).use { rows ->
            while (rows.moveToNext()) {
                consume(rows.getString(0).removePrefix("art:"), ExactJson.read(WorkspaceWire.unpack(rows.getBlob(1), 4 * 1024 * 1024)))
            }
        }
    }

    fun dependentDrafts(layout: String): List<String> =
        db.rawQuery("SELECT k FROM meta WHERE layout=? AND market IS NOT NULL", arrayOf(layout)).use { rows ->
            buildList { while (rows.moveToNext()) add(rows.getString(0)) }
        }

    fun hasLayoutDrawings(layout: String): Boolean {
        if (dependentDrafts(layout).isNotEmpty()) return true
        val liveLayout = db.rawQuery(
            "SELECT 1 FROM records WHERE scope='layouts' AND name GLOB ? AND body IS NOT NULL LIMIT 1",
            arrayOf("layoutdrawing.$layout.*")
        ).use { it.moveToFirst() }
        if (liveLayout) return true
        var found = false
        db.rawQuery(
            "SELECT name,body FROM records WHERE scope='layouts' AND name GLOB 'syncdrawing.*' AND body IS NOT NULL " +
                "AND NOT EXISTS (SELECT 1 FROM meta WHERE k='art:'||records.name)",
            null
        ).use { rows ->
            while (!found && rows.moveToNext()) {
                val drawing = WorkspaceDrawing.read(rows.getString(0), ExactJson.read(WorkspaceWire.unpack(rows.getBlob(1))))
                if (drawing.layout == layout) found = true
            }
        }
        return found
    }

    /** Skip Favorites here. It has its own delivery and merge path. */
    fun watchlists(consume: (String, ByteArray, Fields) -> Unit) =
        tagged("scope='watchlists' AND name GLOB 'watchlist.*' AND name<>? AND body IS NOT NULL ORDER BY name",
            WorkspaceList.FAVORITES, consume)

    fun templates(consume: (String, ByteArray, Fields) -> Unit) =
        tagged("scope=? AND body IS NOT NULL", "templates", consume)

    private fun tagged(where: String, arg: String, consume: (String, ByteArray, Fields) -> Unit) {
        db.rawQuery("SELECT name,body,tag FROM records WHERE $where", arrayOf(arg)).use { rows ->
            while (rows.moveToNext()) {
                consume(rows.getString(0), WorkspaceWire.unpack(rows.getBlob(1)), loadTag(rows.getBlob(2)))
            }
        }
    }

    /** Both an acknowledged edit and an incoming page use the same validation
     * and storage. An acknowledgement never advances the download cursor. */
    fun remember(name: String, tag: Fields, raw: ByteArray?) = save(name, tag, raw, null)

    private fun save(name: String, tag: Fields, raw: ByteArray?, packed: ByteArray?) {
        when {
            name == WorkspaceList.FAVORITES -> favoriteRevision++
            name.startsWith("watchlist.") -> listRevision++
            name.startsWith("layout.") -> layoutRevision++
            name.startsWith("syncdrawing.") || name.startsWith("layoutdrawing.") || name.startsWith("drawingasset.") ->
                artworkRevision++
            name.substringBefore('.') in WorkspaceTemplate.kinds -> templateRevision++
            name == WorkspaceTimeframes.FAVORITES_RECORD || name == WorkspaceTimeframes.HIDDEN_RECORD -> {
                timeframeRevision++
                preferenceRevision++
            }
            name.startsWith("setting.") && WorkspaceSetting.scope(name.substringAfter('.')) == "preferences" ->
                preferenceRevision++
        }
        var market: String? = null
        val body = raw?.let {
            when (name.substringBefore('.')) {
                "watchlist" -> WorkspaceList.read(raw)
                "setting" -> WorkspaceSetting.validate(name.substringAfter('.'), ExactJson.read(raw))
                "layout" -> LayoutIndex.project(name, raw.inputStream(), true)
                "syncdrawing", "layoutdrawing" -> market = WorkspaceDrawing.read(name, ExactJson.read(raw)).market
                "drawingasset" -> return@let WorkspacePicture.read(name, raw)
                in WorkspaceTemplate.kinds -> WorkspaceTemplate.read(name, ExactJson.read(raw), tag, null)
            }
            packed ?: WorkspaceWire.pack(raw)
        }
        db.execSQL("INSERT OR REPLACE INTO records VALUES(?,?,?,?,?)",
            arrayOf(name, scope(name), storeTag(tag), body, market))
    }

    fun receive(source: InputStream, before: Fields?, installed: Boolean, beforeStars: () -> Unit): Fields {
        // A quiet check only reads. Keep the incoming set empty between
        // responses, including on rollback, and take the write lock lazily.
        var started = false
        fun begin() {
            if (!started) {
                db.beginTransaction()
                started = true
            }
        }
        try {
            val seen = mutableSetOf<String>()
            var first: Long? = null
            val page = WorkspaceWire.listing(source) { row ->
                val name = row["name"] as String
                require(name.length in 1..256)
                if (first == null) first = WorkspaceWire.tag(row["tag"])["seq"] as Long
                val scope = scope(name)
                seen += scope
                val doc = row["value"]?.let { WorkspaceWire.document(ExactJson.obj(it)) }
                begin()
                db.execSQL("INSERT INTO incoming(name) VALUES(?)", arrayOf(name))
                if (name == WorkspaceList.FAVORITES) beforeStars()
                save(name, WorkspaceWire.tag(row["tag"]), doc?.raw, doc?.packed)
            }
            if (before != null && before["workspace"] != page["workspace"]) throw WorkspaceFailure("replaced")
            val sharing = page["sharing"] as List<*>
            require(seen.all { it in sharing })
            if (page["full"] == true) {
                begin()
                if ("watchlists" in sharing) {
                    listRevision++
                    favoriteRevision++
                }
                if ("layouts" in sharing) {
                    layoutRevision++
                    artworkRevision++
                }
                if ("templates" in sharing) templateRevision++
                if ("preferences" in sharing) {
                    timeframeRevision++
                    preferenceRevision++
                }
                if ("watchlists" in sharing && !wasReceived(WorkspaceList.FAVORITES)) beforeStars()
                for (scope in sharing) {
                    db.execSQL("DELETE FROM records WHERE scope=? AND name NOT IN (SELECT name FROM incoming)",
                        arrayOf(scope as String))
                }
            } else {
                require(before != null && before["sharing"] == sharing)
                val old = WorkspaceWire.tag(before["cursor"])["seq"] as Long
                require((WorkspaceWire.tag(page["cursor"])["seq"] as Long) >= old)
                require(first?.let { it > old } != false)
            }
            if (first != null) db.execSQL("DELETE FROM incoming")
            if (installed || page != before) begin()
            if (installed) set("installed", null)
            if (page != before) set("page", page)
            if (started) db.setTransactionSuccessful()
            return page
        } finally {
            if (started) db.endTransaction()
        }
    }

    private fun wasReceived(name: String): Boolean =
        db.rawQuery("SELECT 1 FROM incoming WHERE name=?", arrayOf(name)).use { it.moveToFirst() }

    fun scopeOf(name: String): String = scope(name)

    private fun scope(name: String): String = when (name.substringBefore('.')) {
        "watchlist" -> "watchlists"
        "setting" -> WorkspaceSetting.scope(name.substringAfter('.'))
        in WorkspaceTemplate.kinds -> "templates"
        "layout", "syncdrawing", "layoutdrawing", "drawingasset" -> "layouts"
        else -> throw WorkspaceFailure("newer")
    }

    override fun close() = db.close()
}
