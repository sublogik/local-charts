package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Instrument
import java.math.BigInteger
import java.util.Locale

internal data class NamedList(
    val id: String, val title: String, val symbols: List<Instrument>,
    /** By [Instrument.key], where the list says more than the ticker. */
    val names: Map<String, String> = emptyMap(),
    /** Bind an edit to the rows the user saw, even if a new list reuses the name. */
    val tag: Fields? = null
)

internal data class ListChange(
    val seen: NamedList, val add: List<Instrument> = emptyList(),
    val remove: Set<Instrument> = emptySet(), val rename: String? = null
)

/** Ids refer to individual rows, including duplicates. Removing a favorite
 * removes only rows seen on this phone. A later recreation has a new id. */
internal class WorkspaceList private constructor(
    val title: String,
    val rows: List<Pair<Number, Instrument>>,
    val labels: Map<String, String> = emptyMap()
) {
    val items get() = rows.map { it.second }.distinct()

    /** Preview and upload must honor the same observed deletions, including
     * when the PC recreated a symbol under another row id while offline. */
    private data class Delta(val add: List<Instrument>, val remove: List<Number>)

    private fun delta(base: Fields, current: List<Instrument>): Delta {
        require(current.size <= MAX_ENTRIES)
        val currentKeys = current.mapTo(hashSetOf()) { it.key }
        val present = rows.mapTo(hashSetOf()) { it.second.key }
        val add = current.distinct().filter { it.key !in base && it.key !in present }
        val missing = base.entries.filter { it.key !in currentKeys }
            .associate { it.key to (it.value as List<*>).toHashSet() }
        val remove = rows.mapNotNull { (id, item) ->
            if (missing[item.key]?.contains(id) == true) id else null
        }
        return Delta(add, remove)
    }

    fun mergedCount(base: Fields, current: List<Instrument>): Int {
        val (add, remove) = delta(base, current)
        val deleted = remove.toHashSet()
        val kept = rows.asSequence().filter { it.first !in deleted }.map { it.second }.toHashSet()
        return kept.size + add.size
    }

    fun patch(base: Fields, current: List<Instrument>, create: Boolean): Fields? {
        val (add, remove) = delta(base, current)
        if (add.isEmpty() && remove.isEmpty()) return null
        val patch = linkedMapOf<String, Any?>(
            "add" to add.map { mapOf("source" to it.feed.lowercase(Locale.ROOT), "symbol" to it.symbol) },
            "remove" to remove
        )
        if (create) patch["name"] = "Favorites"
        return patch
    }

    fun baseline(): Fields = rows.groupBy({ it.second.key }, { it.first })

    companion object {
        const val MAX_ENTRIES = 5000
        const val FAVORITES = "watchlist.favorites"
        val EMPTY = WorkspaceList("", emptyList())

        fun read(bytes: ByteArray): WorkspaceList {
            val doc = ExactJson.read(bytes)
            val title = doc["name"] as String
            require(title.isNotBlank() && title.length <= 400)
            val entries = doc["entries"] as List<*>
            require(entries.size <= MAX_ENTRIES)
            val ids = hashSetOf<Number>()
            val labels = linkedMapOf<String, String>()
            val rows = entries.map { entry ->
                val row = ExactJson.obj(entry)
                val id = row["id"] as Number
                require((id is Long && id >= 0 || id is BigInteger && id.signum() >= 0 && id.bitLength() <= 64)
                    && ids.add(id))
                val market = ExactJson.obj(row["instrument"])
                val item = Instrument((market["source"] as String).uppercase(Locale.ROOT), market["symbol"] as String)
                (row["label"] as? String)?.takeIf { it.isNotBlank() }?.let { labels.putIfAbsent(item.key, it) }
                id to item
            }
            return WorkspaceList(title, rows, labels)
        }
    }
}
