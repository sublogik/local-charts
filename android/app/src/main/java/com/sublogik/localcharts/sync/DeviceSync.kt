package com.sublogik.localcharts.sync

import android.content.Context
import android.content.Intent
import androidx.core.net.toUri
import android.os.Handler
import android.os.Looper
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.Instrument
import java.io.IOException
import java.util.concurrent.Executors
import java.security.GeneralSecurityException

/** One foreground service object for the current activity and its rotations.
 * Network, document provider and keystore access all stay off the UI thread.
 * Nothing connects before the user has picked a destination. */
internal class DeviceSync(
    private val app: Context, val state: MobileState,
    private val storage: ProtectedStore = ProtectedStore(app),
    private val persist: (String?) -> Boolean = state::checkpoint,
    private val exchange: (Pairing) -> Exchange = { it.exchange(app) },
    /** What this phone knows a market as, for a favorite that is new to the workspace. */
    private val named: (Instrument) -> String? = { null }
) {
    private val thread = Executors.newSingleThreadExecutor { r -> Thread(r, "workspace-io") }
    private val main = Handler(Looper.getMainLooper())
    private var checkpointPending = false
    private var active = false
    private var changed = false
    private var closed = false
    private var misses = 0
    private var pair: Pairing? = null
    private val later = Runnable { refresh() }
    private val expire = Runnable { cancelPreview(); update?.invoke() }
    private var previewId = 0
    /** The connection of the task that is running. */
    private var transfer: Transfer? = null
    /** What leaving the app cut short, to do on return. */
    private var resume: (() -> Unit)? = null
    var update: (() -> Unit)? = null

    class Review(val pairing: Pairing, val local: Int, val merged: Int, val lists: List<NamedList>,
                 val layouts: Int, val packets: Set<String>)

    var review: Review? = null
        private set
    var busy = false
        private set
    var problem: Problem? = null
        private set
    val paired get() = state.workspace != null
    val paused get() = state.paused
    val lists get() = pair?.snapshot?.lists.orEmpty()
    /** What the synced Favorites call their markets, by key. */
    val names get() = pair?.snapshot?.names.orEmpty()
    val layouts get() = pair?.snapshot?.layouts.orEmpty()
    val partial get() = pair?.snapshot?.partial == true
    val destination get() = pair?.place
    val address get() = pair?.takeIf { it.place == Place.SERVER }?.address
    val lastSync get() = pair?.syncedAt ?: 0L
    fun code() = pair?.key?.code()

    init {
        state.onFavoritesChanged = {
            if (paired && !paused) {
                changed = true
                if (!busy) schedule(1500L)
            }
        }
    }

    fun start(listener: () -> Unit) {
        update = listener
        active = true
        val again = resume
        resume = null
        if (again != null && !busy) again()
        if (paired && pair == null && !busy) {
            val file = requireNotNull(state.workspace)
            submit({ storage.load(file) }) {
                pair = it
                if (!paused) schedule(0L)
            }
        } else if (paired && !busy && !paused) schedule(0L)
        update?.invoke()
    }

    /** Nothing connects once the user has left the app, and only an upload that
     * has begun is finished. While the screen only rotates, a transfer goes on. */
    fun stop(leaving: Boolean = true) {
        active = false
        update = null
        main.removeCallbacks(later)
        if (leaving) transfer?.cancel()
    }

    fun close() {
        stop()
        cancelPreview()
        state.onFavoritesChanged = null
        closed = true
        thread.shutdownNow()
    }

    private fun schedule(ms: Long) {
        main.removeCallbacks(later)
        if (paired && active && !paused) main.postDelayed(later, ms)
    }

    /** A task that connects does so through `link`, which leaving the app stops.
     * That is no failure: `again` runs on return. */
    private fun <T> submit(
        task: () -> T, link: Transfer? = null, again: () -> Unit = {}, onSuccess: (T) -> Unit
    ) {
        if (busy || closed) return
        busy = true
        transfer = link
        problem = null
        main.removeCallbacks(later)
        update?.invoke()
        thread.execute {
            val outcome = runCatching(task)
            main.post {
                if (closed) return@post
                busy = false
                transfer = null
                outcome.fold({
                    misses = 0
                    onSuccess(it)
                }, failed@{ e ->
                    if (link?.stopped == true) {
                        if (active) again() else resume = again
                        return@failed
                    }
                    problem = when (e) {
                        is SyncFailure -> e.problem
                        is SecurityException -> Problem.PERMISSION
                        is IOException -> Problem.NETWORK
                        is GeneralSecurityException -> Problem.INVALID
                        else -> Problem.INVALID
                    }
                    misses = (misses + 1).coerceAtMost(4)
                    if (problem == Problem.NETWORK || problem == Problem.INCOMPLETE) {
                        schedule(15_000L shl misses)
                    }
                })
                if (!busy && changed && problem == null) schedule(1500L)
                update?.invoke()
            }
        }
    }

    fun preview(place: Place, address: String, token: String, code: String, create: Boolean) {
        if (paired || busy) return
        cancelPreview()
        val request = previewId
        val local = state.favorites
        lateinit var pairing: Pairing
        val link = Transfer { exchange(pairing) }
        submit({
            val key = if (create) WorkspaceKey.create() else try {
                WorkspaceKey.parse(code)
            } catch (_: IllegalArgumentException) { throw SyncFailure(Problem.CODE) }
            val pair = if (place == Place.SERVER) {
                Pairing(place, origin(address), token.trim(), key, create)
            } else {
                val uri = address.toUri()
                if (uri.scheme != android.content.ContentResolver.SCHEME_CONTENT || !android.provider.DocumentsContract.isTreeUri(uri)) {
                    throw SyncFailure(Problem.PERMISSION)
                }
                Pairing(place, address, "", key, create)
            }
            pairing = pair
            val check = Journal(key, link).run(Snapshot(), local, pair.device, create, preview = true)
            Review(pair, local.size, check.symbols.size, check.snapshot.lists,
                check.snapshot.layouts.size, check.snapshot.packets)
        }, link, { if (request == previewId) preview(place, address, token, code, create) }) {
            if (request == previewId) {
                review = it
                main.postDelayed(expire, 180_000L)
            }
        }
    }

    fun cancelPreview() {
        previewId++
        main.removeCallbacks(expire)
        review = null
        if (!paired) problem = null
    }

    fun confirm() {
        if (paired || busy) return
        val ready = review ?: return
        // The user has confirmed. Dismissing the panel may dismiss a
        // preview, but must not cancel a confirmed pairing in progress.
        cancelPreview()
        install(ready)
    }

    private fun install(ready: Review) {
        val initial = ready.pairing
        val link = Transfer { exchange(initial) }
        submit({
            val index = link.files()
            if (index.keys != ready.packets) throw SyncFailure(Problem.CONFLICT)
            val id = storage.save(initial)
            if (initial.place == Place.FOLDER) {
                app.contentResolver.takePersistableUriPermission(initial.address.toUri(), GRANTS)
            }
            id
        }, link, { install(ready) }) { id ->
            state.paused = false
            pair = initial
            state.install(id, null, null)
            // No server or folder write until the key can survive a restart.
            checkpoint { schedule(0L) }
        }
    }

    private fun checkpoint(next: () -> Unit) {
        val id = state.workspace
        checkpointPending = true
        submit({
            if (!persist(id)) throw SyncFailure(Problem.STORE)
            storage.trim(id)
        }) {
            checkpointPending = false
            next()
        }
    }

    fun refresh() {
        if (!paired || paused || busy || !active) return
        if (checkpointPending) return checkpoint { refresh() }
        val current = pair
        if (current == null) {
            val file = state.workspace ?: return
            submit({ storage.load(file) }) {
                pair = it
                schedule(0L)
            }
            return
        }
        val local = state.favorites
        changed = false
        val link = Transfer { exchange(current) }
        submit({
            val latest = Journal(current.key, link)
                .run(current.snapshot, local, current.device, create = current.create, named = named) {
                    beforeSending(current.sending(it))
                }
            val result = current.synced(latest.snapshot, System.currentTimeMillis())
            val id = if (current.create || latest.snapshot != current.snapshot || latest.symbols != local) {
                storage.save(result)
            } else null
            Triple(result, latest.symbols, id)
        }, link, { schedule(0L) }) { (result, symbols, id) ->
            pair = result
            if (id != null) {
                state.install(id, local, symbols)
                checkpoint { schedule(30_000L) }
            } else {
                schedule(30_000L)
            }
        }
    }

    /** On the I/O worker, while [busy] keeps every other task from changing the
     * reference. Without a durable note, nothing is sent. Each attempt writes
     * its own, so the one before goes, whether the upload arrives or not. */
    private fun beforeSending(pairing: Pairing) {
        val id = storage.save(pairing)
        state.point(id)
        if (!persist(id)) throw SyncFailure(Problem.STORE)
        storage.trim(id)
        main.post { pair = pairing }
    }

    fun setPaused(value: Boolean) {
        if (!paired || busy) return
        state.paused = value
        problem = null
        if (value) main.removeCallbacks(later) else refresh()
        update?.invoke()
    }

    fun forget() {
        if (busy || !paired) return
        val current = pair
        submit({
            storage.forget()
            current?.takeIf { it.place == Place.FOLDER }?.let {
                runCatching { app.contentResolver.releasePersistableUriPermission(it.address.toUri(), GRANTS) }
            }
        }) {
            pair = null
            state.install(null, null, null)
            state.paused = false
            changed = false
            checkpoint {}
        }
    }

    private companion object {
        const val GRANTS = Intent.FLAG_GRANT_READ_URI_PERMISSION or Intent.FLAG_GRANT_WRITE_URI_PERMISSION
    }
}
