package com.sublogik.localcharts.link.tailnet

import android.content.Context
import android.os.Handler
import android.os.Looper
import android.os.StrictMode
import com.sublogik.localcharts.link.Address
import com.sublogik.localcharts.link.Fault
import com.sublogik.localcharts.link.NetWatch
import com.sublogik.localcharts.link.Raw
import com.sublogik.localcharts.link.RouteFault
import com.sublogik.localcharts.link.SealedFile
import com.sublogik.localcharts.link.Tailnet
import java.io.File
import java.io.IOException
import java.security.SecureRandom
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.TimeUnit

/** The user's own Tailscale inside the app. Off until they sign in, and gone with everything it kept when
 * they sign out. It runs only while the PC may have to be reached through it, or the user signs in. */
internal class TailnetNode(context: Context, private val network: NetWatch, private val control: String = "") : Tailnet {
    enum class State {
        /** This phone has no library for it. */
        ABSENT,
        OFF,
        /** Signed in, and not needed now. */
        RESTING,
        STARTING,
        /** Tailscale's page is waiting for the user. */
        SIGNING_IN,
        /** An admin of the tailnet has to let the phone in. */
        APPROVAL, READY,
        EXPIRED,
        /** Signed in, and nothing heard of Tailscale for a while. */
        SILENT,
        /** Signed in. It has ended the app twice while it started, so it waits for the user. */
        PAUSED,
        /** The keys cannot be read or deleted now. */
        LOCKED,
        /** Signing out. */
        LEAVING,
        /** Signed out here, and Tailscale could not be told. */
        LEFT
    }

    /** Both on the main thread. */
    var watcher: (State) -> Unit = {}
    /** A page of Tailscale's to open in the browser. */
    var browse: (String) -> Unit = {}
    /** When it becomes ready or stops being so. Off the main thread. */
    var ready: (Boolean) -> Unit = {}

    private val dir = File(context.noBackupFilesDir, "link")
    private val folder = File(dir, "tailnet")
    private val key = SealedFile(File(dir, "tailnet.key"), "lc.tailnet.v1")
    /** One byte for each start that has not come to an end: the library may take the app down with it. */
    private val starting = File(dir, "tailnet.starting")
    /** The user signed out. What is left of the sign-in when the app starts again is deleted then. */
    private val leaving = File(dir, "tailnet.leaving")
    private val signed = File(dir, "tailnet.signed")
    private val main = Handler(Looper.getMainLooper())
    private val work = Executors.newSingleThreadScheduledExecutor { Thread(it, "tailnet").apply { isDaemon = true } }

    private val events = TailnetEvents(::run, ::heard)
    private val running get() = events.running
    @Volatile private var awake = false
    @Volatile private var state = State.OFF
    /** The user pressed Sign in and is not back yet. */
    @Volatile private var asked = false
    @Volatile private var held = false
    @Volatile private var paused = false
    @Volatile private var going = false
    private var needed = false
    private var stopping: java.util.concurrent.Future<*>? = null
    private var slow: java.util.concurrent.Future<*>? = null

    val current: State get() = state
    override val usable: Boolean get() = held && !asked && !paused && !going && state != State.EXPIRED &&
        state != State.LOCKED && state != State.APPROVAL && state != State.ABSENT

    init {
        run {
            val saved = restore(dir, ::wipe)
            paused = saved == State.PAUSED
            held = saved == State.RESTING || paused
            set(saved)
        }
    }

    private fun run(work: () -> Unit) {
        try { this.work.execute(work) } catch (_: RejectedExecutionException) {}
    }

    private fun set(next: State) {
        if (state == next || going && next != State.LEAVING) return
        val was = state == State.READY
        state = next
        main.post { watcher(next) }
        if (was != (next == State.READY)) ready(next == State.READY)
    }

    /** Whether the PC may have to be reached through the tailnet now. */
    fun need(on: Boolean) = run {
        needed = on
        if (on) {
            stopping?.cancel(false)
            if (held && !running && !paused) launch()
        } else if (!asked) sleep() else if (!awake) stopIn(SIGN_IN)
    }

    /** The app is shown. */
    fun resume() = run {
        awake = true
        if (asked) stopping?.cancel(false)
    }

    /** The app is hidden. A sign-in in the browser takes longer than a glance elsewhere. */
    fun rest() = run {
        awake = false
        if (asked) stopIn(SIGN_IN)
    }

    private fun stopIn(ms: Long) {
        stopping?.cancel(false)
        stopping = work.schedule(::sleep, ms, TimeUnit.MILLISECONDS)
    }

    private fun sleep() {
        if (needed || !running || asked && awake) return
        halt()
        if (asked) {
            asked = false
            if (!signed.isFile) return set(if (wipe()) State.OFF else State.LOCKED)
        }
        // Those two are still so.
        if (state != State.EXPIRED && state != State.APPROVAL) set(State.RESTING)
    }

    private fun halt() {
        if (!running) return
        network.tailnet(null)
        Native.stop()
        events.stop()
        slow?.cancel(false)
        stopping?.cancel(false)
    }

    /** The sign-in has come to an end. Usually a PC is added next. */
    private fun arrived() {
        asked = false
        try { signed.createNewFile() } catch (_: IOException) {}
        stopping?.cancel(false)
        if (!needed) stopIn(REST)
    }

    fun signIn() = run {
        if (leaving.exists() && !wipe()) return@run set(State.LOCKED)
        asked = true
        paused = false
        starting.delete()
        if (!Native.present) {
            asked = false
            return@run set(State.ABSENT)
        }
        set(State.STARTING)
        if (!running) launch() else if (Native.login() != 0) {
            // It may have ended by itself.
            halt()
            launch()
        }
    }

    private fun launch() {
        if (!Native.present) return set(State.ABSENT)
        val secret = try {
            key.read() ?: ByteArray(32).also {
                SecureRandom().nextBytes(it)
                key.write(it)
            }
        } catch (_: IOException) {
            asked = false
            return set(State.LOCKED)
        }
        held = true
        set(State.STARTING)
        val result = try {
            starting.appendBytes(byteArrayOf(1))
            network.tailnet { now, changed ->
                Native.setNetwork(now.list, now.main, now.gateway)
                if (changed) Native.dropStreams()
            }
            Native.start(control, folder.path, HOST, secret)
        } catch (_: IOException) { FAILED } finally { secret.fill(0) }
        starting.delete()
        if (result != 0) {
            network.tailnet(null)
            asked = false
            return set(if (result == UNREADABLE) State.LOCKED else State.SILENT)
        }
        slow()
        events.start(Native::nextEvent)
    }

    private fun slow() {
        slow?.cancel(false)
        slow = work.schedule({ if (state == State.STARTING) set(State.SILENT) }, PATIENCE, TimeUnit.MILLISECONDS)
    }

    private fun heard(event: String) {
        val value = event.substringAfter(' ')
        if (event.startsWith("login ")) {
            if (asked && page(value)) {
                set(State.SIGNING_IN)
                main.post(events.whileRunning { if (asked && !going) browse(value) })
            }
            return
        }
        when (value.toIntOrNull()) {
            RUNNING -> {
                if (asked) arrived()
                slow?.cancel(false)
                set(State.READY)
            }
            NEEDS_APPROVAL -> {
                if (asked) arrived()
                set(State.APPROVAL)
            }
            // Said for a moment at every start too, before the saved sign-in is used.
            NEEDS_LOGIN -> if (!asked) work.schedule(events.whileRunning {
                if (!asked && state != State.READY && state != State.APPROVAL && last == NEEDS_LOGIN) {
                    set(State.EXPIRED)
                }
            }, 1, TimeUnit.SECONDS)
            STARTING -> if (state != State.SIGNING_IN || !asked) {
                set(State.STARTING)
                slow()
            }
        }
        last = value.toIntOrNull() ?: last
        if (last == NEEDS_LOGIN && state == State.READY) set(State.EXPIRED)
    }

    private var last = 0

    /** Only pages of Tailscale's own. The lab's server is let through in a debug build alone. */
    private fun page(url: String): Boolean {
        if (control.isNotEmpty() && url.startsWith(control)) return true
        val uri = try { java.net.URI(url) } catch (_: java.net.URISyntaxException) { return false }
        return allowed(uri)
    }

    /** Signs out at Tailscale, if it can be told, and forgets everything in any case. */
    fun signOut(done: () -> Unit = {}) {
        // In this order: a sign-out that ends right now has let go of `held` before `going`.
        if (!going && held) {
            // Before anything that can take a while: the app may be closed at any moment from here on.
            val before = StrictMode.allowThreadDiskWrites()
            try { leaving.createNewFile() } catch (_: IOException) {} finally { StrictMode.setThreadPolicy(before) }
            going = true
            run { set(State.LEAVING) }
        }
        run {
            // Pressed twice, or never signed in: what was said about the first stays.
            if (!running && !File(dir, "tailnet.key").exists() && !folder.exists()) {
                leaving.delete()
                going = false
                main.post(done)
                return@run
            }
            // The key first. The node goes on with what it has in memory, and nothing on the storage can be read.
            try { key.wipe() } catch (_: IOException) {}
            val told = !signed.exists() || (running && Native.logout() == 0)
            halt()
            asked = false
            val gone = wipe()
            going = false
            set(if (!gone) State.LOCKED else if (told) State.OFF else State.LEFT)
            main.post(done)
        }
    }

    /** False when something of the sign-in is still there. It is then tried again at the next start. */
    private fun wipe(): Boolean {
        held = false
        paused = false
        try { key.wipe() } catch (_: IOException) {}
        folder.deleteRecursively()
        starting.delete()
        signed.delete()
        return !folder.exists() && !File(dir, "tailnet.key").exists() && !signed.exists() &&
            !starting.exists() && (!leaving.exists() || leaving.delete())
    }

    override fun open(address: Address, port: Int, ms: Int): Raw {
        if (!usable || !Native.present) throw RouteFault(Fault.NO_TAILNET)
        val until = android.os.SystemClock.elapsedRealtime() + PATIENCE
        while (!running) {
            if (!usable || android.os.SystemClock.elapsedRealtime() > until) throw RouteFault(Fault.NO_TAILNET)
            Thread.sleep(50)
        }
        val id = Native.open(address.text, port, ms)
        if (id > 0) return TailnetStream(id)
        throw RouteFault(when (id.toInt()) {
            -2 -> Fault.REFUSED
            -4 -> Fault.ANOTHER_TAILNET
            -5 -> Fault.OFFLINE
            -6 -> Fault.NO_TAILNET
            else -> Fault.SILENT
        })
    }

    fun close() {
        run { halt() }
        work.shutdown()
    }

    internal companion object {
        const val HOST = "local-charts-phone"
        const val REST = 60_000L
        const val SIGN_IN = 600_000L
        const val PATIENCE = 15_000L
        const val TRIES = 2
        private const val FAILED = -1
        private const val UNREADABLE = -7
        // ipn.State of Tailscale.
        private const val NEEDS_LOGIN = 2
        private const val NEEDS_APPROVAL = 3
        private const val STARTING = 5
        private const val RUNNING = 6

        /** The key is created before the browser opens. Only arrived() records a completed sign-in. */
        fun restore(dir: File, wipe: () -> Boolean): State {
            if (File(dir, "tailnet.leaving").exists()) return if (wipe()) State.LEFT else State.LOCKED
            val key = File(dir, "tailnet.key")
            val signed = File(dir, "tailnet.signed")
            if (!key.exists() && !signed.exists()) return State.OFF
            if (!key.isFile || !signed.isFile) return if (wipe()) State.OFF else State.LOCKED
            return if (File(dir, "tailnet.starting").length() >= TRIES) State.PAUSED else State.RESTING
        }

        fun allowed(page: java.net.URI): Boolean {
            val host = page.host?.lowercase(java.util.Locale.ROOT) ?: return false
            return page.scheme == "https" && page.userInfo == null && page.port == -1 &&
                (host == "tailscale.com" || host.endsWith(".tailscale.com"))
        }
    }
}

/** Native.nextEvent reads from whichever node is current. Keep a reader and its queued work
 * with the node that started it, even across a quick stop and restart. */
internal class TailnetEvents(private val post: (() -> Unit) -> Unit, private val heard: (String) -> Unit) {
    @Volatile private var reader: Thread? = null
    val running get() = reader != null

    fun whileRunning(work: () -> Unit): () -> Unit {
        val owner = reader
        return { if (owner != null && reader === owner) work() }
    }

    fun start(next: () -> String) {
        val thread = Thread({
            while (running) {
                val event = next()
                if (event.isEmpty()) break
                post(whileRunning { heard(event) })
            }
        }, "tailnet-events").apply { isDaemon = true }
        reader = thread
        thread.start()
    }

    /** On the node worker, after Native.stop has unblocked nextEvent. */
    fun stop() {
        val old = reader
        reader = null
        old?.join()
    }
}
