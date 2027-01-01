package com.sublogik.localcharts.link

import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Series
import org.json.JSONException
import java.io.IOException
import java.security.SecureRandom

internal enum class Phase { LOADING, UNPAIRED, ASLEEP, NO_NETWORK, DIALING, OPEN, WAITING, REFUSED, UPDATE, LOCKED }

/** A phone being added to a PC. */
internal class Pairing(
    val check: String, /** By [Loop.elapsed]. */ val until: Long, val result: Result? = null,
    /** The request is on its way to the PC. The number is shown only from then on: somebody who photographed the
     * code and sees the number earlier can look for a key with the same one, and be first with it. */
    val sent: Boolean = false
) {
    enum class Result { DONE, DEAD, NOT_ALLOWED, EXPIRED, UNREACHABLE, OTHER, UNSAVED }
}

/** What the screens show of the link. */
internal class LinkView(
    val phase: Phase = Phase.LOADING, /** Also while the phone cannot read what it has. */ val paired: Boolean = false, val trouble: Say? = null,
    /** The way that is in use. */
    val tailscale: Boolean = false, val pairing: Pairing? = null,
    /** Tailscale is signed in to an account that does not have the PC. */
    val otherAccount: Boolean = false,
    /** Public identity for binding an approved workspace. Never a pairing key. */
    val peer: String? = null,
    val workspaceAvailable: Boolean = false,
    /** True while verifying the pinned PC identity or waiting for its greeting / approval. */
    val verifying: Boolean = false,
    /** True when every reachable route presented a different certificate than the paired PC. */
    val identityMismatch: Boolean = false,
    val hasLocalRoute: Boolean = false,
    val hasRemoteRoute: Boolean = false
)

/** The connection to the user's PC and every IBKR chart that comes through it.
 *
 * Everything here runs on [loop], one thread. Nothing else decides when to connect, wait or give up:
 * screens say what they show and are told how it stands. docs/phone-link-protocol.md is the contract. */
internal class PcLink(
    private val loop: Loop, private val dialler: Dialler, private val safe: Safe, private val shelf: Shelf,
    /** Runs what blocks on storage, one after another. */
    private val disk: (() -> Unit) -> Unit,
    /** Runs what the screens are told. */
    private val ui: (() -> Unit) -> Unit,
    private val app: String, private val name: () -> String,
    private val jitter: () -> Double = { Math.random() }
) {
    var watcher: (LinkView) -> Unit = {}
    var sink: (QuoteState) -> Unit = {}
    /** What the PC calls a market, by its symbol. On the loop, before the chart is drawn. */
    var told: (String, About) -> Unit = { _, _ -> }
    /** Whether the PC may have to be reached through the user's tailnet now. On the loop. */
    var tailnetNeeded: (Boolean) -> Unit = {}

    private var phase = Phase.LOADING
    private var loaded = false
    /** A vault read that started before a removal must never bring the PC back. */
    private var vaultVersion = 0L
    private var pc: Pc? = null
    private class Scan(val code: PairingCode, val until: Long)
    private var queuedCode: Scan? = null
    private var begun: Begun? = null
    /** A network change or a new chart can ask for a dial while the key is being saved. */
    private var pairingSaved = false
    private var pairing: Pairing? = null
    private var scannedAt = 0L
    private var pairingTries = 0
    /** Why it last did not work. It stays until the PC has greeted this phone, so the words do not flicker
     * while it is tried again. */
    private var trouble: Say? = null
    /** Set when trying again is pointless until somebody does something. */
    private var stopped: Phase? = null

    private var foreground = false
    private var online = true
    private var holds = 0
    private var tailnet = false
    private var attempt: Dialler.Attempt? = null
    /** Looks for the home network while Tailscale is in use. */
    private var side: Dialler.Attempt? = null
    private var retryTimer: Loop.Later? = null
    private var restTimer: Loop.Later? = null
    private var idleTimer: Loop.Later? = null
    private var quietTimer: Loop.Later? = null
    private var steadyTimer: Loop.Later? = null
    private var probeTimer: Loop.Later? = null
    private var pairingTimer: Loop.Later? = null
    private var tries = 0
    private var refusals = 0
    /** Addresses that did not lead to the PC on this network. They come last. */
    private val strangers = mutableSetOf<Address>()
    /** A departing listener loses priority for one dial. It may just be restarting after sleep. */
    private var left: Address? = null
    /** The LAN addresses already tried first or announced on this connection, excluding cached ones. */
    private var offeredHome = emptySet<Address>()

    private var socket: LinkSocket? = null
    private var route: Address? = null
    private var greeted = false
    private var workspaceVersion = 0
    // The PC allows a burst of twelve and two requests per second per paired
    // phone, across reconnects. Reserve half the burst for network jitter and
    // a restarted app. Only defer the workspace request, never chart traffic.
    private var workspaceNext = -2_500L
    private var cancelWorkspaceWait: (() -> Unit)? = null

    private fun peer() = pc?.let { java.util.Base64.getUrlEncoder().withoutPadding().encodeToString(it.pin) }

    /** Check identity and capability on the same loop as pairing and socket
     * replacement. A queued edit for one desktop must never go to another. */
    fun exchange(expectedPeer: String, request: ByteArray): java.util.concurrent.CompletableFuture<java.io.InputStream> {
        val answer = java.util.concurrent.CompletableFuture<java.io.InputStream>()
        fun send() {
            if (answer.isDone) return
            try {
                val line = socket
                if (line == null || !greeted || silent || begun != null || workspaceVersion != 2 ||
                    expectedPeer != peer()) throw IOException("No matching workspace connection")
                if (cancelWorkspaceWait != null) throw IOException("Workspace busy")
                val now = loop.elapsed
                val due = maxOf(workspaceNext, now - 2_500L)
                if (due > now) {
                    val wait = loop.after(due - now) {
                        cancelWorkspaceWait = null
                        send()
                    }
                    cancelWorkspaceWait = {
                        wait.cancel()
                        answer.completeExceptionally(IOException("Workspace disconnected"))
                    }
                    return
                }
                workspaceNext = due + 500L
                val reply = line.workspace(request)
                if (!answer.complete(reply)) reply.close()
            } catch (failed: IOException) {
                answer.completeExceptionally(failed)
            }
        }
        loop.post(::send)
        return answer
    }
    private var heardAt = 0L
    private var heardWall = 0L
    /** The PC has not been heard for too long or the network was lost. Only an answer to a new
     * probe proves the connection is back. Messages can have waited in a sleeping phone. */
    private var silent = false
    /** What to add to the PC's time to get this phone's. */
    private var offset = 0L
    private var stranger = false
    private var mismatch = false
    private var gateway = Gateway.UNKNOWN
    private var highest = 0
    private var ids = 0
    private var probe = 0

    private val outbox = ArrayDeque<String>()
    private var tokens = BURST.toDouble()
    private var filledAt = 0L
    private var outTimer: Loop.Later? = null

    private val charts = linkedMapOf<String, Chart>()
    private var wanted: List<Series> = emptyList()
    /** What is shown are rows of a list. There can be more of them than the PC gives one phone, so they take turns. */
    private var small = false
    private var turnTimer: Loop.Later? = null
    private var turnedAt = 0L
    private val allowance = NewCharts(loop.elapsed)
    private var shownAt = Long.MIN_VALUE / 2
    private var settleTimer: Loop.Later? = null
    private val recent = object : LinkedHashMap<String, Pair<Book, Long>>(16, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Pair<Book, Long>>?) = size > 24
    }
    private var search: Search? = null
    private var failedSearch: String? = null
    private val untold = mutableMapOf<String, QuoteState>()
    private val latest = java.util.concurrent.atomic.AtomicReference<LinkView>()

    private class Search(val id: Int, val text: String, val done: (List<Found>?, Note?) -> Unit, var timer: Loop.Later? = null)

    private inner class Chart(val series: Series) {
        var sub = 0
        /** When it was last asked for, and when it was last let go of so that another row could have its turn. */
        var askedAt = 0L
        var restedAt = 0L
        var book: Book? = null
        /** When the candles were last known to be the newest, by this phone's clock. */
        var savedAt = 0L
        /** The PC has said on this connection what there is. */
        var fresh = false
        var restarting = false
        var mended = false
        var feed: FromPc.Feed? = null
        var ready = false
        var wantsPage = false
        var page = 0
        /** The time of the first candle when the page was asked for. */
        var pageBefore = 0L
        var pageTries = 0
        var pageAfter = 0L
        var pageTimer: Loop.Later? = null
        var pageError: Quotes.Failure? = null
        var written: Book? = null
        var writtenAs = 0L
        var writtenAt = loop.elapsed
        var sent: QuoteState? = null
    }

    // ---- what the app says -------------------------------------------------------------------------

    fun start() = loop.post { reload() }

    /** Whether the app is on the screen. With [now] it does not come back in a moment: the screen is off. A timer
     * would then wait for as long as the phone sleeps. */
    fun foreground(shown: Boolean, now: Boolean = false) = loop.post {
        if (foreground == shown && !now) return@post
        foreground = shown
        restTimer?.cancel()
        if (!shown) {
            // Only an open link or a request already waiting for approval gets the grace period.
            val approving = begun != null && attempt != null && pairing?.sent == true
            if (now || socket == null && !approving) return@post rest()
            cancelHome()
            restTimer = loop.after(REST) { rest() }
            return@post
        }
        if (phase == Phase.LOCKED) return@post reload()
        // The PC may have been updated in the meantime.
        if (stopped == Phase.UPDATE) stopped = null
        if (socket == null) forgive()
        if (!aged()) {
            check()
            home()
        }
    }

    fun network(up: Boolean, changed: Boolean) = loop.post {
        val was = online
        online = up
        if (!changed && was == up) return@post
        strangers.clear()
        mismatch = false
        if (!up) {
            // What is open may outlive a moment without a network. It is asked once there is one again.
            cancelHome()
            if (socket == null) {
                attempt?.cancel()
                attempt = null
                retryTimer?.cancel()
                retryTimer = null
                step()
            }
            return@post tell()
        }
        forgive()
        if (aged()) return@post
        if (socket != null) {
            if (!was) {
                // Reuse a surviving socket. Keep the saved chart visible until this network
                // answers, even when the outage was shorter than the silence timer.
                silent = true
                tell()
            }
            check()
            home()
        } else {
            attempt?.cancel()
            attempt = null
            step(hurry = true)
        }
    }

    /** A screen that shows the link or searches through it wants it open. */
    fun hold(on: Boolean) = loop.post {
        holds = (holds + if (on) 1 else -1).coerceAtLeast(0)
        need()
    }

    /** The user asks for another try. */
    fun retry() = loop.post(::again)

    private fun again() {
        stopped = null
        refusals = 0
        mismatch = false
        if (phase == Phase.LOCKED) return reload()
        val held = pairing
        if (begun != null && held?.result == Pairing.Result.UNREACHABLE) {
            pairing = Pairing(held.check, held.until)
            pairingTries = 0
        }
        forgive()
        if (socket != null) check() else step(hurry = true)
    }

    /** Tailscale became ready, or stopped being so. */
    fun tailnetChanged(ready: Boolean) = loop.post {
        if (!ready || socket != null || phase != Phase.WAITING) return@post
        forgive()
        step()
    }

    fun pair(code: PairingCode) = loop.post {
        // A scan can arrive before we know whether this PC already has a key.
        val scan = Scan(code, loop.elapsed + PATIENCE)
        if (phase == Phase.LOADING) queuedCode = scan else pairNow(scan, begun)
    }

    private fun pairNow(scan: Scan, previous: Begun?) {
        // What cannot be read any more is replaced.
        loaded = true
        val code = scan.code
        // The PC may be waiting for approval or have answered already. A different key
        // for the same request would make this phone contest its own code.
        val pending = previous?.takeIf { it.pc.pin.contentEquals(code.pin) }
        val old = pc?.takeIf { it.pin.contentEquals(code.pin) } ?: pending?.pc
        val key = old?.key ?: ByteArray(32).also(SecureRandom()::nextBytes)
        val now = loop.wall
        val next = Pc(key, code.pin, code.port, code.addresses.map { Route(it, now) })
        var left = scan.until - loop.elapsed
        if (pending?.secret == code.secret) {
            val remaining = if (pending === begun) pairing!!.until - loop.elapsed else pending.until - now
            left = minOf(left, remaining)
        }
        begin(Begun(next, code.secret, now + left), saved = false)
        step()
        val held = Held(pc, begun ?: return)
        // Kept before it is used. If the answer is lost the PC may know this key already.
        disk {
            val kept = attempt { safe.save(held) }
            loop.post {
                if (begun !== held.begun) return@post
                pairingSaved = kept
                if (kept) step(hurry = true) else end(Pairing.Result.UNSAVED)
            }
        }
        tell()
    }

    private fun begin(next: Begun, saved: Boolean) {
        hangUp()
        reach(false)
        begun = next
        pairingSaved = saved
        stopped = null
        trouble = null
        mismatch = false
        pairingTries = 0
        forgive()
        val left = (next.until - loop.wall).coerceIn(0, PATIENCE)
        scannedAt = loop.elapsed - (PATIENCE - left)
        pairing = Pairing(PairingCode.check(next.pc.key, next.pc.pin), loop.elapsed + left)
        pairingTimer?.cancel()
        pairingTimer = loop.after(left) { if (begun === next) end(Pairing.Result.EXPIRED) }
    }

    fun cancelPairing() = loop.post {
        queuedCode = null
        pairing = null
        if (begun != null) forgetBegun()
        step()
        tell()
    }

    private fun forgetBegun() {
        begun = null
        forgive()
        pairingTimer?.cancel()
        attempt?.cancel()
        attempt = null
        keep()
    }

    private fun end(result: Pairing.Result) {
        val held = pairing ?: return
        pairing = Pairing(held.check, held.until, result, held.sent)
        if (result != Pairing.Result.UNREACHABLE) forgetBegun()
        step()
        tell()
    }

    /** Forgets the PC and everything that came from it. [done] with false when its key could not be deleted:
     * the PC is then still there. */
    fun remove(done: (Boolean) -> Unit) = loop.post {
        val version = ++vaultVersion
        hangUp()
        forgive()
        pairingTimer?.cancel()
        pc = null
        queuedCode = null
        begun = null
        pairing = null
        stopped = null
        trouble = null
        refusals = 0
        strangers.clear()
        stranger = false
        mismatch = false
        left = null
        recent.clear()
        failedSearch = null
        synchronized(untold) { untold.clear() }
        // A read already on its way belongs to the old Chart. Start each visible series empty.
        charts.replaceAll { _, old ->
            old.pageTimer?.cancel()
            Chart(old.series).apply { ready = true }
        }
        phase = Phase.LOADING
        // Nothing is dialled or said to be gone before it is.
        loaded = false
        reach(false)
        tell()
        disk {
            val gone = attempt { safe.wipe() }
            shelf.wipe()
            loop.post {
                if (version == vaultVersion) reload()
                ui { done(gone) }
            }
        }
    }

    fun close() = loop.post {
        vaultVersion++
        queuedCode = null
        foreground = false
        rest()
        listOf(restTimer, settleTimer, turnTimer, pairingTimer, outTimer).forEach { it?.cancel() }
    }

    /** The charts on screen, all of them, in the order they are shown. With [small] they are rows of a list. */
    fun display(series: List<Series>, force: Boolean = false, small: Boolean = false) = loop.post {
        wanted = series
        this.small = small
        settleTimer?.cancel()
        settleTimer = null
        aged()
        // A phone that was removed has to be added again. Everything else may have passed.
        if (force && (stopped == Phase.UPDATE || phase == Phase.LOCKED)) again()
        // Paging fast through layouts would use up the new charts the PC allows. The saved candles
        // are drawn at once either way.
        val settle = if (small) SETTLE_ROWS else SETTLE
        val quick = loop.elapsed - shownAt < settle * 2
        if (series.isNotEmpty() || !small) shownAt = loop.elapsed
        show(force)
        if (quick) settleTimer = loop.after(settle) { settleTimer = null; subscribe() } else subscribe()
        need()
    }

    fun older(series: Series) = loop.post {
        val chart = charts[series.key] ?: return@post
        chart.wantsPage = true
        chart.pageTries = 0
        page(chart)
    }

    /** One search at a time. [done] gets the hits, or why there are none; a search that was replaced is not
     * answered. */
    fun search(text: String, done: (List<Found>?, Note?) -> Unit) = loop.post {
        search?.timer?.cancel()
        // The screen resubmits the failed text for Try again. Typing a different query must
        // not reset the PC's backoff or keep asking for a locked key.
        val query = text.trim()
        val retry = failedSearch == query
        failedSearch = null
        val next = Search(++ids, query, done)
        search = next
        aged()
        // The PC accepts at most 64 Unicode characters (wire/phone.rs). A long paste can
        // otherwise exceed the message limit and close the charts' connection on every retry.
        if (query.codePointCount(0, query.length) !in 1..64 || query.any { it.isISOControl() }) {
            return@post answer(next, emptyList(), null)
        }
        if (retry && begun == null && !greeted) {
            when (phase) {
                Phase.WAITING, Phase.LOCKED, Phase.UPDATE -> {
                    trouble = null
                    again()
                    return@post
                }
                // A timer may have started the reconnect while the error was on screen.
                Phase.DIALING, Phase.OPEN -> trouble = null
                else -> {}
            }
        }
        if (greeted && !silent) ask(next)
        else note(null).takeIf { it.say != Say.CONNECTING }?.let { answer(next, null, it) }
    }

    fun endSearch() = loop.post {
        failedSearch = null
        search?.timer?.cancel()
        search = null
    }

    // ---- when to connect -----------------------------------------------------------------------------

    private fun reload() {
        val version = ++vaultVersion
        phase = Phase.LOADING
        disk {
            val held = try { safe.load() } catch (_: IOException) { null }
            loop.post {
                if (version != vaultVersion) return@post
                loaded = held != null
                phase = if (loaded) Phase.ASLEEP else Phase.LOCKED
                pc = held?.pc
                queuedCode?.let {
                    queuedCode = null
                    return@post pairNow(it, held?.begun)
                }
                if (held == null) return@post tell()
                val going = held.begun
                if (going != null && going.until > loop.wall && going.until - loop.wall <= PATIENCE) begin(going, saved = true)
                else if (going != null) keep()
                step()
                tell()
            }
        }
    }

    private inline fun attempt(work: () -> Unit): Boolean = try { work(); true } catch (_: IOException) { false }

    private fun keep() {
        val held = Held(pc, begun)
        disk { attempt { safe.save(held) } }
    }

    private val needed get() = begun != null || holds > 0 || wanted.isNotEmpty()

    private fun reach(next: Boolean) {
        if (next == tailnet) return
        tailnet = next
        tailnetNeeded(next)
    }

    private fun need() {
        idleTimer?.cancel()
        idleTimer = null
        if (needed) step() else idleTimer = loop.after(IDLE) {
            hangUp()
            step()
            tell()
        }
    }

    /** The waits so far no longer say anything about the next try. */
    private fun forgive() {
        tries = 0
        retryTimer?.cancel()
        retryTimer = null
        if (phase == Phase.WAITING && socket == null) trouble = null
    }

    private fun rest() {
        hangUp()
        retryTimer?.cancel()
        retryTimer = null
        step()
        tell()
    }

    /** Brings the phase to what the rest says, and dials if that is what is missing. */
    private fun step(hurry: Boolean = false) {
        if (!loaded) return
        // Timers pause during sleep. Check the original deadline on every way back to a dial,
        // including a manual retry after the PC was unreachable.
        val pending = pairing
        if (begun != null && pending != null && loop.elapsed >= pending.until) return end(Pairing.Result.EXPIRED)
        val target = begun?.pc ?: pc
        val unreachable = begun != null && pending?.result != null
        val next = when {
            target == null -> Phase.UNPAIRED
            begun == null && stopped != null -> stopped!!
            socket != null -> Phase.OPEN
            !needed || unreachable || !foreground && attempt == null -> Phase.ASLEEP
            !online -> Phase.NO_NETWORK
            retryTimer != null -> Phase.WAITING
            else -> Phase.DIALING
        }
        // A direct probe may outlive the old socket, but never a refusal or update stop.
        if (stopped != null) cancelHome()
        val changed = next != phase
        phase = next
        if (next != Phase.DIALING) reach(next == Phase.OPEN && route?.tailscale == true)
        else if (attempt == null && (begun == null || pairingSaved)) dial(target!!, hurry)
        if (changed) tell()
    }

    private fun ordered(target: Pc): List<Address> {
        val newest = target.routes.maxOfOrNull { it.seen } ?: 0
        return target.routes.sortedWith(compareBy<Route> { it.address in strangers || it.address == left }
            .thenBy { it.address != target.last }
            .thenBy { it.seen < newest }
            .thenBy { it.address.tailscale }).map { it.address }
    }

    private fun dial(target: Pc, hurry: Boolean) {
        val going = begun
        val call = Call(ordered(target), target.port, target.pin, target.key, going?.secret,
            going?.let { name() }, hurry) { reach(true) }
        left = null
        offeredHome = call.routes.takeWhile { !it.tailscale }.toSet()
        attempt = dialler.dial(call, {
            val held = pairing
            if (going != null && begun === going && held != null && !held.sent) {
                pairing = Pairing(held.check, held.until, held.result, sent = true)
                tell()
            }
        }) { answer ->
            attempt = null
            when (answer) {
                is Answer.Open -> opened(answer)
                is Answer.Refused -> if (going != null) refusedPairing(answer) else refused()
                is Answer.Failed -> failed(answer.faults, going != null)
            }
        }
    }

    private fun refusedPairing(answer: Answer.Refused) = end(when {
        loop.elapsed - scannedAt >= CODE_LASTS -> Pairing.Result.EXPIRED
        answer.after < 4_000 -> Pairing.Result.DEAD
        else -> Pairing.Result.NOT_ALLOWED
    })

    /** The PC says the same while it is closing, so it is asked twice more before the user is. */
    private fun refused() {
        refusals++
        if (refusals > 2) {
            stopped = Phase.REFUSED
            step()
        } else wait(if (refusals == 1) 3_000 else 10_000, trouble)
    }

    private fun failed(faults: Map<Address, Fault>, pairing: Boolean) {
        for ((address, fault) in faults) if (fault == Fault.OTHER) strangers.add(address)
        stranger = Fault.ANOTHER_TAILNET in faults.values
        if (pairing) {
            pairingTries++
            if (Fault.DROPPED !in faults.values && pairingTries >= 3) {
                return end(if (Fault.OTHER in faults.values && faults.values.all { it == Fault.OTHER || it == Fault.NO_TAILNET })
                    Pairing.Result.OTHER else Pairing.Result.UNREACHABLE)
            }
            return wait(1_500, null)
        }
        val away = faults.filterKeys { it.tailscale }.values
        val near = faults.filterKeys { !it.tailscale }.values
        mismatch = Fault.OTHER in faults.values && faults.values.all { it == Fault.OTHER || it == Fault.NO_TAILNET }
        backOff(when {
            Fault.DROPPED in faults.values || Fault.REFUSED in away -> Say.APP_CLOSED
            Fault.OFFLINE in away -> Say.PC_OFFLINE
            // On a strange network it can be another device at that address that says no.
            Fault.REFUSED in near && Fault.SILENT !in away -> Say.APP_CLOSED
            else -> Say.UNREACHABLE
        })
    }

    private fun backOff(why: Say?) {
        val base = (1_000L shl tries.coerceAtMost(6)).coerceAtMost(LONGEST)
        tries++
        wait((base * (1 + jitter() * .5)).toLong(), why)
    }

    private fun wait(ms: Long, why: Say?) {
        trouble = why
        retryTimer?.cancel()
        retryTimer = if (!foreground) null else loop.after(ms) {
            retryTimer = null
            step()
        }
        step()
        tell()
    }

    // ---- the connection --------------------------------------------------------------------------------

    private fun opened(answer: Answer.Open) {
        val going = begun
        // One connection is enough: the PC ends the older of two. A look for the home network goes on.
        attempt?.cancel()
        attempt = null
        retryTimer?.cancel()
        retryTimer = null
        if (!answer.address.tailscale) cancelHome()
        // The old one is still open only when a better way was found beside it.
        if (socket != null) drop()
        val next = answer.socket
        socket = next
        route = answer.address
        strangers.remove(answer.address)
        val known = (going?.pc ?: pc)!!
        if (going != null || known.last != answer.address) {
            pc = known.with(last = answer.address)
            begun = null
            pairingTimer?.cancel()
            if (going != null) pairing = pairing?.let { Pairing(it.check, it.until, Pairing.Result.DONE, it.sent) }
            keep()
        }
        greeted = false
        silent = false
        refusals = 0
        mismatch = false
        highest = 0
        gateway = Gateway.UNKNOWN
        outbox.clear()
        tokens = BURST.toDouble()
        filledAt = loop.elapsed
        heard()
        next.listen(object : LinkSocket.Listener {
            override fun message(text: String) { if (socket === next) read(text) }
            override fun closed(code: Int?) { if (socket === next) ended(code) }
        })
        // One flight: the PC reads these in order, and nothing in its welcome changes what is asked.
        say(listOf(ToPc.hello(app, workspace = true)) + subscriptions())
        steadyTimer = loop.after(STEADY) { tries = 0 }
        // A pairing may have been the last reason to keep the connection.
        if (going != null && !needed) need()
        step()
        tell()
    }

    /** Lets go of the connection without a word to the charts. */
    private fun drop(code: Int? = null) {
        settle()
        socket?.close(code)
        socket = null
        route = null
        greeted = false
        workspaceVersion = 0
        cancelWorkspaceWait?.invoke()
        cancelWorkspaceWait = null
        listOf(steadyTimer, quietTimer, probeTimer, outTimer).forEach { it?.cancel() }
        outTimer = null
        outbox.clear()
        probe = 0
        for (chart in charts.values) detach(chart)
        search?.timer?.cancel()
    }

    private fun hangUp() {
        idleTimer?.cancel()
        idleTimer = null
        attempt?.cancel()
        attempt = null
        cancelHome()
        if (socket != null) drop(1000)
        for (chart in charts.values) save(chart)
    }

    /** Notes how old each chart is from now on. */
    private fun settle() = charts.values.forEach(::stamp)

    /** Of when the last price is, by this phone's clock. One that the account gets late was old when it came. */
    private fun priced(feed: FromPc.Feed) = feed.last?.let { it + offset - (feed.delay ?: 0) * 1000 }

    /** Notes until when the candles of [chart] are known to be the newest. That the PC was heard says so only while
     * prices reach it. Otherwise it is as long ago as the last one. */
    private fun stamp(chart: Chart) {
        val feed = chart.feed ?: return
        if (!chart.fresh || chart.restarting || silent) return
        // A shut market has no newer ones, but the last quarter of an hour can be missing where they come late.
        val newest = feed.state == FromPc.Feed.State.LIVE ||
            feed.state == FromPc.Feed.State.QUIET && feed.open == false && feed.delay == null
        val at = if (newest) heardWall else priced(feed) ?: return
        chart.savedAt = maxOf(chart.savedAt, at)
    }

    /** The PC no longer sends this chart. */
    private fun detach(chart: Chart) {
        if (chart.fresh) allowance.closed(chart.series.key, loop.elapsed)
        chart.sub = 0
        chart.fresh = false
        chart.restarting = false
        chart.feed = null
        unpage(chart)
    }

    /** The PC answers no page of a chart that starts over or is let go of. */
    private fun unpage(chart: Chart) {
        if (chart.page != 0) chart.wantsPage = true
        chart.page = 0
    }

    private fun ended(code: Int?) {
        val last = route
        drop()
        when (code) {
            4002 -> { stopped = Phase.REFUSED; step(); tell() }
            4005 -> { stopped = Phase.UPDATE; step(); tell() }
            // Another copy of this app has the same key. Coming back at once would only throw that one out.
            4003 -> wait(LONGEST, Say.ELSEWHERE)
            4006 -> backOff(Say.FULL)
            4007 -> {
                step()
                tell()
            }
            4008 -> {
                // The PC left that network. Its other addresses first.
                left = last
                step(hurry = true)
                tell()
            }
            4001 -> backOff(Say.APP_CLOSED)
            else -> backOff(Say.CONNECTING)
        }
    }

    /** A message came that proves that the PC is there. */
    private fun heard() {
        heardAt = loop.elapsed
        heardWall = loop.wall
        watch(QUIET)
    }

    private fun watch(ms: Long) {
        quietTimer?.cancel()
        quietTimer = loop.after(ms) {
            // Two clocks: the timer's can be a little ahead.
            if (!aged() && socket != null) watch((heardAt + (if (silent) GONE else QUIET) - loop.elapsed).coerceAtLeast(20))
        }
    }

    /** Looks at how long the PC has been silent, by a clock that goes on while the phone sleeps. Timers do not, so
     * this is asked before anything is shown or read. True when the connection was given up. */
    private fun aged(): Boolean {
        if (socket == null) return false
        val quiet = loop.elapsed - heardAt
        if (quiet >= GONE) {
            drop()
            forgive()
            step(hurry = true)
            tell()
            return true
        }
        if (quiet >= QUIET && !silent) {
            settle()
            silent = true
            tell()
            ping()
            watch(GONE - quiet)
        }
        return false
    }

    private fun ping() {
        probe = ++ids
        say(listOf(ToPc.ping(probe)))
    }

    /** Asks for a sign of the PC: after a change of network, or a return to the app. */
    private fun check() {
        if (socket == null) return step(hurry = true)
        ping()
        probeTimer?.cancel()
        probeTimer = loop.after(PROBE) {
            if (probe == 0) return@after
            drop()
            forgive()
            step(hurry = true)
            tell()
        }
    }

    private fun cancelHome() {
        side?.cancel()
        side = null
    }

    /** Keep the tailnet connection until a direct route proves it can replace it. */
    private fun home(offered: Set<Address>? = null) {
        val held = pc ?: return
        if (route?.tailscale != true || begun != null) return
        cancelHome()
        if (!foreground || !online || !needed) return
        val near = ordered(held).filter { !it.tailscale && (offered == null || it in offered) }
        if (near.isEmpty()) return
        side = dialler.dial(Call(near, held.port, held.pin, held.key, hurry = true), {}) { answer ->
            side = null
            if (answer is Answer.Open) opened(answer)
        }
    }

    private fun say(texts: List<String>) {
        outbox.addAll(texts)
        flush()
        // The app asks for far less. Something the PC sends makes it ask again and again.
        if (outbox.size > MOST_WAITING) {
            drop()
            backOff(Say.CONNECTING)
        }
    }

    /** Below what the PC allows, so that no burst of taps ends the connection. */
    private fun flush() {
        val to = socket ?: return outbox.clear()
        if (outTimer != null) return
        val now = loop.elapsed
        tokens = (tokens + (now - filledAt) / 1000.0 * PER_SECOND).coerceAtMost(BURST.toDouble())
        filledAt = now
        val batch = mutableListOf<String>()
        while (tokens >= 1 && outbox.isNotEmpty()) {
            tokens -= 1
            batch.add(outbox.removeFirst())
        }
        to.send(batch)
        if (outbox.isNotEmpty()) outTimer = loop.after(1000L / PER_SECOND + 1) {
            outTimer = null
            flush()
        }
    }

    private fun read(text: String) {
        if (aged()) return
        if (!silent) heard()
        val message = try { FromPc.read(text) } catch (_: JSONException) {
            drop()
            return backOff(Say.CONNECTING)
        }
        when (message) {
            is FromPc.Welcome -> {
                if (greeted || message.version !in 1..2) {
                    drop()
                    return backOff(Say.CONNECTING)
                }
                clock(message.now)
                workspaceVersion = message.version
                greeted = true
                trouble = null
                learn(message.port, message.routes)
                search?.let(::ask)
                tell()
            }
            is FromPc.Routes -> learn(message.port, message.routes)
            is FromPc.Status -> {
                clock(message.now)
                if (gateway != message.gateway) {
                    gateway = message.gateway
                    tell()
                }
            }
            is FromPc.Pong -> {
                clock(message.now)
                if (message.id == probe) {
                    probe = 0
                    probeTimer?.cancel()
                    if (silent) {
                        silent = false
                        heard()
                        tell()
                        // What was asked for during the silence has waited for this.
                        search?.let { if (it.timer == null) ask(it) }
                        for (chart in charts.values) if (chart.wantsPage) page(chart)
                    }
                }
            }
            is FromPc.Feed -> of(message.sub)?.let { feed(it, message) }
            is FromPc.Snapshot -> of(message.sub)?.let { chart ->
                chart.restarting = false
                told(chart.series.instrument.symbol, message.about)
                Book.of(chart.series, message, chart.book, loop.wall / 1000)?.let { chart.book = it }
                arrived(chart, message.flawed)
            }
            is FromPc.Update -> of(message.sub)?.takeIf { !it.restarting }?.let { chart ->
                val next = chart.book?.apply(message, loop.wall / 1000)
                if (next == null) return restart(chart)
                chart.book = next
                arrived(chart, message.flawed)
            }
            is FromPc.Page -> charts.values.firstOrNull { it.page == message.id }?.let { chart ->
                chart.page = 0
                // The candles may have been replaced since. This page then ends somewhere before they begin.
                if (chart.book?.history?.bars?.first()?.time != chart.pageBefore) return page(chart)
                chart.wantsPage = false
                chart.pageError = null
                chart.pageTries = 0
                chart.book = chart.book?.extend(message)
                publish(chart)
            }
            is FromPc.Results -> search?.takeIf { it.id == message.id }?.let { held ->
                if (message.done) answer(held, message.items, null)
            }
            is FromPc.Error -> failed(message)
            null -> {}
        }
    }

    private fun clock(now: Long) { offset = loop.wall - now }

    private fun learn(port: Int, routes: List<Address>) {
        if (port !in PairingCode.ports) return
        val held = pc ?: return
        val next = held.told(port, routes, loop.wall)
        val same = next.port == held.port && next.routes.map { it.address } == held.routes.map { it.address } &&
            next.routes.zip(held.routes).all { (a, b) -> a.seen - b.seen < DAY }
        if (!same) {
            pc = next
            keep()
        }
        // The vault remembers a missing route for a month. Compare the PC's actual announcements,
        // even when there is no need to write the same addresses to the vault again.
        val near = routes.filterNot { it.tailscale }.toSet()
        val changed = near != offeredHome || next.port != held.port
        offeredHome = near
        if (changed) home(near)
    }

    // ---- the charts -------------------------------------------------------------------------------------

    private fun of(sub: Int) = charts.values.firstOrNull { it.sub == sub && sub != 0 }

    private fun show(force: Boolean) {
        val keys = wanted.associateBy { it.key }
        val gone = charts.keys - keys.keys
        val left = gone.mapNotNull(charts::remove)
        for (chart in left) {
            stamp(chart)
            save(chart)
            chart.pageTimer?.cancel()
        }
        val farewell = left.filter { it.sub != 0 }.map { ToPc.unsubscribe(it.sub) }
        left.forEach(::detach)
        if (farewell.isNotEmpty()) say(farewell)
        for ((key, series) in keys) {
            val held = charts[key]
            if (held != null && held.series == series) {
                if (force) renew(held)
                publish(held, always = true)
                continue
            }
            val chart = Chart(series)
            if (held != null && held.sub != 0) say(listOf(ToPc.unsubscribe(held.sub)))
            charts[key] = chart
            val memory = recent[key]
            if (memory != null) {
                chart.book = memory.first.let { it.copy(history = it.history.copy(series = series)) }
                chart.savedAt = memory.second
                chart.ready = true
            } else disk {
                val saved = shelf.read(series)
                loop.post {
                    chart.ready = true
                    if (charts[key] !== chart) return@post
                    if (chart.book == null && saved != null) {
                        chart.book = saved
                        chart.savedAt = saved.history.asOf * 1000
                    }
                    publish(chart)
                    if (settleTimer == null) subscribe()
                }
            }
            publish(chart, always = true)
        }
    }

    /** The user asks for a chart again. */
    private fun renew(chart: Chart) {
        chart.mended = false
        chart.pageAfter = 0
        when {
            socket == null -> {
                forgive()
                step(hurry = true)
            }
            chart.sub == 0 -> {
                chart.feed = null
                subscribe()
            }
            else -> restart(chart)
        }
    }

    private fun restart(chart: Chart) {
        stamp(chart)
        chart.restarting = true
        unpage(chart)
        // Without `have`: updates that are still on their way are told from the new start by its snapshot.
        say(listOf(ToPc.subscribe(chart.sub, chart.series.instrument.symbol, chart.series.interval.wire,
            chart.series.shown.wire, null)))
        publish(chart)
    }

    /** What to send for the charts that have no number yet. Each takes one that was never used on this
     * connection: the PC's messages say only the number. */
    private fun subscriptions(): List<String> {
        if (settleTimer != null) return emptyList()
        // All together, once each has what the phone saved of it.
        if (charts.values.any { !it.ready }) return emptyList()
        val asked = mutableListOf<String>()
        for (chart in waiting()) {
            if (!small) allowance.open(chart.series.key, loop.elapsed)
            else if (charts.values.count { it.sub != 0 } >= MOST_ROWS || !allowance.row(chart.series.key, loop.elapsed)) break
            asked.add(request(chart))
        }
        turns()
        return asked
    }

    private fun request(chart: Chart): String {
        chart.askedAt = loop.elapsed
        chart.sub = ++highest
        chart.fresh = false
        return ToPc.subscribe(chart.sub, chart.series.instrument.symbol, chart.series.interval.wire,
            chart.series.shown.wire, chart.book?.have)
    }

    /** The charts that are to be asked for: first those that never were, as they are shown, then the one that
     * has waited longest. */
    private fun waiting(): List<Chart> {
        val all = charts.values.filter { it.sub == 0 && it.feed == null }
        return if (small) all.sortedBy { it.restedAt } else all
    }

    /** Looks again soon while a row waits for its turn. */
    private fun turns() {
        turnTimer?.cancel()
        turnTimer = if (!small || socket == null || waiting().isEmpty()) null else loop.after(TURN_CHECK) {
            turnTimer = null
            turn()
            turns()
        }
    }

    /** Gives the place of the row that has had its price longest to the one that waits longest. What the row
     * showed stays, with its age. */
    private fun turn() {
        if (socket == null || silent || !greeted || settleTimer != null || charts.values.any { !it.ready }) return
        val next = waiting().firstOrNull() ?: return
        val now = loop.elapsed
        val held = charts.values.filter { it.sub != 0 }
        if (held.size < MOST_ROWS) return subscribe()
        // A row that never had a price does not wait for the others to have theirs a while.
        if (next.restedAt != 0L && now - turnedAt < TURN) return
        val done = held.filter { chart ->
            val state = chart.feed?.state
            val quick = state == FromPc.Feed.State.LIVE || state == FromPc.Feed.State.DELAYED || chart.fresh && now - chart.askedAt >= SETTLED
            quick || now - chart.askedAt >= PATIENT
        }.minByOrNull { it.askedAt } ?: return
        if (!allowance.row(next.series.key, now)) return
        turnedAt = now
        stamp(done)
        save(done)
        val farewell = ToPc.unsubscribe(done.sub)
        detach(done)
        done.restedAt = now
        say(listOf(farewell, request(next)))
        publish(done)
        publish(next)
    }
    private fun subscribe() {
        if (socket == null) return
        val texts = subscriptions()
        if (texts.isNotEmpty()) say(texts)
    }

    private fun arrived(chart: Chart, flawed: Boolean) {
        chart.fresh = true
        if (flawed && !chart.mended) {
            // Perhaps it was only on its way that it broke. A second time the candle is left out.
            chart.mended = true
            return restart(chart)
        }
        if (loop.elapsed - chart.writtenAt >= WRITE_EVERY) {
            stamp(chart)
            save(chart)
        }
        publish(chart)
        if (chart.wantsPage) page(chart)
    }

    private fun feed(chart: Chart, feed: FromPc.Feed) {
        if (feed.code == Code.RATE_LIMITED) allowance.spent(loop.elapsed)
        // Until now it was as the last state said.
        stamp(chart)
        if (feed.state == FromPc.Feed.State.ERROR && feed.retry == null) {
            say(listOf(ToPc.unsubscribe(chart.sub)))
            detach(chart)
        }
        chart.feed = feed
        publish(chart)
    }

    private fun save(chart: Chart) {
        val book = chart.book ?: return
        // The PC could not say how new they are. They are no older than the last of them.
        if (chart.savedAt == 0L && chart.series.interval.intraday) {
            chart.savedAt = minOf(book.history.bars.last().time * 1000, loop.wall)
        }
        recent[chart.series.key] = book to chart.savedAt
        if (chart.written === book && chart.savedAt - chart.writtenAs < WRITE_EVERY) return
        chart.written = book
        chart.writtenAs = chart.savedAt
        chart.writtenAt = loop.elapsed
        val stamped = book.copy(history = book.history.copy(asOf = chart.savedAt / 1000))
        disk { shelf.write(stamped) }
    }

    private fun page(chart: Chart) {
        val book = chart.book ?: return
        if (!book.older || book.history.bars.size >= History.MAX_BARS) {
            chart.wantsPage = false
            return
        }
        if (chart.page != 0 || !chart.fresh || chart.restarting || silent) return
        val wait = chart.pageAfter - loop.elapsed
        if (wait > 0) {
            chart.pageTimer?.cancel()
            chart.pageTimer = loop.after(wait) { if (charts[chart.series.key] === chart && chart.wantsPage) page(chart) }
            return
        }
        chart.page = ++ids
        chart.pageBefore = book.history.bars.first().time
        chart.pageError = null
        say(listOf(ToPc.history(chart.page, chart.sub, chart.pageBefore)))
        publish(chart)
    }

    private fun failed(error: FromPc.Error) {
        search?.takeIf { it.id == error.id }?.let { held ->
            if (error.code != Code.SUPERSEDED) answer(held, null, Note(error.code.say()))
            return
        }
        val chart = charts.values.firstOrNull { it.page != 0 && it.page == error.id } ?: return
        chart.page = 0
        chart.pageError = null
        when {
            error.code == Code.NO_DATA -> {
                chart.wantsPage = false
                if (chart.book?.history?.bars?.first()?.time == chart.pageBefore) chart.book = chart.book?.copy(older = false)
            }
            // A pause the PC asks for is not a failure. The page comes by itself.
            error.code == Code.RATE_LIMITED -> chart.pageAfter = loop.elapsed + (error.retry ?: PAGE_PAUSE)
            error.code == Code.TIMEOUT && chart.pageTries < PAGE_TRIES ->
                chart.pageAfter = loop.elapsed + (PAGE_PAUSE shl chart.pageTries++)
            // Asked again it says the same, and each time costs the PC one of the few reads IBKR allows. The user
            // who scrolls there again asks for it.
            else -> {
                chart.wantsPage = false
                chart.pageError = Quotes.Failure.PROVIDER
            }
        }
        if (chart.wantsPage) page(chart)
        publish(chart)
    }

    private fun ask(held: Search) {
        say(listOf(ToPc.search(held.id, held.text)))
        held.timer?.cancel()
        held.timer = loop.after(SEARCH_LIMIT) { answer(held, null, Note(Say.TIMEOUT)) }
    }

    private fun answer(held: Search, items: List<Found>?, why: Note?) {
        held.timer?.cancel()
        if (search !== held) return
        search = null
        if (why != null && !greeted) failedSearch = held.text
        ui { held.done(items, why) }
    }

    // ---- what the screens are told ----------------------------------------------------------------------

    private fun note(chart: Chart?): Note {
        val saved = chart?.takeIf { it.book != null }?.savedAt?.takeIf { it > 0 }
        val link = when {
            phase == Phase.UNPAIRED -> Say.UNPAIRED
            phase == Phase.REFUSED -> Say.REFUSED
            phase == Phase.UPDATE -> Say.UPDATE
            phase == Phase.LOCKED -> Say.LOCKED
            phase == Phase.NO_NETWORK || !online -> Say.NO_NETWORK
            !greeted || silent -> trouble ?: Say.CONNECTING
            else -> null
        }
        if (link != null || chart == null) return Note(link ?: Say.CONNECTING, saved)
        if (small && chart.feed == null && gateway == Gateway.CLOSED) return Note(Say.GATEWAY_CLOSED, saved)
        if (small && chart.feed == null && gateway == Gateway.SIGNED_OUT) return Note(Say.GATEWAY_SIGNED_OUT, saved)
        // A row keeps its last price and says of when it is, while it waits for its turn and for the answer.
        val answered = chart.fresh || when (chart.feed?.state) {
            FromPc.Feed.State.GATEWAY, FromPc.Feed.State.TAKEN, FromPc.Feed.State.ERROR -> true
            else -> false
        }
        if (small && saved != null && !answered && !chart.restarting) return Note(Say.LAST, saved)
        val feed = chart.feed ?: return Note(Say.UPDATING, saved)
        // Without candles there is nothing that has an age.
        val last = if (chart.book == null) null else priced(feed)
        val updating = !chart.fresh || chart.restarting
        return when (feed.state) {
            FromPc.Feed.State.LOADING -> Note(Say.UPDATING, saved)
            FromPc.Feed.State.GATEWAY ->
                Note(if (gateway == Gateway.CLOSED) Say.GATEWAY_CLOSED else Say.GATEWAY_SIGNED_OUT, last ?: saved)
            FromPc.Feed.State.TAKEN -> Note(Say.TAKEN, last ?: saved)
            FromPc.Feed.State.ERROR -> Note((feed.code ?: Code.FAILED).say(), last ?: saved)
            else -> when {
                updating -> Note(Say.UPDATING, saved)
                feed.state == FromPc.Feed.State.LIVE -> Note(Say.LIVE, last)
                feed.state == FromPc.Feed.State.DELAYED ->
                    Note(Say.DELAYED, last, ((feed.delay ?: 0) / 60).toInt())
                feed.open == false -> Note(Say.SHUT, last)
                feed.open == true -> Note(Say.SILENT, last)
                else -> Note(Say.LAST, last)
            }
        }
    }

    private fun publish(chart: Chart, always: Boolean = false) {
        val note = note(chart)
        val book = chart.book
        val status = when {
            note.say == Say.LIVE -> QuoteState.Status.STREAMING
            note.say == Say.DELAYED -> QuoteState.Status.LATE
            note.say in Say.SHUT..Say.LAST -> QuoteState.Status.QUIET
            book == null && (note.say == Say.UPDATING || note.say == Say.CONNECTING) -> QuoteState.Status.LOADING
            else -> QuoteState.Status.OFFLINE
        }
        val state = QuoteState(chart.series, book?.history, status, older = chart.page != 0,
            // The hours describe these candles, including when they come from the saved book.
            pagingError = chart.pageError, note = note, hours = book?.hours)
        if (!always && state.same(chart.sent)) return
        chart.sent = state
        // Only the newest waits for the screens: a PC that sends without end cannot fill the phone with old ones.
        val first = synchronized(untold) { untold.put(chart.series.key, state) == null }
        if (first) ui { synchronized(untold) { untold.remove(chart.series.key) }?.let(sink) }
    }

    private fun QuoteState.same(other: QuoteState?) = other != null && history === other.history &&
        status == other.status && note == other.note && older == other.older && pagingError == other.pagingError &&
        hours == other.hours

    private fun tell() {
        // The transport may still be open while the PC has yet to prove it is reachable.
        val shown = when {
            phase != Phase.OPEN -> phase
            !online -> Phase.NO_NETWORK
            !greeted || silent -> Phase.DIALING
            else -> Phase.OPEN
        }
        val reason = when {
            shown != Phase.OPEN -> trouble.takeIf { !greeted || silent }
            gateway == Gateway.CLOSED -> Say.GATEWAY_CLOSED
            gateway == Gateway.SIGNED_OUT -> Say.GATEWAY_SIGNED_OUT
            else -> null
        }
        val target = begun?.pc ?: pc
        val verifying = (socket != null && (!greeted || silent)) || (pairing?.sent == true && pairing?.result == null)
        val identityMismatch = (mismatch && !greeted) || pairing?.result == Pairing.Result.OTHER
        val hasLocal = target?.routes?.any { !it.address.tailscale } == true
        val hasRemote = target?.routes?.any { it.address.tailscale } == true
        val view = LinkView(shown, pc != null || phase == Phase.LOCKED, reason, route?.tailscale == true, pairing,
            stranger && !greeted, peer(), greeted && workspaceVersion == 2 && !silent,
            verifying = verifying, identityMismatch = identityMismatch,
            hasLocalRoute = hasLocal, hasRemoteRoute = hasRemote)
        if (latest.getAndSet(view) == null) ui { latest.getAndSet(null)?.let(watcher) }
        for (chart in charts.values) publish(chart)
        search?.let { held ->
            // It waits for a connection that is being made, and for nothing else.
            if (!greeted) note(null).takeIf { it.say != Say.CONNECTING }?.let { answer(held, null, it) }
        }
    }

    internal companion object {
        /** A code lasts five minutes. The PC answers a phone that came at the end of them a little later. */
        const val CODE_LASTS = 300_000L
        const val PATIENCE = 310_000L
        const val LONGEST = 60_000L
        const val STEADY = 30_000L
        const val QUIET = 25_000L
        const val GONE = 40_000L
        const val PROBE = 1_500L
        const val REST = 15_000L
        const val IDLE = 60_000L
        const val SETTLE = 200L
        const val SETTLE_ROWS = 600L
        /** Rows that have a place at the PC at once: what it gives one phone. */
        const val MOST_ROWS = 8
        /** How long rows that all have a price wait for the next to be looked at again. */
        const val TURN = 15_000L
        const val TURN_CHECK = 1_000L
        /** When a row whose candles came and are not live, as in a shut market, has had its turn. */
        const val SETTLED = 4_000L
        /** The same for one the PC has not answered. */
        const val PATIENT = 15_000L
        const val WRITE_EVERY = 30_000L
        const val PAGE_PAUSE = 10_000L
        const val PAGE_TRIES = 3
        const val MOST_WAITING = 100
        const val SEARCH_LIMIT = 62_000L
        const val DAY = 86_400_000L
        const val BURST = 25
        const val PER_SECOND = 8
    }
}
