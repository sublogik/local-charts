package com.sublogik.localcharts.sync

internal sealed class DrawingChange {
    data class Add(val drawing: WorkspaceDrawing) : DrawingChange()
    data class Replace(val seen: WorkspaceArtwork.Item, val next: WorkspaceDrawing?) : DrawingChange()
}

/** Keep a single current edit per drawing. An edit addresses both the version
 * the user saw and (for a scoped drawing) the layout that contained it. */
internal class WorkspaceArtwork(private val db: WorkspaceDb) {
    data class Item(
        val drawing: WorkspaceDrawing,
        val tag: Fields?,
        val parent: Fields?,
        val draft: String?
    )

    data class ChartArtwork(
        val market: String,
        val layout: String?,
        val chart: String?,
        val items: List<Item>,
        val pictures: Map<String, ByteArray>
    )

    private fun owner(layout: String?): Fields? = layout?.let {
        db.liveTag("layout.$it")
    }

    private fun overlay(name: String, edit: Fields): Item? {
        val record = edit["record"] ?: return null
        return Item(WorkspaceDrawing.read(name, ExactJson.obj(record)), edit["expected"]?.let(WorkspaceWire::tag),
            edit["parent"]?.let(WorkspaceWire::tag), edit["id"] as String)
    }

    /** Query on the workspace worker when the chart or workspace changes. */
    fun forChart(market: String, layout: String? = null, chart: String? = null): List<Item> {
        val items = mutableListOf<Item>()
        val parent by lazy { owner(layout) }
        db.drawings(market) { name, bytes, tag ->
            val drawing = WorkspaceDrawing.read(name, ExactJson.read(bytes))
            if (drawing.on(market, layout, chart) && (drawing.layout == null || parent != null)) {
                items += Item(drawing, tag, if (drawing.layout == null) null else parent, null)
            }
        }
        db.editedDrawings(market) { name, edit ->
            val item = overlay(name, edit) ?: return@editedDrawings
            if (item.drawing.on(market, layout, chart)) items += item
        }
        return items.sortedWith(compareBy({ it.drawing.z }, { it.drawing.name }))
    }

    /** Decode only the drawings and referenced pictures for one market/layout/chart. */
    fun loadForChart(market: String, layout: String? = null, chart: String? = null): ChartArtwork {
        val items = forChart(market, layout, chart)
        val pictures = linkedMapOf<String, ByteArray>()
        for (item in items) {
            val id = item.drawing.assetId ?: continue
            if (id !in pictures) picture(id)?.let { pictures[id] = it }
        }
        return ChartArtwork(market, layout, chart, items, pictures)
    }

    fun apply(change: DrawingChange) {
        when (change) {
            is DrawingChange.Add -> add(change.drawing)
            is DrawingChange.Replace -> replace(change.seen, change.next)
        }
    }

    fun picture(id: String): ByteArray? {
        val name = "drawingasset.$id"
        db.record(name)?.bytes?.let { return it }
        val record = db.get("art:$name")?.get("record") ?: return null
        return WorkspacePicture.read(name, ExactJson.write(record))
    }

    fun addPicture(bytes: ByteArray): String {
        val id = WorkspacePicture.hash(bytes)
        val name = "drawingasset.$id"
        if (picture(id) == null) {
            require(db.record(name) == null)
            WorkspaceBatch.stage(db, name, null, WorkspacePicture.document(bytes))
        }
        return id
    }

    fun add(drawing: WorkspaceDrawing) {
        val parent = owner(drawing.layout)
        val layout = drawing.layout
        if (layout != null && WorkspaceBatch.removing(db, layout)) throw WorkspaceFailure("deleted")
        if (layout != null && parent == null && !WorkspaceBatch.creating(db, layout)) throw WorkspaceFailure("deleted")
        if (db.record(drawing.name) != null || db.get("art:" + drawing.name) != null) {
            throw WorkspaceFailure("conflict")
        }
        WorkspaceBatch.stage(db, drawing.name, null, drawing.document, drawing.layout, parent)
    }

    /** Return the new edit handle so a second edit needn't reload the entire chart. */
    fun replace(seen: Item, drawing: WorkspaceDrawing?): Item? {
        val old = seen.drawing
        if (drawing != null) {
            require(drawing.name == old.name && drawing.layout == old.layout && drawing.chart == old.chart)
            if (old.layout != null && WorkspaceBatch.removing(db, old.layout)) throw WorkspaceFailure("deleted")
        }
        val id = WorkspaceBatch.replace(db, old.name, seen.tag, seen.draft, old.document,
            drawing?.document, old.layout, seen.parent)
        val effectiveTag = db.record(old.name)?.tag ?: seen.tag
        return drawing?.let { Item(it, effectiveTag, seen.parent, id) }
    }
}
