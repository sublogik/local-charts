package com.sublogik.localcharts.sync

import android.database.sqlite.SQLiteDatabase
import com.sublogik.localcharts.link.LinkView
import com.sublogik.localcharts.model.Instrument
import java.io.File
import java.io.IOException
import java.io.InputStream
import java.util.concurrent.CompletableFuture
import java.util.concurrent.TimeUnit

/** Same connection, pin and lifecycle as the chart page. */
internal interface WorkspaceLink {
    val view: LinkView
    fun watch(watcher: () -> Unit)
    fun unwatch(watcher: () -> Unit)
    fun hold(on: Boolean)
    fun exchange(peer: String, request: ByteArray): CompletableFuture<InputStream>
}

/** Only the workspace executor owns these files. The preview is disposable
 * until the user's choice has reached disk. Promote it by rename, so the
 * phone never keeps a second full copy or downloads the first page twice. */
internal class PhoneWorkspace(private val root: File, private val link: WorkspaceLink) : AutoCloseable {
    private val preview = File(root, "workspace-review.sqlite")
    private val saved = File(root, "workspace.sqlite")
    private var opened: WorkspaceDb? = null
    private var session: DirectWorkspace? = null
    private var bound: String? = null

    @Volatile var online = false

    private fun wire(peer: String) = WorkspaceChannel { bytes ->
        if (!online) throw IOException()
        val reply = link.exchange(peer, bytes)
        try {
            reply.get(20, TimeUnit.SECONDS)
        } catch (e: Exception) {
            // If a reply crossed the timeout, release the reader as well.
            if (!reply.cancel(false)) reply.thenAccept { it.close() }
            throw IOException(e)
        }
    }

    private fun connect(peer: String): DirectWorkspace {
        session?.let {
            if (bound != peer) throw WorkspaceFailure("replaced")
            return it
        }
        if (!saved.exists()) {
            // A crash after checkpointing permission, before promotion.
            if (!preview.isFile) throw WorkspaceFailure("storage")
            WorkspaceDb(preview, peer).use { db ->
                if (db.get("page") == null) throw WorkspaceFailure("storage")
            }
            if (!preview.renameTo(saved)) throw WorkspaceFailure("storage")
        }
        val db = WorkspaceDb(saved, peer)
        opened = db
        bound = peer
        return DirectWorkspace(db, wire(peer)).also { session = it }
    }

    fun review(peer: String, local: List<Instrument>, paired: Boolean): DirectWorkspace.Review {
        if (paired) return connect(peer).preview(local)
        if (saved.exists()) throw WorkspaceFailure("replaced")
        clearPreview()
        if (!root.isDirectory && !root.mkdirs()) throw WorkspaceFailure("storage")
        return WorkspaceDb(preview, peer).use { DirectWorkspace(it, wire(peer)).preview(local) }
    }

    fun clearPreview() {
        if (preview.exists() && !SQLiteDatabase.deleteDatabase(preview)) throw WorkspaceFailure("storage")
    }

    fun offline(peer: String): DirectWorkspace.Result? {
        val real = connect(peer)
        val db = requireNotNull(opened)
        if (db.get("accepted") == null || db.get("page")?.get("review") == true) return null
        return real.snapshot(null)
    }

    fun sync(peer: String, local: List<Instrument>, token: String?, review: DirectWorkspace.Review?) =
        connect(peer).sync(local, token, review)

    /** Local changes serialize with the socket worker. They remain editable
     * when the PC is asleep or syncing is paused. */
    fun edit(peer: String, change: DirectWorkspace.() -> Unit): DirectWorkspace.Result {
        val real = connect(peer)
        val db = requireNotNull(opened)
        if (db.get("accepted") == null || db.get("page")?.get("review") == true)
            throw WorkspaceFailure("review")
        real.change()
        return real.snapshot(null)
    }

    /** Read-only query for a single chart's drawings and referenced pictures. */
    fun drawings(peer: String, market: String, layout: String? = null, chart: String? = null): WorkspaceArtwork.ChartArtwork? {
        val real = connect(peer)
        val db = requireNotNull(opened)
        val page = db.get("page") ?: return null
        if (db.get("accepted") == null || page["review"] == true) return null
        val sharing = page["sharing"] as? List<*> ?: return null
        if ("layouts" !in sharing) return WorkspaceArtwork.ChartArtwork(market, layout, chart, emptyList(), emptyMap())
        return real.artwork.loadForChart(market, layout, chart)
    }

    override fun close() {
        opened?.close()
        opened = null
        session = null
        bound = null
    }
}
