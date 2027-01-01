package com.sublogik.localcharts.sync

import android.content.Context
import android.os.Handler
import android.os.Looper
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.ui.ThemeMode
import java.io.File
import java.io.IOException
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.ThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** Main-thread owner. The worker serializes previews, SQLite and socket reads.
 * A chart pairing can wake the link, but never grants workspace permission. */
internal class DeviceSync(
    app: Context, val state: MobileState, private val link: WorkspaceLink,
    root: File = File(app.noBackupFilesDir, "workspace"),
    private val persist: (String?) -> Boolean = state::checkpoint
) {
    // Serialize cleanup, file promotion and edits. Release the thread when
    // sync is unused, paused or backgrounded between foreground sessions.
    private val worker = ThreadPoolExecutor(0, 1, 45, TimeUnit.SECONDS, LinkedBlockingQueue()) {
        Thread(it, "workspace-io")
    }
    private val main = Handler(Looper.getMainLooper())
    private val workspace = PhoneWorkspace(root, link)
    private var listener: (() -> Unit)? = null
    private var status: (() -> Unit)? = null
    private var active = false
    private var closed = false
    private var panel = false
    private var held = false
    private var loaded = false
    private var checkpoint = false
    private var changed = false
    private var errors = 0
    private var generation = 0
    private var staged = false
    private var reviewedPeer: String? = null
    private var view = link.view
    private val watcher: () -> Unit = { linkChanged() }
    private val later = Runnable { refresh() }

    enum class Problem { OFFLINE, REFUSED, APPROVAL, PAUSED, UPDATE, STORAGE, CHANGED, FULL, CONFLICT, REVIEW, LEGACY }

    var review: DirectWorkspace.Review? = null
        private set
    var busy = false
        private set
    var problem: Problem? = null
        private set
    var lastSync = 0L
        private set
    var lists = emptyList<NamedList>()
        private set
    var names = emptyMap<String, String>()
        private set
    var layouts = emptyList<ChartLayout>()
        private set
    var layoutVersions = emptyMap<String, LayoutVersion>()
        private set
    var intervals: SyncedIntervals? = null
        private set
    var artworkVersion = -1L
        private set
    var templates = emptyList<WorkspaceTemplate>()
        private set
    var preferences: SyncedPreferences? = null
        private set
    var favoriteTools: SyncedFavoriteTools? = null
        private set
    var favoriteIndicators: SyncedFavoriteIndicators? = null
        private set

    private val owner get() = state.workspace?.takeIf { it.startsWith(PREFIX) }?.removePrefix(PREFIX)
    val paired get() = owner != null
    val paused get() = state.paused
    val linkView get() = view
    val available get() = view.workspaceAvailable && view.peer != null && (owner == null || view.peer == owner)
    val issue: Problem? get() = when {
        state.workspace != null && !paired -> Problem.LEGACY
        paired && view.peer != null && owner != view.peer -> Problem.CHANGED
        view.phase == Phase.UPDATE || (view.phase == Phase.OPEN && !view.workspaceAvailable) -> Problem.UPDATE
        view.phase == Phase.REFUSED -> Problem.REFUSED
        view.phase == Phase.LOCKED -> Problem.STORAGE
        paired && !available -> Problem.OFFLINE
        else -> problem
    }

    init {
        // A process can die while the user is reading the preview. After
        // consent, this same file may be the only recoverable workspace.
        if (state.workspace == null) discardPreview()
        state.onFavoritesChanged = {
            if (review != null) {
                review = null
                problem = Problem.REVIEW
                status?.invoke()
            }
            if (paired && !paused) {
                changed = true
                if (!busy) schedule(1_000L)
            }
        }
    }

    fun start(onStatus: () -> Unit = {}, listener: () -> Unit) {
        check(!closed)
        this.listener = listener
        status = onStatus
        if (!active) link.watch(watcher)
        active = true
        view = link.view
        connection()
        if (paired && !loaded && !checkpoint && !busy) load()
        else if (!busy) schedule(0)
        listener()
        onStatus()
    }

    fun stop(leaving: Boolean = true) {
        active = false
        listener = null
        status = null
        link.unwatch(watcher)
        main.removeCallbacks(later)
        if (leaving) {
            cancelPreview()
            connection()
        }
    }

    fun close() {
        if (closed) return
        stop()
        closed = true
        state.onFavoritesChanged = null
        worker.execute { workspace.close() }
        worker.shutdown()
    }

    fun panel(open: Boolean) {
        if (closed) return
        panel = open
        if (!open) cancelPreview()
        connection()
    }

    private fun connection() {
        val want = active && (paired && !paused || panel && state.workspace == null)
        workspace.online = want && available
        if (want != held) {
            held = want
            link.hold(want)
        }
    }

    private fun linkChanged() {
        val old = view
        view = link.view
        if (old.peer == view.peer && old.workspaceAvailable == view.workspaceAvailable &&
            old.phase == view.phase && old.paired == view.paired &&
            old.trouble == view.trouble && old.tailscale == view.tailscale) return
        if (view.peer != old.peer) cancelPreview()
        connection()
        if (!available) main.removeCallbacks(later)
        else if (!busy && (!old.workspaceAvailable || view.peer != old.peer)) schedule(0)
        status?.invoke()
    }

    private fun schedule(delay: Long) {
        main.removeCallbacks(later)
        if (paired && active && !paused && available && review == null && problem != Problem.REVIEW)
            main.postDelayed(later, delay)
    }

    private fun load() {
        val peer = owner ?: return
        run({ workspace.offline(peer) }) { snapshot ->
            loaded = true
            if (snapshot != null) display(snapshot)
            schedule(0)
        }
    }

    private fun display(data: DirectWorkspace.Result): Boolean {
        val syncedTheme = data.preferences?.appTheme
        var themeApplied = false
        if (syncedTheme != null && syncedTheme.draft == null) {
            val tagKey = WorkspaceSetting.tagKey(syncedTheme.tag)
            if (tagKey != null && tagKey != state.syncedThemeTag) {
                WorkspaceSetting.themeModeOf(syncedTheme)?.let { mode ->
                    if (state.themeMode != ThemeMode.OUTDOOR && state.themeMode != mode) {
                        state.themeMode = mode
                        themeApplied = true
                    }
                }
                state.syncedThemeTag = tagKey
            }
        }
        if (!themeApplied && lists === data.lists && layouts === data.layouts &&
            layoutVersions === data.layoutVersions &&
            intervals === data.intervals && artworkVersion == data.artworkVersion &&
            templates === data.templates && preferences == data.preferences &&
            favoriteTools == data.favoriteTools && favoriteIndicators == data.favoriteIndicators) return false
        if (lists !== data.lists) {
            lists = data.lists
            names = buildMap { for (list in lists) putAll(list.names) }
        }
        layouts = data.layouts
        layoutVersions = data.layoutVersions
        intervals = data.intervals
        artworkVersion = data.artworkVersion
        templates = data.templates
        preferences = data.preferences
        favoriteTools = data.favoriteTools
        favoriteIndicators = data.favoriteIndicators
        listener?.invoke()
        return true
    }

    private fun <T> run(
        work: () -> T,
        preview: Int? = null,
        onError: ((Throwable) -> DirectWorkspace.Result?)? = null,
        finish: (T) -> Unit
    ) {
        check(!busy && !closed)
        busy = true
        main.removeCallbacks(later)
        status?.invoke()
        worker.execute {
            val result = try {
                Result.success(work())
            } catch (e: Exception) {
                Result.failure(e)
            }
            val refreshed = result.exceptionOrNull()?.let { err ->
                onError?.let { runCatching { it(err) }.getOrNull() }
            }
            main.post {
                if (closed) return@post
                busy = false
                if (preview == null || generation == preview) {
                    result.fold({ value ->
                        errors = 0
                        problem = null
                        finish(value)
                    }, { e ->
                        if (refreshed != null) display(refreshed)
                        problem = when (e) {
                            is IOException -> Problem.OFFLINE
                            is WorkspaceFailure -> when (e.reason) {
                                "review" -> Problem.REVIEW
                                "unpaired", "forbidden" -> Problem.APPROVAL
                                "paused" -> Problem.PAUSED
                                "storage" -> Problem.STORAGE
                                "full" -> Problem.FULL
                                "replaced" -> Problem.CHANGED
                                "conflict", "deleted", "pending" -> Problem.CONFLICT
                                "interrupted" -> Problem.OFFLINE
                                else -> Problem.UPDATE
                            }
                            is IllegalArgumentException -> Problem.UPDATE
                            else -> Problem.STORAGE
                        }
                        if (problem in setOf(Problem.OFFLINE, Problem.PAUSED, Problem.APPROVAL))
                            schedule(5_000L shl errors++.coerceAtMost(4))
                    })
                }
                status?.invoke()
            }
        }
    }

    fun cancelPreview() {
        generation++
        reviewedPeer = null
        review = null
        if (staged && !closed && state.workspace == null) {
            staged = false
            discardPreview()
        }
    }

    private fun discardPreview() {
        worker.execute {
            if (state.workspace == null) {
                try { workspace.clearPreview() } catch (_: Exception) { /* Retry before preview. */ }
            }
        }
    }

    fun preview() {
        val peer = view.peer ?: return
        if (!panel || !active || busy || !available || issue == Problem.LEGACY || paired && paused) return
        val local = state.favorites
        val existing = paired
        val saveFirst = checkpoint
        staged = !existing
        review = null
        run({
            if (saveFirst && !persist(PREFIX + peer)) throw WorkspaceFailure("storage")
            workspace.review(peer, local, existing)
        }, ++generation) { ready ->
            if (peer == view.peer && local == state.favorites) {
                review = ready
                reviewedPeer = peer
            } else problem = Problem.REVIEW
        }
    }

    fun confirm() {
        val approved = review ?: return
        if (busy || !active || !available || reviewedPeer != view.peer || approved.local != state.favorites) return
        if (!paired) {
            if (state.workspace != null) return
            staged = false
            state.install(PREFIX + reviewedPeer, null, null)
            state.paused = false
            checkpoint = true
        }
        review = null
        reviewedPeer = null
        connection()
        sync(approved)
    }

    fun refresh() {
        if (!active || busy || paused || !paired || !available || review != null) return
        if (!loaded && !checkpoint) load() else sync(null)
    }

    private fun sync(approval: DirectWorkspace.Review?) {
        val peer = owner ?: return
        val local = state.favorites
        val token = state.delivery
        val saveFirst = checkpoint
        changed = false
        run({
            if (saveFirst && !persist(PREFIX + peer)) throw WorkspaceFailure("storage")
            workspace.sync(peer, local, token, approval)
        }, onError = { err ->
            if (approval == null && err is WorkspaceFailure && err.reason in setOf("conflict", "deleted")) {
                workspace.offline(peer)
            } else null
        }) { result ->
            checkpoint = false
            loaded = true
            val delivered = result.delivery != token && result.stars != null
            if (delivered) {
                // Merge edits made during the transfer. Persist the delivery id
                // atomically with the stars, before clearing their old base.
                state.install(PREFIX + peer, local, result.stars, result.delivery)
                checkpoint = true
            }
            if (!display(result) && delivered) listener?.invoke()
            lastSync = System.currentTimeMillis()
            schedule(if (changed) 1_000L else 30_000L)
        }
    }

    /** Queue behind a running exchange. Do not mutate a different list when
     * search or a confirmation dialog outlives its original selection. */
    fun editList(edit: ListChange, failed: (Problem) -> Unit) {
        editLocal(failed = failed) { namedLists.change(edit) }
    }

    /** Stage one version-bound interval favorite toggle offline or online. */
    fun editIntervals(edit: IntervalChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { timeframes.change(edit) }
    }

    /** Stage one version-bound synced layout change offline or online. */
    fun editLayout(change: LayoutChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { layouts.apply(change) }
    }

    /** Stage one version-bound drawing/annotation change offline or online. */
    fun editDrawing(change: DrawingChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { artwork.apply(change) }
    }

    /** Stage one content-addressed PNG/JPEG drawing image asset offline or online. */
    fun addDrawingPicture(bytes: ByteArray, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { artwork.addPicture(bytes) }
    }

    /** Stage one version-bound chart/drawing template or theme change offline or online. */
    fun editTemplate(change: TemplateChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { templates.apply(change) }
    }

    /** Stage one version-bound shared preference change (appTheme or defaultTemplate). */
    fun editPreference(change: PreferenceChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { settings.apply(change) }
    }

    /** Stage one version-bound drawing tool favorite toggle offline or online. */
    fun editToolFavorite(edit: ToolFavoriteChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { favorites.changeTool(edit) }
    }

    /** Stage one version-bound indicator favorite toggle offline or online. */
    fun editIndicatorFavorite(edit: IndicatorFavoriteChange, done: () -> Unit = {}, failed: (Problem) -> Unit) {
        editLocal(done, failed) { favorites.changeIndicator(edit) }
    }

    /** Recover from an edit/delete conflict by discarding only stale drafts whose
     * remote record changed or was deleted, keeping all other offline edits intact. */
    fun discardConflicts(done: () -> Unit = {}, failed: (Problem) -> Unit = {}) {
        editLocal(done, failed) { discardConflicts() }
    }

    /** Read only the drawings and images for one chart on the workspace worker. */
    fun loadDrawings(
        market: String,
        layout: String? = null,
        chart: String? = null,
        ready: (WorkspaceArtwork.ChartArtwork) -> Unit
    ) {
        val peer = owner
        if (closed || peer == null || review != null || problem == Problem.REVIEW ||
            view.peer?.let { it != peer } == true) {
            ready(WorkspaceArtwork.ChartArtwork(market, layout, chart, emptyList(), emptyMap()))
            return
        }
        worker.execute {
            val loaded = runCatching { workspace.drawings(peer, market, layout, chart) }.getOrNull()
                ?: WorkspaceArtwork.ChartArtwork(market, layout, chart, emptyList(), emptyMap())
            main.post {
                if (!closed) ready(loaded)
            }
        }
    }

    private fun editLocal(done: () -> Unit = {}, failed: (Problem) -> Unit, change: DirectWorkspace.() -> Unit) {
        val peer = owner
        if (closed || peer == null || review != null || problem == Problem.REVIEW ||
            view.peer?.let { it != peer } == true) {
            failed(Problem.REVIEW)
            done()
            return
        }
        worker.execute {
            val outcome = try {
                Result.success(workspace.edit(peer, change))
            } catch (e: Exception) {
                Result.failure(e)
            }
            val problemKind = outcome.exceptionOrNull()?.let { error ->
                when {
                    error is WorkspaceFailure && error.reason == "full" -> Problem.FULL
                    error is WorkspaceFailure && error.reason == "review" -> Problem.REVIEW
                    error is WorkspaceFailure || error is IllegalArgumentException -> Problem.CONFLICT
                    else -> Problem.STORAGE
                }
            }
            // If sync() previously failed mid-exchange after fetch() committed a newer
            // tag to SQLite, refresh cached UI state so subsequent offline edits succeed.
            val refreshed = if (problemKind == Problem.CONFLICT) {
                runCatching { workspace.offline(peer) }.getOrNull()
            } else null
            main.post {
                if (closed) return@post
                outcome.fold({ data ->
                    display(data)
                    changed = true
                    if (!busy) schedule(1_000)
                }, {
                    if (refreshed != null) display(refreshed)
                    failed(requireNotNull(problemKind))
                })
                done()
            }
        }
    }

    fun setPaused(value: Boolean) {
        if (!paired || busy) return
        state.paused = value
        cancelPreview()
        connection()
        if (value) main.removeCallbacks(later) else schedule(0)
        status?.invoke()
    }

    private companion object {
        const val PREFIX = "pc1:"
    }
}
