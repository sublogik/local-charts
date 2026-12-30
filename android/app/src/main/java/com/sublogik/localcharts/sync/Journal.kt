package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.ChartLayout
import java.io.ByteArrayOutputStream
import java.io.InputStream
import java.util.Base64
import java.util.zip.DeflaterOutputStream
import java.util.zip.InflaterInputStream

internal enum class Problem { CODE, ADDRESS, MISSING, INCOMPLETE, INVALID, NEWER, PERMISSION, NETWORK, FULL, STORE, CONFLICT, OCCUPIED }
internal class SyncFailure(val problem: Problem) : Exception()

internal interface Exchange {
    /** An authenticated listing. A failed read never looks like an empty directory. */
    fun files(): Map<String, Int>
    fun get(id: String, size: Int): ByteArray
    fun put(id: String, packet: ByteArray)

    /** Whether the last listing passed over the packets of another workspace. */
    val shared: Boolean get() = false

    /** Refuses later requests and ends a download on its way. An upload that has
     * begun goes on, so that its answer is not lost. Safe from any thread. */
    fun cancel() {}
}

internal fun InputStream.bounded(limit: Int): ByteArray {
    val output = ByteArrayOutputStream()
    val block = ByteArray(32 * 1024)
    while (true) {
        val n = read(block)
        if (n < 0) break
        if (output.size() + n > limit) throw SyncFailure(Problem.FULL)
        output.write(block, 0, n)
    }
    return output.toByteArray()
}

internal data class NamedList(
    val id: String, val title: String, val symbols: List<Instrument>,
    /** By [Instrument.key], where the list says more than the ticker. */
    val names: Map<String, String> = emptyMap()
)
internal data class Snapshot(
    val packets: Set<String> = emptySet(),
    val previous: Map<String, String> = emptyMap(),
    val lists: List<NamedList> = emptyList(),
    val layouts: List<ChartLayout> = emptyList(),
    /** More layouts than the phone can preview. The list then has the latest ones. */
    val partial: Boolean = false,
    val pending: Pending? = null,
    /** What Favorites calls its markets, as [NamedList.names]. */
    val names: Map<String, String> = emptyMap()
)
/** A packet about to be sent, noted first because its answer can be lost. Once
 * storage lists it, [base] is what the phone last agreed on with the workspace. */
internal data class Pending(val packet: String, val base: Map<String, String>)
internal data class Report(val snapshot: Snapshot, val symbols: List<Instrument>, val sent: Boolean)

/** Read-only index of immutable encrypted packets. Only keep headers in memory.
 * A parent must be present for the same record, even when a mirror is catching up.
 * Sibling edits get the same three-way merge as the desktop. */
internal class Journal(private val key: WorkspaceKey, private val store: Exchange) {
    private data class Node(
        val id: String, val parents: List<String>, val revision: Long,
        val modified: Long, val device: String, val deleted: Boolean
    )

    private val files = linkedMapOf<String, Int>()
    private val histories = linkedMapOf<String, MutableMap<String, Node>>()
    private var changes = 0
    private var byteCount = 0
    // Layouts are only previews, so running out of room for them must not stop
    // Favorites. The desktop allows as much for one read of the workspace.
    private val listRoom = Room(48_000_000)
    private val layoutRoom = Room(MAX_BYTES)
    private var symbols = 0

    // Adjacent changes to different charts often share a packet. Keep
    // only the last decoded packet, never a full unencrypted history.
    private var recentId: String? = null
    private var recent = emptyList<Fields>()

    private class Room(var left: Int)

    /** One saved version of a layout. The hash covers its complete content. The
     * structure leaves out the name, like layout_structure_hash on the desktop. */
    private class Version(val layout: ChartLayout?, val hash: String, val structure: String)

    private fun packet(id: String, size: Int): List<Fields> {
        if (id == recentId) return recent
        val bytes = store.get(id, size)
        if (bytes.size != size || WorkspaceKey.digest(bytes) != id) throw SyncFailure(Problem.INVALID)
        val plain = key.open(bytes)
        val fields = try { ExactJson.read(plain) } finally { plain.fill(0) }
        if (fields["v"] != 1L || fields.size != 2) throw SyncFailure(Problem.NEWER)
        val list = fields["changes"] as List<*>
        require(list.size <= 10_000)
        recent = list.map(ExactJson::obj)
        recentId = id
        return recent
    }

    private fun read(index: Map<String, Int>) {
        if (index.size > 10_000 || index.values.sumOf { it.toLong() } > MAX_BYTES) throw SyncFailure(Problem.FULL)
        require(index.all { (id, size) -> ID.matches(id) && size in 32..WorkspaceKey.MAX_PACKET })
        for ((id, size) in index) {
            if (Thread.currentThread().isInterrupted) throw InterruptedException()
            val records = packet(id, size)
            files[id] = size
            changes += records.size
            byteCount += size
            if (changes > 100_000) throw SyncFailure(Problem.FULL)
            for (change in records) {
                val name = change["name"] as String
                if (!WATCHLIST.matches(name) && !LAYOUT.matches(name)) continue
                if (change.size != 3 || "value" !in change) throw SyncFailure(Problem.NEWER)
                val parents = (change["parents"] as List<*>).map { it as String }
                require(parents.size <= 64 && parents.all(ID::matches) && parents == parents.distinct().sorted())
                val value = change["value"]?.let(ExactJson::obj)
                val node = if (value != null) {
                    if (value["schema"] != 1L || value.size != 5) throw SyncFailure(Problem.NEWER)
                    val revision = value["revision"] as Long
                    val device = value["device"] as String
                    require(revision in 0 until Long.MAX_VALUE && device.length in 1..64 && value["data"] is String)
                    Node(id, parents, revision, value["modified"] as Long, device, false)
                } else Node(id, parents, 0, 0, "", true)
                require(histories.getOrPut(name) { linkedMapOf() }.put(id, node) == null)
            }
        }
    }

    private fun heads(history: Map<String, Node>): List<String> {
        val heads = history.keys.toMutableSet()
        for (node in history.values) {
            for (parent in node.parents) {
                if (parent !in history) throw SyncFailure(Problem.INCOMPLETE)
                heads.remove(parent)
            }
        }
        if (heads.isEmpty() || heads.size > 64) throw SyncFailure(Problem.INVALID)
        return heads.sorted()
    }

    private fun commonHeads(history: Map<String, Node>, tips: List<Node>): Set<String> {
        var common: Set<String>? = null
        for (tip in tips) {
            val known = hashSetOf<String>()
            val stack = java.util.ArrayDeque<String>()
            stack.add(tip.id)
            while (stack.isNotEmpty()) {
                val next = stack.removeLast()
                if (known.add(next)) stack.addAll(history.getValue(next).parents)
            }
            common = common?.intersect(known) ?: known
        }
        val latest = common.orEmpty().toMutableSet()
        for (id in common.orEmpty()) latest.removeAll(history.getValue(id).parents.toSet())
        return latest
    }

    private fun <T> document(name: String, node: Node, parse: (InputStream) -> T): T {
        val record = packet(node.id, files.getValue(node.id)).single { it["name"] == name }
        val room = if (LAYOUT.matches(name)) layoutRoom else listRoom
        val bytes = Base64.getDecoder().decode(ExactJson.obj(record["value"])["data"] as String)
        require(bytes.size <= MAX_WIRE)
        try {
            val stream = if (bytes.size > 4 && bytes.copyOfRange(0, 4).contentEquals(ZLIB)) {
                InflaterInputStream(bytes.inputStream(4, bytes.size - 4))
            } else bytes.inputStream()
            // Keep both ceilings in force while skipping unknown desktop fields.
            return object : java.io.FilterInputStream(stream) {
                private var size = 0
                private fun count(n: Int) {
                    if (n <= 0) return
                    size += n
                    room.left -= n
                    if (size > MAX_RAW || room.left < 0) throw SyncFailure(Problem.FULL)
                }

                override fun read() = super.read().also { if (it >= 0) count(1) }
                override fun read(b: ByteArray, off: Int, len: Int) = super.read(b, off, len).also(::count)
            }.use(parse)
        } finally {
            bytes.fill(0)
        }
    }

    private fun parse(name: String, node: Node): Watchlist {
        val doc = document(name, node, ExactJson::read)
        if (name == STARS) {
            require(doc["is_favorites"] == true && doc["id"] == 0L)
        } else {
            require(doc["is_favorites"] != true && doc["id"].toString() == name.substringAfter('.'))
        }
        return Watchlist(doc)
    }

    private fun tips(history: Map<String, Node>, ids: List<String> = heads(history)) =
        ids.map(history::getValue).filterNot { it.deleted }
            .sortedWith(compareBy(Node::revision, Node::modified, Node::device, Node::id))

    private fun version(name: String, node: Node): Version {
        val digest = LayoutDigest()
        val layout = document(name, node) { LayoutIndex.project(name, digest.reading(it)) }
        return Version(layout, digest.content(), digest.structure())
    }

    /** The same layouts as History::resolve and layout_copy on the desktop: the
     * latest version under its own name, then a copy of each version that lost
     * to a concurrent one. Every reader derives the same identity for a copy. A
     * later save does not remove it, only a packet for the copy itself does. */
    private fun versions(name: String, history: Map<String, Node>): List<ChartLayout> {
        val known = hashMapOf<String, Version>()
        fun read(node: Node) = known.getOrPut(node.id) { version(name, node) }
        val copies = linkedMapOf<String, ChartLayout>()
        fun merge(tips: List<Node>): Version? {
            var current = read(tips.firstOrNull() ?: return null)
            if (tips.size == 1) return current
            val base = commonHeads(history, tips).maxOrNull()?.let(history::get)
                ?.takeUnless { it.deleted }?.let(::read)?.hash
            for (node in tips.drop(1)) {
                val next = read(node)
                if (next.hash == current.hash || next.hash == base) continue
                if (current.hash != base && current.structure != next.structure) {
                    val copy = "layout." + (current.hash.take(15).toLong(16) or (1L shl 60))
                    val lost = current.layout
                    if (lost != null && copy !in histories) {
                        val title = lost.title
                        val end = title.offsetByCodePoints(0, minOf(175, title.codePointCount(0, title.length)))
                        copies[copy] = lost.copy(id = copy, title = title.take(end) + " · " + current.hash.take(8))
                    }
                }
                current = next
            }
            return current
        }
        val latest = merge(tips(history))?.layout
        for (node in history.values) if (node.parents.size > 1) merge(tips(history, node.parents))
        return listOfNotNull(latest) + copies.values
    }

    /** The layouts to preview, and whether some had to be left out. */
    private fun layoutIndex(): Pair<List<ChartLayout>, Boolean> {
        var slots = 0
        var partial = false
        val layouts = mutableListOf<ChartLayout>()
        val recent = histories.filterKeys(LAYOUT::matches).entries
            .sortedByDescending { (_, history) -> tips(history).lastOrNull()?.modified ?: Long.MIN_VALUE }
        for ((name, history) in recent) {
            val found = try {
                versions(name, history)
            } catch (e: SyncFailure) {
                if (e.problem != Problem.FULL) throw e
                partial = true
                if (layoutRoom.left < 0) break
                continue
            }
            for (layout in found) {
                if (layouts.size >= 1000 || slots + layout.slots.size > 10_000) {
                    partial = true
                    continue
                }
                slots += layout.slots.size
                layouts += layout
            }
        }
        return layouts.sortedBy { it.title } to partial
    }

    private fun resolve(name: String): Watchlist? {
        val history = histories[name] ?: return null
        // As on desktop, the last shared list may itself be the merge of
        // several packets. Keep only headers as we walk back to that base.
        var current = tips(history)
        val levels = mutableListOf<List<Node>>()
        while (current.isNotEmpty()) {
            if (levels.size >= history.size) throw SyncFailure(Problem.INVALID)
            levels.add(current)
            if (current.size == 1) break
            val parents = current.first().parents
            val shared = if (current.all { it.parents == parents }) parents
                else commonHeads(history, current).toList()
            current = tips(history, shared)
        }

        var base: Watchlist? = null
        for (level in levels.asReversed()) {
            var merged = parse(name, level.first())
            for (node in level.drop(1)) merged = Watchlist.merge(base, merged, parse(name, node))
            base = merged
        }
        val list = base ?: return null
        symbols += list.rows.size
        if (symbols > 100_000) throw SyncFailure(Problem.FULL)
        return list
    }

    private fun change(doc: Fields, device: String, now: Long): Fields {
        val history = histories[STARS]
        val parents = history?.let(::heads).orEmpty()
        val revision = (history?.values?.maxOfOrNull { it.revision } ?: 0L) + 1
        require(revision in 1 until Long.MAX_VALUE)
        val plain = ExactJson.write(doc)
        if (plain.size > MAX_RAW) throw SyncFailure(Problem.FULL)
        val wire = if (plain.size > MAX_WIRE) {
            val stream = ByteArrayOutputStream()
            stream.write(ZLIB)
            DeflaterOutputStream(stream).use { it.write(plain) }
            stream.toByteArray()
        } else plain
        if (wire.size > MAX_WIRE) throw SyncFailure(Problem.FULL)
        val value = mapOf("schema" to 1L, "revision" to revision, "modified" to now,
            "device" to device, "data" to Base64.getEncoder().encodeToString(wire))
        return mapOf("name" to STARS, "parents" to parents, "value" to value)
    }

    private fun append(records: List<Fields>, note: (String) -> Unit) {
        val encoded = ExactJson.write(mapOf("v" to 1L, "changes" to records))
        if (encoded.size > WorkspaceKey.MAX_PACKET - 32) throw SyncFailure(Problem.FULL)
        val bytes = try { key.seal(encoded) } finally { encoded.fill(0) }
        if (files.size >= 10_000 || changes + records.size > 100_000 || byteCount + bytes.size > MAX_BYTES) {
            throw SyncFailure(Problem.FULL)
        }
        val id = WorkspaceKey.digest(bytes)
        note(id)
        if (Thread.currentThread().isInterrupted) throw InterruptedException()
        store.put(id, bytes)
        files[id] = bytes.size
    }

    /** One per read or commit. Preview never creates a packet, including a marker.
     * [note] must save the snapshot it is given before it returns. */
    fun run(
        previous: Snapshot, local: List<Instrument>, device: String,
        create: Boolean = false, preview: Boolean = false, now: Long = System.currentTimeMillis(),
        named: (Instrument) -> String? = { null }, note: (Snapshot) -> Unit = {}
    ): Report {
        check(files.isEmpty())
        val index = store.files()
        if (!index.keys.containsAll(previous.packets)) throw SyncFailure(Problem.INCOMPLETE)
        if (index.isEmpty() && !create) throw SyncFailure(Problem.MISSING)
        // Two workspaces side by side would never exchange anything.
        if (index.isEmpty() && preview && store.shared) throw SyncFailure(Problem.OCCUPIED)
        if (!preview && index.isNotEmpty() && index.keys == previous.packets && local.toSet().size == previous.previous.size &&
            local.all { it.key in previous.previous }) return Report(previous, local, false)
        read(index)
        val original = resolve(STARS) ?: Watchlist.empty(now)
        val lists = histories.keys.filter { it != STARS && WATCHLIST.matches(it) }.mapNotNull { id ->
            resolve(id)?.let { NamedList(id, it.name, it.instruments, it.names) }
        }.sortedBy { it.title }
        if (lists.size > 200) throw SyncFailure(Problem.FULL)
        val (layouts, partial) = layoutIndex()
        val base = previous.pending?.takeIf { it.packet in index }?.base ?: previous.previous
        // A favorite can come from another list, which has its name.
        val result = original.edit(base, local, now) { item ->
            lists.firstNotNullOfOrNull { it.names[item.key] } ?: named(item)
        }
        val edited = original !== result
        if (!preview && (edited || index.isEmpty())) {
            append(if (edited) listOf(change(result.doc, device, now)) else emptyList()) { id ->
                // The phone shows what others added only after the answer. Until
                // then a symbol missing here is not one the user removed.
                val shown = local.mapTo(hashSetOf()) { it.key }
                note(previous.copy(previous = base, pending = Pending(id, result.base.filterKeys(shown::contains))))
            }
        }
        return Report(Snapshot(files.keys.toSet(), result.base, lists, layouts, partial, names = result.names), result.instruments, edited && !preview)
    }

    companion object {
        private val ID = Regex("[0-9a-f]{64}")
        private const val STARS = "watchlist.favorites"
        private val LAYOUT = Regex("""layout\.(0|[1-9][0-9]{0,19})""")
        private val WATCHLIST = Regex("""watchlist\.(favorites|0|[1-9][0-9]{0,19})""")
        private const val MAX_BYTES = 128 * 1024 * 1024
        private const val MAX_RAW = 24_000_000
        private const val MAX_WIRE = 900_000
        private val ZLIB = "DVZ1".toByteArray()
    }
}
