package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.LayoutSlot
import java.security.SecureRandom
import java.util.Locale

internal data class LayoutVersion(val tag: Fields?, val draft: String?)

internal sealed class LayoutChange {
    data class Create(val id: Long, val title: String, val slots: List<LayoutSlot>) : LayoutChange()
    data class Rename(val id: String, val expected: LayoutVersion, val title: String) : LayoutChange()
    data class UpdateSlots(val id: String, val expected: LayoutVersion, val updates: Map<String, LayoutSlot>) : LayoutChange()
    data class Delete(val id: String, val expected: LayoutVersion) : LayoutChange()
}

/** Chart identity stays with the drawing anchors across edits and reorders.
 * Work with a full set of fields only for a layout that is being edited. */
internal data class WorkspaceLayout(val name: String, val fields: Fields, val tag: Fields?, val draft: String?) {
    val title get() = fields["name"] as String

    fun renamed(title: String) = copy(fields = fields + ("name" to title.trim()))

    fun replaceSlot(id: String, input: LayoutSlot): WorkspaceLayout {
        val charts = (fields["charts"] as List<*>).map(ExactJson::obj)
        val index = charts.indexOfFirst { it["id"].toString() == id }
        require(index >= 0)
        val next = charts[index].toMutableMap()
        val old = listOf(next["source"], next["symbol"])
        if (old != listOf(input.instrument.feed.lowercase(Locale.ROOT), input.instrument.symbol)) {
            require(input.instrument.charted)
            setInstrument(next, input.instrument)
        }
        next["timeframe"] = interval(input.period)
        next["session"] = input.session.takeUnless { it == LayoutSlot.REGULAR }
        if (input.extendedDays) next["extended_days"] = true else next.remove("extended_days")
        return copy(fields = fields + ("charts" to charts.toMutableList().apply { set(index, next) }))
    }

    companion object {
        private fun setInstrument(row: MutableMap<String, Any?>, instrument: Instrument) {
            require(instrument.symbol.toByteArray().size <= 128 && instrument.symbol.trim() == instrument.symbol
                && !instrument.symbol.startsWith("portfolio:"))
            row["source"] = instrument.feed.lowercase(Locale.ROOT)
            row["symbol"] = instrument.symbol
        }

        private fun interval(period: String) = when (period) {
            "1h" -> "Hour"
            "1D" -> "Day"
            "1W" -> "Week"
            "1M" -> "Month"
            "3M" -> "Quarter"
            "1Y" -> "Year"
            else -> period
        }

        private val random = SecureRandom()

        fun newId(): Long {
            val base = 1L shl 32
            val span = (1L shl 53) - base
            return base + ((random.nextLong() and Long.MAX_VALUE) % span)
        }

        fun new(id: Long, title: String, slots: List<LayoutSlot>): WorkspaceLayout {
            require(id > 0 && slots.size in 1..ChartLayout.MAX_CHARTS)
            val charts = slots.mapIndexed { i, input ->
                require(input.instrument.charted)
                val item = mutableMapOf<String, Any?>("id" to i + 1L, "timeframe" to interval(input.period),
                    "session" to input.session.takeUnless { it == LayoutSlot.REGULAR })
                setInstrument(item, input.instrument)
                if (input.extendedDays) item["extended_days"] = true
                item
            }
            return read("layout.$id", mapOf("id" to id, "name" to title.trim(), "charts" to charts,
                "timeframe" to interval(slots.first().period)), null, null)
        }

        fun read(name: String, fields: Fields, tag: Fields?, draft: String?): WorkspaceLayout {
            require(name == "layout.${fields["id"]}" && (fields["id"] as Number).toString().toULongOrNull() != null)
            val title = fields["name"] as String
            require(title.isNotBlank() && title.codePointCount(0, title.length) <= 200 && title.none(Char::isISOControl))
            val charts = (fields["charts"] as List<*>).map(ExactJson::obj)
            require(charts.size in 1..ChartLayout.MAX_CHARTS)
            val keys = charts.map { (it["id"] as Number).toString() }.toSet()
            require(keys.size == charts.size)
            val grid = fields["columns"] as? List<*>
            if (grid != null) {
                val order = grid.flatMap { ExactJson.obj(it)["chart_ids"] as List<*> }.map { it.toString() }
                require(order.size == keys.size && order.toSet() == keys)
            }
            return WorkspaceLayout(name, fields, tag, draft)
        }
    }
}

internal class WorkspaceLayouts(private val db: WorkspaceDb) {
    fun open(name: String): WorkspaceLayout? {
        require(name.startsWith("layout."))
        val edit = db.get("layout:$name")
        if (edit != null) {
            val value = edit["record"] ?: return null
            return WorkspaceLayout.read(name, ExactJson.obj(value),
                edit["expected"]?.let(WorkspaceWire::tag), edit["id"] as String)
        }
        val row = db.record(name) ?: return null
        val value = row.bytes ?: return null
        return WorkspaceLayout.read(name, ExactJson.read(value), row.tag, null)
    }

    fun snapshot(): List<ChartLayout> = snapshotWithVersions().first

    fun snapshotWithVersions(): Pair<List<ChartLayout>, Map<String, LayoutVersion>> {
        val changed = db.keys("layout:").toHashSet()
        val rows = mutableListOf<ChartLayout>()
        val versions = linkedMapOf<String, LayoutVersion>()
        db.each("layouts", "layout") { name, bytes ->
            if ("layout:$name" !in changed) {
                LayoutIndex.project(name, bytes.inputStream(), true)?.let { layout ->
                    rows += layout
                    versions[name] = LayoutVersion(db.liveTag(name), null)
                }
            }
        }
        for (key in changed) {
            val name = key.removePrefix("layout:")
            val draft = db.get(key) ?: continue
            val edit = draft["record"] ?: continue
            LayoutIndex.project(name, ExactJson.write(edit).inputStream(), true)?.let { layout ->
                rows += layout
                versions[name] = LayoutVersion(
                    draft["expected"]?.let(WorkspaceWire::tag),
                    draft["id"] as String
                )
            }
        }
        return rows.sortedBy { it.id } to versions
    }

    private fun matches(seen: WorkspaceLayout, expected: LayoutVersion): Boolean =
        (seen.tag == expected.tag && seen.draft == expected.draft) ||
            (seen.draft == null && db.wasPromoted(seen.name, expected.draft, seen.tag))

    fun apply(change: LayoutChange) {
        when (change) {
            is LayoutChange.Create -> add(WorkspaceLayout.new(change.id, change.title, change.slots))
            is LayoutChange.Rename -> {
                val seen = open(change.id) ?: throw WorkspaceFailure("deleted")
                if (!matches(seen, change.expected)) {
                    throw WorkspaceFailure("conflict")
                }
                replace(seen, seen.renamed(change.title))
            }
            is LayoutChange.UpdateSlots -> {
                val seen = open(change.id) ?: throw WorkspaceFailure("deleted")
                if (!matches(seen, change.expected)) {
                    throw WorkspaceFailure("conflict")
                }
                var next = seen
                for ((chartId, slot) in change.updates) {
                    next = next.replaceSlot(chartId, slot)
                }
                replace(seen, next)
            }
            is LayoutChange.Delete -> {
                val seen = open(change.id) ?: throw WorkspaceFailure("deleted")
                if (!matches(seen, change.expected)) {
                    throw WorkspaceFailure("conflict")
                }
                if (db.hasLayoutDrawings(seen.name.substringAfter('.'))) {
                    throw WorkspaceFailure("conflict")
                }
                replace(seen, null)
            }
        }
    }

    fun add(doc: WorkspaceLayout) {
        WorkspaceLayout.read(doc.name, doc.fields, null, null)
        if (db.version(doc.name) != null || db.get("layout:" + doc.name) != null) throw WorkspaceFailure("conflict")
        WorkspaceBatch.stage(db, doc.name, null, doc.fields)
    }

    fun replace(seen: WorkspaceLayout, next: WorkspaceLayout?) {
        if (next != null) {
            require(seen.name == next.name)
            WorkspaceLayout.read(next.name, next.fields, seen.tag, seen.draft)
        } else if (db.dependentDrafts(seen.name.substringAfter('.')).isNotEmpty()) {
            // Forgetting the only possible parent would strand a local drawing
            // and block the remaining queue on the next exchange.
            throw WorkspaceFailure("conflict")
        }
        WorkspaceBatch.replace(db, seen.name, seen.tag, seen.draft, seen.fields, next?.fields)
    }
}
