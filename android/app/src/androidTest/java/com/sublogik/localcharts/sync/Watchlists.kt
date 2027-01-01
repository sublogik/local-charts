package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Instrument
import java.util.Locale
import java.security.SecureRandom

/** A complete desktop watchlist. Only the Favorites record is editable on mobile.
 * Sections, portfolio cards and unsupported markets stay intact across changes. */
internal class Watchlist(val doc: Fields) {
    val name get() = doc["name"] as String
    val rows = (doc["entries"] as List<*>).map(ExactJson::obj)
    private val keys = rows.map(::identity)

    init {
        require(name.isNotBlank() && name.length <= 400)
        require(rows.size <= MAX_ENTRIES && keys.distinct().size == keys.size)
    }

    val instruments: List<Instrument> by lazy { rows.mapNotNull(::instrument).distinct() }

    /** What the list calls each market, by its key. Only names that say more than the ticker. */
    val names: Map<String, String> by lazy {
        rows.mapNotNull { row ->
            val item = instrument(row) ?: return@mapNotNull null
            val body = ExactJson.obj(row["Instrument"])
            val name = listOf(body["display_name"], body["name"]).firstNotNullOfOrNull { value ->
                (value as? String)?.filterNot(Char::isISOControl)?.trim()?.take(MAX_NAME)?.takeIf(String::isNotEmpty)
            }
            name?.takeUnless { it.equals(item.ticker, true) || it.equals(item.symbol, true) }?.let { item.key to it }
        }.toMap()
    }

    /** The hash records which desktop row the phone last displayed. A removal
     * on the phone never removes a different or changed desktop row. Saving a
     * list again can reorder its keys or write an absent field as null, which
     * changes nothing in the row. */
    val base: Map<String, String> by lazy {
        rows.mapNotNull { row ->
            instrument(row)?.let { it.key to WorkspaceKey.digest(ExactJson.write(canonical(row))) }
        }.toMap()
    }

    fun edit(
        previous: Map<String, String>, local: List<Instrument>, now: Long, named: (Instrument) -> String? = { null }
    ): Watchlist {
        val wanted = local.mapTo(hashSetOf()) { it.key }
        val remaining = rows.filter { row ->
            val key = instrument(row)?.key
            key == null || key in wanted || previous[key] == null || previous[key] != base[key]
        }.toMutableList()
        val ids = remaining.mapTo(hashSetOf()) { identity(it) }
        val rowIds = remaining.mapTo(hashSetOf()) { ExactJson.obj(it.values.single())["id"] }
        for (item in local.distinct()) {
            if (item.key in previous) continue
            var rowId: Long
            do {
                rowId = random.nextLong() and Long.MAX_VALUE
            } while (rowId == 0L || !rowIds.add(rowId))
            // Every field the desktop writes. A missing one would make its next
            // save look like an edit, which wins over a removal in a merge.
            val row = mapOf("Instrument" to mapOf(
                "card" to null, "display_name" to null, "id" to rowId, "image_url" to null,
                "instrument" to mapOf(
                    "source" to item.feed.lowercase(Locale.ROOT), "symbol" to item.symbol
                ),
                "label" to item.ticker,
                "name" to (named(item)?.trim()?.take(MAX_NAME)?.takeIf(String::isNotEmpty) ?: item.ticker)
            ))
            if (ids.add(identity(row))) remaining.add(row)
        }
        if (remaining.size > MAX_ENTRIES) throw SyncFailure(Problem.FULL)
        if (remaining == rows) return this
        return Watchlist(doc + mapOf("entries" to remaining, "updated_at_ms" to now))
    }

    companion object {
        const val MAX_ENTRIES = 5000
        private const val MAX_NAME = 160
        private val random = SecureRandom()
        fun empty(now: Long) = Watchlist(mapOf(
            "id" to 0L, "name" to "Favorites", "is_favorites" to true, "entries" to emptyList<Fields>(),
            "created_at_ms" to now, "updated_at_ms" to now, "display" to emptyMap<String, Any?>()
        ))

        private fun canonical(value: Any?): Any? = when (value) {
            is Map<*, *> -> value.entries.filter { it.value != null }
                .sortedBy { it.key as String }.associate { it.key to canonical(it.value) }
            is List<*> -> value.map(::canonical)
            else -> value
        }

        private fun instrument(row: Fields): Instrument? {
            if (!row.containsKey("Instrument")) return null
            val body = ExactJson.obj(row["Instrument"])
            if (body["card"] != null) return null
            val id = ExactJson.obj(body["instrument"])
            val feed = (id["source"] as String).uppercase(Locale.ROOT)
            val symbol = (id["symbol"] as String).trim()
            return runCatching { Instrument(feed, symbol) }.getOrNull()
        }

        private fun identity(row: Fields): String {
            require(row.size == 1)
            val body = ExactJson.obj(row.values.single())
            return when (row.keys.single()) {
                "Instrument" -> {
                    val id = ExactJson.obj(body["instrument"])
                    val source = id["source"] as String
                    val symbol = (id["symbol"] as String).trim()
                    val market = if (source == "yahoo" || source == "binance") symbol.uppercase(Locale.ROOT) else symbol
                    "i:$source:$market"
                }
                "Section" -> "s:" + requireNotNull(body["id"])
                else -> throw SyncFailure(Problem.NEWER)
            }
        }

        // As in the desktop three-way merge, an edited row beats a concurrent
        // removal. The right side has the higher (revision, time, device) stamp.
        private fun fields(base: Fields?, left: Fields, right: Fields): Fields {
            val result = linkedMapOf<String, Any?>()
            for (key in (left.keys + right.keys).sorted()) {
                val l = left[key]
                val r = right[key]
                val old = base?.get(key)
                val known = base?.containsKey(key) == true
                if (key in left && key in right) {
                    result[key] = when {
                        l == r -> l
                        l is Map<*, *> && r is Map<*, *> -> fields(
                            (old as? Map<*, *>)?.let(ExactJson::obj), ExactJson.obj(l), ExactJson.obj(r)
                        )
                        known && old == r -> l
                        else -> r
                    }
                } else {
                    val only = if (key in left) l else r
                    if (!known || only != old) result[key] = only
                }
            }
            return result
        }

        fun merge(base: Watchlist?, left: Watchlist, right: Watchlist): Watchlist {
            val a = left.rows.associateBy(::identity)
            val b = right.rows.associateBy(::identity)
            val ancestors = base?.rows?.associateBy(::identity).orEmpty()
            val keep = hashMapOf<String, Fields>()
            for (key in a.keys + b.keys) {
                val l = a[key]
                val r = b[key]
                val original = ancestors[key]
                when {
                    l != null && r != null -> keep[key] = if (original == r) l else r
                    (l ?: r) != original -> keep[key] = requireNotNull(l ?: r)
                }
            }
            val common = a.keys.intersect(b.keys)
            val orderA = left.keys.filter(common::contains)
            val orderB = right.keys.filter(common::contains)
            val backbone = if (base?.keys?.filter(common::contains) == orderB) orderA else orderB
            val runs = mutableMapOf<String?, MutableList<MutableList<String>>>()
            for (list in listOf(left, right)) {
                var after: String? = null
                var run: MutableList<String>? = null
                for (key in list.keys) {
                    if (key in common) {
                        after = key
                        run = null
                    } else if (key in keep) {
                        if (run == null) {
                            run = mutableListOf()
                            runs.getOrPut(after) { mutableListOf() }.add(run)
                        }
                        run.add(key)
                    }
                }
            }
            val rows = ArrayList<Fields>(keep.size)
            fun insert(after: String?) {
                for (run in runs[after].orEmpty().sortedBy { it.first() }) {
                    run.forEach { rows += keep.getValue(it) }
                }
            }
            insert(null)
            for (key in backbone) {
                rows += keep.getValue(key)
                insert(key)
            }
            if (rows.size > MAX_ENTRIES) throw SyncFailure(Problem.FULL)
            val merged = fields(base?.doc, left.doc, right.doc).toMutableMap()
            merged["id"] = left.doc["id"]
            merged["entries"] = rows
            val both = listOf(left.doc, right.doc)
            val updated = both.mapNotNull { it["updated_at_ms"] as? Long }
            if (updated.size == 2) merged["updated_at_ms"] = updated.max()
            val created = both.mapNotNull { it["created_at_ms"] as? Long }
            if (created.size == 2) merged["created_at_ms"] = created.filter { it > 0 }.minOrNull() ?: 0L
            return Watchlist(merged)
        }
    }
}
