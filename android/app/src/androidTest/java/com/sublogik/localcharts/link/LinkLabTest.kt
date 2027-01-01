package com.sublogik.localcharts.link

import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.View
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import android.widget.TextView
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.R
import com.sublogik.localcharts.ui.DevicePanel
import android.os.Bundle
import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.data.LayoutChartRef
import com.sublogik.localcharts.data.LayoutLibrary
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.DirectWorkspace
import com.sublogik.localcharts.sync.DeviceSync
import com.sublogik.localcharts.sync.DrawingAnchor
import com.sublogik.localcharts.sync.DrawingChange
import com.sublogik.localcharts.sync.IndicatorFavoriteChange
import com.sublogik.localcharts.sync.IntervalChange
import com.sublogik.localcharts.sync.LayoutChange
import com.sublogik.localcharts.sync.ListChange
import com.sublogik.localcharts.sync.PhoneDrawingTool
import com.sublogik.localcharts.sync.PreferenceChange
import com.sublogik.localcharts.sync.SyncedFavoriteIndicators
import com.sublogik.localcharts.sync.TemplateChange
import com.sublogik.localcharts.sync.ToolFavoriteChange
import com.sublogik.localcharts.sync.WorkspaceArtwork
import com.sublogik.localcharts.sync.WorkspaceSetting
import com.sublogik.localcharts.sync.WorkspaceTemplate
import com.sublogik.localcharts.ui.ChartScreen
import com.sublogik.localcharts.ui.LayoutScreen
import com.sublogik.localcharts.ui.SettingsView
import com.sublogik.localcharts.ui.ThemeMode
import com.sublogik.localcharts.ui.intervalChoices
import com.sublogik.localcharts.sync.WorkspaceLink
import com.sublogik.localcharts.sync.WorkspaceChannel
import com.sublogik.localcharts.sync.WorkspaceDb
import com.sublogik.localcharts.sync.WorkspaceFailure
import com.sublogik.localcharts.sync.WorkspacePicture
import com.sublogik.localcharts.sync.WorkspaceDrawing
import com.sublogik.localcharts.sync.WorkspaceLayout
import org.json.JSONArray
import org.json.JSONObject
import org.junit.After
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Before
import org.junit.Test
import java.io.File
import java.util.UUID
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors

/** The phone's whole link against the PC's real code. `android/lab` runs that on the computer beside the
 * emulator; without it these tests are skipped. */
class LinkLabTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val root = File(runner.targetContext.cacheDir, "qa-link-" + UUID.randomUUID())
    private val alias = "qa.link." + UUID.randomUUID()

    private fun lab(path: String) = ask(31900, path)
    private fun line(path: String) = ask(31881, path)
    private fun view() = JSONObject(lab("view"))

    /** One phone: everything but the screens. */
    private inner class Phone(name: String = "one") : AutoCloseable {
        val loop = LinkThread()
        val disk = Executors.newSingleThreadExecutor()
        val dialer = Dialer(loop, null)
        val vault = Vault(File(root, name), alias + name)
        val shelf = LinkCache(File(root, "$name-candles"))
        @Volatile var view = LinkView()
        val shown = ConcurrentHashMap<String, QuoteState>()
        val firsts = ConcurrentHashMap<String, Long>()
        val lives = ConcurrentHashMap<String, Long>()
        /** What each chart said, and when. */
        val told = java.util.concurrent.ConcurrentLinkedQueue<String>()
        val link = PcLink(loop, dialer, vault, shelf, { disk.execute(it) }, { it() }, "test", { "Lab phone $name" })

        init {
            link.watcher = { view = it }
            link.sink = {
                if (shown.put(it.series.key, it)?.note?.say != it.note?.say) {
                    told.add("${SystemClock.elapsedRealtime() % 1_000_000} ${it.series.instrument.ticker} ${it.note?.say}")
                }
                if (it.history != null) firsts.putIfAbsent(it.series.key, SystemClock.elapsedRealtime())
                if (it.note?.say == Say.LIVE) lives.putIfAbsent(it.series.key, SystemClock.elapsedRealtime())
            }
            link.start()
            link.network(true, false)
            link.foreground(true)
        }

        fun note(series: Series) = shown[series.key]?.note?.say
        fun bars(series: Series) = shown[series.key]?.history?.bars.orEmpty()
        fun add(address: String = "$HOST;31880"): Phone {
            pair(lab("code=$address"))
            // The guest's sent event and the desktop prompt are dispatched
            // on separate loops. Observe both before comparing their codes.
            until("the PC asks") { view().getString("code") == "asking" }
            until("the phone has sent the request") { view.pairing?.sent == true }
            assertEquals(view.pairing!!.check, view().getString("check"))
            lab("allow")
            until("added") { view.pairing?.result == Pairing.Result.DONE }
            return this
        }
        fun pair(text: String) {
            link.cancelPairing()
            // The last result is not taken for this one's.
            until("cancelled") { view.pairing == null }
            link.pair((PairingCode.read(text) as PairingCode.Read.Good).code)
        }
        fun ends(text: String, then: () -> Unit = {}): Pairing.Result? {
            pair(text)
            until("begun") { view.pairing != null }
            then()
            until("a result", 20_000) { view.pairing?.result != null }
            return view.pairing!!.result
        }
        override fun close() {
            link.close()
            loop.post { dialer.close(); disk.shutdown(); loop.close() }
        }
    }

    private val phones = mutableListOf<Phone>()
    private fun phone(name: String = "one") = Phone(name).also(phones::add)

    private fun until(what: String, ms: Long = 8_000, check: () -> Boolean): Long {
        val from = SystemClock.elapsedRealtime()
        while (!check()) {
            if (SystemClock.elapsedRealtime() - from > ms) throw AssertionError("not in time: $what; " +
                phones.joinToString { p -> "${p.view.phase} ${p.view.trouble} ${p.shown.values.map { "${it.series.key} ${it.note}" }}" })
            Thread.sleep(5)
        }
        return SystemClock.elapsedRealtime() - from
    }

    private fun report(text: String) = runner.sendStatus(0, Bundle().apply { putString("measured", text) })

    /** Count application bytes without buffering the stream or logging any content. */
    private inner class Meter(private val target: WorkspaceChannel) : WorkspaceChannel {
        private var calls = 0
        private var sent = 0L
        private var received = 0L

        override fun request(bytes: ByteArray): java.io.InputStream {
            sent += bytes.size
            calls++
            return object : java.io.FilterInputStream(target.request(bytes)) {
                override fun read() = super.read().also { if (it >= 0) received++ }
                override fun read(data: ByteArray, off: Int, len: Int) =
                    super.read(data, off, len).also { if (it > 0) received += it }
            }
        }

        fun reset() {
            calls = 0
            sent = 0L
            received = 0L
        }

        fun sample(phase: String): Long {
            val result = received
            report("workspace $phase $calls $sent $received")
            reset()
            return result
        }
    }

    @Before fun begin() {
        assumeTrue("no lab", labWanted() && try { lab("open") == "ok" && line("bytes").isNotEmpty() } catch (_: java.io.IOException) { false })
        for (path in listOf("remove", "endcode", "gateway=connected", "taken=0", "delayed=0", "silent=0", "market=open", "room=40",
            "slow=40", "split=1", "fail=", "tws=back")) lab(path)
        line("delay=0")
        line("stall=0")
    }

    @After fun end() {
        phones.forEach { it.close() }
        phones.forEach { it.vault.wipe() }
        root.deleteRecursively()
    }

    private fun share(symbol: String, interval: Interval = Interval.MINUTE, hours: Hours = Hours.REGULAR) =
        Series(Instrument("IBKR", symbol), interval, hours)
    private val eight = listOf(share("AAPL"), share("AMD"), share("NVDA", Interval.FIVE, Hours.EXTENDED), share("MSFT", Interval.HOUR, Hours.ALL),
        share("TSLA", Interval.DAY), share("SPY", Interval.DAY, Hours.EXTENDED_DAYS), share("MES@CME.USD.CONTFUT.1", Interval.FIVE),
        share("EUR.USD@IDEALPRO.USD.CASH.12087792", Interval.WEEK))

    private fun freshWorkspace() {
        assertEquals("ok", lab("close"))
        assertEquals("ok", lab("workspace=fresh"))
        assertEquals("ok", lab("open"))
    }

    /** Exercise all drawing types across different symbols, including repeated
     * images. Report counters only. No record contents or pairing material. */
    @Test fun pairedLargeWorkspace() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        phone.link.hold(true)
        until("workspace link") { phone.view.workspaceAvailable && phone.view.peer != null }
        val peer = requireNotNull(phone.view.peer)
        val file = File(root, "workspace.db")
        val stars = listOf(Instrument("YAHOO", "SPY"))
        val channel = Meter { request ->
            phone.link.exchange(peer, request).get(20, java.util.concurrent.TimeUnit.SECONDS)
        }
        fun disk(phase: String): Long {
            val side = listOf("-journal", "-wal", "-shm").sumOf { File(file.path + it).length() }
            val host = lab("workspace=bytes")
            check(host.matches(Regex("[0-9]+ [0-9]+")))
            report("workspace disk $phase " + file.length() + " $side $host")
            return host.substringBefore(' ').toLong()
        }
        fun digest(): ByteArray {
            val hash = java.security.MessageDigest.getInstance("SHA-256")
            file.inputStream().use { input ->
                val block = ByteArray(8192)
                while (true) {
                    val size = input.read(block)
                    if (size < 0) break
                    hash.update(block, 0, size)
                }
            }
            return hash.digest()
        }
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        command("allow")
        command("large")
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val first = SystemClock.elapsedRealtime()
            val review = real.preview(stars)
            val received = channel.sample("large")
            val elapsed = SystemClock.elapsedRealtime() - first
            assertEquals(1032, db.count("layouts", "syncdrawing"))
            assertEquals(1, db.count("layouts", "drawingasset"))
            real.sync(stars, null, review)
            disk("large")
            channel.reset()
            val before = digest()
            real.sync(stars, null)
            assertTrue(channel.sample("idle") < received)
            assertArrayEquals(before, digest())
            val start = SystemClock.elapsedRealtime()
            val chart = real.artwork.forChart("YAHOO:LAB0")
            assertEquals(86, chart.size)
            report("workspace time $elapsed " + (SystemClock.elapsedRealtime() - start))
            val note = chart.single { it.drawing.text == "Local note\nTwo lines" }
            val editStart = SystemClock.elapsedRealtime()
            var current = note
            repeat(100) { index ->
                val text = "Edit $index"
                current = requireNotNull(real.artwork.replace(current, note.drawing.withText(text)))
            }
            assertEquals(current, real.artwork.forChart("YAHOO:LAB0").single { it.drawing.name == note.drawing.name })
            report("workspace edits " + (SystemClock.elapsedRealtime() - editStart))
            assertEquals(1, db.changes())
            disk("offline")
            val cut = DirectWorkspace(db) { request ->
                val reply = channel.request(request)
                if (JSONObject(String(request)).has("edit")) {
                    reply.use { it.readBytes() }
                    throw java.io.EOFException()
                }
                reply
            }
            assertTrue(runCatching { cut.sync(stars, null) }.exceptionOrNull() is java.io.EOFException)
            assertNotNull(db.get("pending"))
            channel.sample("note")
            disk("failed")
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            real.sync(stars, null)
            channel.sample("retry")
            assertEquals(0, db.changes())
            assertTrue(real.artwork.forChart("YAHOO:LAB0").any { it.drawing.text == "Edit 99" })
            until("PC retained last change") { lab("workspace=read-drawings").contains("Edit 99") }
            val fullPc = disk("recovered")
            val before = file.length()
            command("shrink")
            real.sync(stars, null)
            channel.sample("delete")
            assertEquals(86, db.count("layouts", "syncdrawing"))
            assertTrue(real.artwork.forChart("YAHOO:LAB1").isEmpty())
            assertTrue(real.artwork.forChart("YAHOO:LAB0").any { it.drawing.text == "Edit 99" })
            disk("shrink")
            assertTrue("phone kept all free pages after deleting 946 drawings", file.length() < before)
            command("settle")
            val compact = disk("settled")
            assertTrue("PC kept all free pages after every acknowledgement", compact < fullPc)
            real.sync(stars, null)
            channel.sample("idle")
            assertEquals(86, db.count("layouts", "syncdrawing"))
            assertTrue(real.artwork.forChart("YAHOO:LAB0").any { it.drawing.text == "Edit 99" })
        }
        disk("closed")
        phone.link.hold(false)
    }

    private inner class WorkspaceEndpoint(private val phone: Phone) : WorkspaceLink {
        val requests = java.util.concurrent.atomic.AtomicInteger()
        var live = true
        var changed = false
        var holds = 0
        var listener: (() -> Unit)? = null
        override val view: LinkView
            get() = when {
                changed -> LinkView(Phase.OPEN, paired = true, peer = "other", workspaceAvailable = true)
                !live -> LinkView(Phase.NO_NETWORK, paired = true, peer = phone.view.peer)
                else -> phone.view
            }
        override fun watch(watcher: () -> Unit) { listener = watcher }
        override fun unwatch(watcher: () -> Unit) { if (listener === watcher) listener = null }
        override fun hold(on: Boolean) {
            holds += if (on) 1 else -1
            phone.link.hold(on)
        }
        override fun exchange(peer: String, request: ByteArray): java.util.concurrent.CompletableFuture<java.io.InputStream> {
            requests.incrementAndGet()
            return phone.link.exchange(peer, request)
        }
    }

    /** Use the foreground settings sheet against a synthetic paired PC. No
     * pairing prompt, code, real servers, or real profile appears in the UI. */
    @androidx.test.filters.SdkSuppress(minSdkVersion = 29)
    @Test fun pairedWorkspacePanel() {
        val app = runner.targetContext
        assumeTrue(app.applicationContext is com.sublogik.localcharts.OfflineApp)
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        phone.link.hold(true)
        until("paired workspace") { phone.view.workspaceAvailable }
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        command("allow")
        command("list")
        command("layouts")
        command("drawings")
        command("templates")
        command("settings")
        val name = "panel-" + UUID.randomUUID()
        val store = MobileState(app, name)
        val link = WorkspaceEndpoint(phone)
        val sync = DeviceSync(app, store, link, File(root, "panel"))
        val local = listOf(Instrument("YAHOO", "QQQ"))
        val pictures = InstrumentationRegistry.getArguments().getString("workspaceShots") == "yes"
        fun sheet(): ViewGroup = WindowInspector.getGlobalWindowViews().asReversed()
            .filterIsInstance<ViewGroup>().first { root ->
                root.descendants.filterIsInstance<TextView>().any { it.isShown && it.text == app.getString(R.string.sync_devices) }
            }
        fun label(id: Int) = sheet().descendants.filterIsInstance<TextView>()
            .first { it.isShown && it.text == app.getString(id) }
        fun press(id: Int) {
            val row = generateSequence<View>(label(id)) { it.parent as? View }.first { it.isClickable }
            assertTrue(row.isEnabled && row.performClick())
        }
        fun settle(what: String, check: () -> Boolean) {
            until(what, 20_000) {
                var ready = false
                runner.runOnMainSync { ready = !sync.busy && check() }
                ready
            }
            runner.waitForIdleSync()
        }
        fun capture(stage: String) {
            if (!pictures) return
            val box = sheet()
            val image = Bitmap.createBitmap(box.width, box.height, Bitmap.Config.ARGB_8888)
            box.draw(Canvas(image))
            File(app.cacheDir, "workspace-$stage.png").outputStream().use {
                image.compress(Bitmap.CompressFormat.PNG, 100, it)
            }
            image.recycle()
        }
        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                lateinit var panel: DevicePanel
                scenario.onActivity { host ->
                    store.favorites = local
                    panel = DevicePanel(host, sync, { error("Already paired") }, {})
                    sync.start(onStatus = { panel.render() }) {}
                    panel.show()
                }
                runner.waitForIdleSync()
                scenario.onActivity {
                    capture("start")
                    label(R.string.sync_paired_help)
                    assertTrue(sheet().descendants.filterIsInstance<TextView>()
                        .none { it.isShown && it.text == app.getString(R.string.sync_help) })
                    assertEquals(0, link.requests.get())
                    press(R.string.sync_check)
                }
                settle("ready for review") { sync.review != null || sync.problem != null }
                scenario.onActivity {
                    assertNull(sync.issue)
                    val review = requireNotNull(sync.review)
                    assertEquals(1, review.others)
                    assertEquals(2, review.merged)
                    assertTrue(review.layouts > 0 && review.drawings >= 86)
                    assertTrue(review.templates > 0 && review.settings > 0)
                    assertEquals(local, store.favorites)
                    assertNull(store.workspace)
                    assertTrue(sync.layouts.isEmpty() && sync.lists.isEmpty())
                    capture("review")
                    for (title in listOf(R.string.sync_drawings, R.string.sync_templates, R.string.desktop_layouts,
                        R.string.sync_shared, R.string.sync_on_pc, R.string.settings)) label(title)
                    press(R.string.cancel)
                }
                settle("review cancelled") { sync.review == null }
                until("temporary preview removed") { File(root, "panel").list().isNullOrEmpty() }
                assertEquals("SPY", lab("workspace=stars"))
                scenario.onActivity { host ->
                    assertNull(store.workspace)
                    assertEquals(local, store.favorites)
                    panel = DevicePanel(host, sync, { error("Already paired") }, {})
                    panel.show()
                }
                runner.waitForIdleSync()
                scenario.onActivity { press(R.string.sync_check) }
                settle("review after cancellation") { sync.review != null || sync.issue != null }
                scenario.onActivity {
                    assertEquals(2, sync.review?.merged)
                    press(R.string.sync_confirm)
                }
                settle("confirmed") { sync.lastSync > 0 || sync.issue != null }
                scenario.onActivity {
                    assertNull(sync.issue)
                    capture("ready")
                    assertEquals("Research", sync.lists.single().title)
                    assertTrue(sync.layouts.isNotEmpty())
                    press(R.string.sync_pause)
                    assertTrue(sync.paused)
                    press(R.string.sync_resume)
                    assertFalse(sync.paused)
                    panel.close()
                }
                until("two devices agree") { lab("workspace=stars") == "QQQ,SPY" }
            }
        } finally {
            runner.runOnMainSync { sync.close() }
            app.deleteSharedPreferences(name)
            phone.link.hold(false)
        }
    }

    /** Exercise the same lifecycle, approval and durability boundary as the
     * settings sheet. All network traffic goes through the real paired link. */
    @Test fun pairedWorkspaceController() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val app = runner.targetContext
        val folder = File(root, "controller")
        val name = "controller-" + UUID.randomUUID()
        val writable = java.util.concurrent.atomic.AtomicBoolean(false)
        val link = WorkspaceEndpoint(phone)
        fun controller(): DeviceSync {
            val state = MobileState(app, name)
            return DeviceSync(app, state, link, folder) { writable.get() && state.checkpoint(it) }
        }
        var sync = controller()
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        fun settle(label: String, ready: () -> Boolean = { true }) {
            until(label, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun pc() = lab("workspace=stars")
        val spy = Instrument("YAHOO", "SPY")
        val qqq = Instrument("YAHOO", "QQQ")
        val tsla = Instrument("YAHOO", "TSLA")
        try {
            main {
                sync.state.favorites = listOf(qqq)
                sync.start {}
                sync.panel(true)
            }
            until("link open") { phone.view.workspaceAvailable }
            assertEquals(0, link.requests.get())
            main { link.listener!!(); sync.preview() }
            settle("permission required")
            assertEquals(DeviceSync.Problem.APPROVAL, sync.issue)
            command("allow")
            command("list")
            main { sync.preview() }
            settle("read only preview")
            assertEquals(2, sync.review?.merged)
            assertEquals(1, sync.review?.others)
            assertTrue(sync.lists.isEmpty())
            assertNull(sync.state.workspace)
            assertEquals(listOf(qqq), sync.state.favorites)
            main { sync.panel(false) }
            until("preview discarded") { folder.list().isNullOrEmpty() }
            assertEquals(0, link.holds)
            main { sync.panel(true) }
            until("link reopened") { phone.view.workspaceAvailable }
            main { link.listener!!(); sync.preview() }
            settle("new preview")
            assertNotNull(sync.review)
            val before = link.requests.get()
            main { sync.confirm(); sync.panel(false) }
            settle("simulated disk failure")
            assertEquals(DeviceSync.Problem.STORAGE, sync.issue)
            assertEquals(before, link.requests.get())
            assertEquals("SPY", pc())
            assertFalse(File(folder, "workspace.sqlite").exists())
            writable.set(true)
            main { sync.panel(true); sync.refresh() }
            settle("resume asks for review")
            assertEquals(DeviceSync.Problem.REVIEW, sync.issue)
            main { sync.preview() }
            settle("review again")
            assertEquals(2, sync.review?.merged)
            main { sync.confirm() }
            settle("sync both ways")
            assertNull(sync.issue)
            assertTrue(sync.lastSync > 0)
            assertEquals(listOf(spy, qqq), sync.state.favorites)
            assertEquals("Research", sync.lists.single().title)
            assertNotNull(sync.state.delivery)
            assertFalse(File(folder, "workspace-review.sqlite").exists())
            until("combined") { pc() == "QQQ,SPY" }
            main {
                sync.setPaused(true)
                sync.state.favorites = listOf(qqq, tsla)
                sync.refresh()
                assertEquals(0, link.holds)
                assertFalse(sync.busy)
            }
            val stale = sync.lists.single()
            val failure = java.util.concurrent.atomic.AtomicReference<DeviceSync.Problem?>()
            main {
                sync.editList(ListChange(stale, add = listOf(qqq), remove = stale.symbols.toSet(),
                    rename = "On phone")) { failure.set(it) }
            }
            settle("saved offline list") { sync.lists.single().title == "On phone" || failure.get() != null }
            assertNull(failure.get())
            assertEquals(listOf(qqq), sync.lists.single().symbols)
            main { sync.editList(ListChange(stale, rename = "Stale")) { failure.set(it) } }
            settle("stale screen rejected") { failure.get() != null }
            assertEquals(DeviceSync.Problem.CONFLICT, failure.get())
            main { sync.close() }
            command("edit")
            command("extend")
            val paused = link.requests.get()
            main {
                link.live = false
                sync = controller()
                sync.start {}
            }
            settle("restore offline")
            assertTrue(sync.paused)
            assertEquals("On phone", sync.lists.single().title)
            assertEquals(listOf(qqq), sync.lists.single().symbols)
            assertEquals(listOf(qqq, tsla), sync.state.favorites)
            main {
                link.live = true
                link.changed = true
                link.listener!!()
                sync.setPaused(false)
                sync.refresh()
                assertEquals(DeviceSync.Problem.CHANGED, sync.issue)
                assertFalse(sync.busy)
                assertEquals(paused, link.requests.get())
                link.changed = false
                link.listener!!()
            }
            until("back online") { phone.view.workspaceAvailable }
            main { link.listener!!() }
            settle("resume after rejoin") { sync.lastSync > 0 }
            assertNull(sync.issue)
            assertEquals(setOf("QQQ", "MSFT", "TSLA"), sync.state.favorites.map { it.symbol }.toSet())
            until("offline changes") { pc() == "MSFT,QQQ,TSLA" }
            until("simultaneous PC addition preserved") {
                lab("workspace=read-list") == "On phone,Stocks,NVDA,QQQ"
            }
            assertEquals(listOf("NVDA", "QQQ"), sync.lists.single().symbols.map { it.symbol })
            main { sync.stop() }
            assertEquals(0, link.holds)
        } finally {
            main { sync.close() }
            app.deleteSharedPreferences(name)
        }
    }

    @Test fun pairedWorkspaceFirstApproval() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        phone.link.hold(true)
        until("workspace link") { phone.view.workspaceAvailable }
        val peer = requireNotNull(phone.view.peer)
        val file = File(root, "first.db")
        val channel = Meter { request ->
            phone.link.exchange(peer, request).get(10, java.util.concurrent.TimeUnit.SECONDS)
        }
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        command("allow")
        command("list")
        val local = listOf(Instrument("YAHOO", "SPY"))
        WorkspaceDb(file, peer).use { db ->
            val session = DirectWorkspace(db, channel)
            val preview = session.preview(local)
            assertNull(db.get("accepted"))
            val shown = session.sync(local, null, preview)
            assertEquals("Research", shown.lists.single().title)
            assertEquals(local, shown.stars)
        }
        // Immediately go offline. A mobile change wasn't needed for approval.
        WorkspaceDb(file, peer).use { db ->
            assertEquals(false, db.get("page")!!["review"])
            assertEquals(db.get("page")!!["cursor"], db.get("accepted"))
            val session = DirectWorkspace(db, channel)
            val shown = session.snapshot(null)
            assertEquals("Research", shown.lists.single().title)
            session.sync(local, null)
            val before = file.readBytes()
            repeat(3) { assertSame(shown, session.sync(local, null)) }
            assertArrayEquals(before, file.readBytes())
            assertEquals(0, session.preview(emptyList()).merged)
            // A quiet refresh must not hide a change of permission.
            command("revoke")
            val denied = runCatching { session.sync(local, null) }.exceptionOrNull()
            assertEquals("unpaired", (denied as? WorkspaceFailure)?.reason)
        }
        phone.link.hold(false)
    }

    @Test fun pairedWorkspaceRoundTrip() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        phone.link.hold(true)
        until("workspace link") { phone.view.workspaceAvailable && phone.view.peer != null }
        val peer = requireNotNull(phone.view.peer)
        val file = File(root, "workspace.db")
        val spy = Instrument("YAHOO", "SPY")
        val qqq = Instrument("YAHOO", "QQQ")
        val msft = Instrument("YAHOO", "MSFT")
        val channel = Meter { request ->
            phone.link.exchange(peer, request).get(10, java.util.concurrent.TimeUnit.SECONDS)
        }
        fun refused(reason: String, work: () -> Unit) {
            val error = runCatching(work).exceptionOrNull()
            assertEquals(reason, (error as? WorkspaceFailure)?.reason)
        }
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun pc(): String = lab("workspace=stars")
        val local = listOf(qqq)
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            refused("unpaired") { real.preview(local) }
            command("allow")
            channel.reset()
            val review = real.preview(local)
            channel.sample("first")
            assertEquals(2, review.merged)
            assertEquals("SPY", pc())
            refused("review") { real.sync(local, null) }
            // Consume the answer but pretend the connection ended before the
            // worker saw it. Reopen the database to simulate a process exit.
            val lose = DirectWorkspace(db) { bytes ->
                val response = channel.request(bytes)
                if ("push" in JSONObject(String(bytes)).keys().asSequence()) {
                    response.use { it.readBytes() }
                    throw java.io.EOFException()
                }
                response
            }
            val error = runCatching { lose.sync(local, null, review) }.exceptionOrNull()
            assertTrue("expected a lost answer", error is java.io.EOFException)
            assertNotNull(db.get("pending"))
        }
        until("PC received phone membership") { pc() == "QQQ,SPY" }
        val applied = WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val result = real.sync(local, null)
            assertNull(db.get("pending"))
            assertEquals(listOf(spy, qqq), result.stars)
            assertEquals("QQQ,SPY", pc())
            command("pause")
            refused("paused") { real.sync(result.stars!!, result.delivery) }
            command("resume")
            val cursor = db.get("page")!!["cursor"]
            command("edit")
            val broken = DirectWorkspace(db) { request ->
                val reply = channel.request(request).use { it.readBytes() }
                reply.inputStream(0, reply.size - 6)
            }
            assertTrue(runCatching { broken.sync(result.stars!!, result.delivery) }.isFailure)
            assertEquals(cursor, db.get("page")!!["cursor"])
            assertEquals(listOf(spy, qqq), real.snapshot(null).stars)
            result
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val resumed = real.sync(applied.stars!!, applied.delivery)
            assertEquals(listOf(qqq, msft), resumed.stars)
            // Removing on this phone updates the PC too.
            assertEquals(listOf(msft), real.sync(listOf(msft), resumed.delivery).stars)
            until("phone unstar arrived") { pc() == "MSFT" }
            command("list")
            val list = real.sync(listOf(msft), resumed.delivery).lists.single()
            assertEquals("Research", list.title)
            assertEquals(listOf(Instrument("YAHOO", "AMD")), list.symbols)
            // A single compact draft even under repeated offline edits.
            repeat(80) {
                real.namedLists.change(ListChange(list, add = listOf(spy)))
                real.namedLists.change(ListChange(real.snapshot(null).lists.single(), remove = setOf(spy)))
            }
            assertTrue(db.keys("list:").isEmpty())
            real.namedLists.change(ListChange(list, listOf(qqq), list.symbols.toSet(), "Research 2"))
            assertEquals(listOf(qqq), real.snapshot(null).lists.single().symbols)
            command("extend")
        }
        val nvda = Instrument("YAHOO", "NVDA")
        fun ordinary(): String = lab("workspace=read-list")
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val merged = real.sync(listOf(msft), null).lists.single()
            assertEquals(listOf(nvda, qqq), merged.symbols)
            assertEquals("Research 2", merged.title)
            assertTrue(db.keys("list:").isEmpty())
            until("independent additions and section survived") { ordinary() == "Research 2,Stocks,NVDA,QQQ" }
            real.namedLists.change(ListChange(merged, add = listOf(spy)))
            val interrupted = DirectWorkspace(db) { request ->
                val response = channel.request(request)
                if (JSONObject(String(request)).has("edit")) {
                    response.use { it.readBytes() }
                    throw java.io.EOFException()
                }
                response
            }
            val error = runCatching { interrupted.sync(listOf(msft), null) }.exceptionOrNull()
            assertTrue("ordinary list reply lost", error is java.io.EOFException)
            until("list edit committed") { ordinary() == "Research 2,Stocks,NVDA,QQQ,SPY" }
            // Undo the edit locally before learning whether the PC committed.
            real.namedLists.change(ListChange(real.snapshot(null).lists.single(), remove = setOf(spy)))
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val list = real.sync(listOf(msft), null).lists.single()
            assertEquals(listOf(nvda, qqq), list.symbols)
            until("undo after retry") { ordinary() == "Research 2,Stocks,NVDA,QQQ" }
            assertTrue(db.keys("list:").isEmpty())
            command("drawings")
            channel.reset()
            real.sync(listOf(msft), null)
            channel.sample("drawings")
            val quiet = file.readBytes()
            real.sync(listOf(msft), null)
            channel.sample("idle")
            assertTrue("idle exchange changed the phone database", quiet.contentEquals(file.readBytes()))
            val drawings = real.artwork.forChart("YAHOO:MSFT")
            assertEquals(86, drawings.size)
            assertEquals((0L..85L).toList(), drawings.map { it.drawing.z })
            assertTrue(real.artwork.forChart("YAHOO:SPY").isEmpty())
            assertTrue(drawings.any { "1700000000123" in it.drawing.shape.toString() })
            assertEquals(1, db.count("layouts", "drawingasset"))
            db.each("layouts", "drawingasset") { name, bytes ->
                val id = name.substringAfter('.')
                assertEquals(id, WorkspacePicture.hash(bytes))
                assertEquals(id, real.artwork.addPicture(bytes))
                assertTrue(bytes.contentEquals(real.artwork.picture(id)))
            }
            assertTrue(db.keys("art:").isEmpty())
            val note = drawings.single { it.drawing.text == "Local note\nTwo lines" }
            val longNote = "📌".repeat(2_000)
            assertEquals(longNote, note.drawing.withText(longNote).text)
            assertTrue(runCatching { note.drawing.withText(longNote + "x") }.isFailure)
            real.artwork.replace(note, note.drawing.withText("Temporary"))
            val temporary = real.artwork.forChart("YAHOO:MSFT").single { it.drawing.text == "Temporary" }
            refused("conflict") { real.artwork.replace(note, null) }
            real.artwork.replace(temporary, note.drawing)
            assertTrue(db.keys("art:").isEmpty())
            real.artwork.replace(note, note.drawing.withText("First"))
            val interrupted = DirectWorkspace(db) { request ->
                val response = channel.request(request)
                if (JSONObject(String(request)).has("edit")) {
                    response.use { it.readBytes() }
                    throw java.io.EOFException()
                }
                response
            }
            val error = runCatching { interrupted.sync(listOf(msft), null) }.exceptionOrNull()
            assertTrue("annotation reply lost", error is java.io.EOFException)
            channel.sample("note")
            until("note arrived") { lab("workspace=read-drawings") == "86|1|First" }
            val first = real.artwork.forChart("YAHOO:MSFT").single { it.drawing.text == "First" }
            real.artwork.replace(first, first.drawing.withText("Phone"))
            assertEquals(1, db.keys("art:").size)
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            real.sync(listOf(msft), null)
            until("newer phone edit survived replay") { lab("workspace=read-drawings") == "86|1|Phone" }
            channel.sample("retry")
            assertTrue(db.keys("art:").isEmpty())
            val phoneNote = real.artwork.forChart("YAHOO:MSFT").single { it.drawing.text == "Phone" }
            // A single offline edit to several objects must be atomic. Copy
            // the annotation with new ids and leave all other fields intact.
            val copies = (1L..8L).map { index ->
                val id = (1L shl 52) + index
                val next = phoneNote.drawing.withText("Copy $index")
                val shape = next.shape + ("id" to id)
                WorkspaceDrawing.read("syncdrawing.$id",
                    next.document + mapOf("id" to id, "z" to (1000L + index),
                        "drawing" to mapOf("Shape" to shape)))
            }
            copies.forEach(real.artwork::add)
            var edits = 0
            val batched = DirectWorkspace(db) { bytes ->
                if (JSONObject(String(bytes)).has("edit")) edits++
                channel.request(bytes)
            }
            batched.sync(listOf(msft), null)
            assertEquals(1, edits)
            assertTrue("confirmed data echoed back", channel.sample("batch") < 2048)
            assertNull(db.get("installed"))
            val received = real.artwork.forChart("YAHOO:MSFT").filter { it.drawing.z > 1000 }
            assertEquals(copies, received.map { it.drawing })
            assertEquals(8, received.map { it.tag }.distinct().size)
            until("new drawings landed together") { lab("workspace=read-drawings").startsWith("94|1|Phone,Copy 1,") }
            received.forEach { real.artwork.replace(it, null) }
            real.artwork.replace(phoneNote, null)
            batched.sync(listOf(msft), null)
            assertEquals(2, edits)
            assertTrue("confirmed deletions echoed back", channel.sample("delete") < 2048)
            assertNull(db.get("installed"))
            until("phone deletion arrived") { lab("workspace=read-drawings") == "85|1|" }
            assertEquals(85, real.artwork.forChart("YAHOO:MSFT").size)
            command("templates")
            channel.reset()
            real.sync(listOf(msft), null)
            val presets = real.templates.snapshot()
            assertEquals(setOf("Evening", "Editing", "Daily", "Notes"), presets.map { it.title }.toSet())
            assertEquals("chart_template.9007199254741999", presets.single { it.title == "Daily" }.name)
            val noteStyle = presets.single { it.title == "Notes" }
            assertEquals("Follow up", noteStyle.fields["text"])
            for (preset in presets) real.templates.replace(preset, preset.renamed("Phone " + preset.title))
            refused("conflict") { real.templates.replace(noteStyle, null) }
            assertEquals(4, db.keys("template:").size)
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val before = real.templates.snapshot()
            assertTrue(before.all { it.title.startsWith("Phone ") })
            real.sync(listOf(msft), null)
            channel.sample("templates")
            until("phone template changes") {
                lab("workspace=read-templates") == "Phone Daily,Phone Notes,Phone Evening,Phone Editing"
            }
            assertTrue(db.keys("template:").isEmpty())
            assertEquals(before.map { it.fields }, real.templates.snapshot().map { it.fields })
            command("settings")
            channel.reset()
            real.sync(listOf(msft), null)
            assertEquals(16, db.count("preferences", "setting") + db.count("watchlists", "setting"))
            val prefs = real.settings
            assertEquals(9007199254741999L, prefs.get("chart.defaultTemplate")!!.value)
            assertEquals(listOf("bundled:rsi"), prefs.get("indicatorPicker.favorites")!!.value)
            assertEquals(listOf("Note", "cursor:Cross"), prefs.get("drawing.favorites")!!.value)
            assertEquals(mapOf("scale" to "X1"), prefs.get("snapshot.prefs")!!.value)
            val old = prefs.get("appTheme")!!
            prefs.put("appTheme", old, "Dark")
            refused("conflict") { prefs.put("appTheme", old, "System") }
            repeat(60) {
                prefs.put("appTheme", prefs.get("appTheme"), if (it % 2 == 0) "System" else "Dark")
            }
            assertEquals(1, db.changes())
            prefs.put("appTheme", prefs.get("appTheme"), "Light")
            assertEquals(0, db.changes())
            prefs.put("appTheme", prefs.get("appTheme"), "Dark")
            prefs.put("drawing.favorites", prefs.get("drawing.favorites"), listOf("Note"))
            prefs.put("timeframePicker.favorites", prefs.get("timeframePicker.favorites"), listOf("5m", "15m"))
            prefs.put("watchlist.flags", prefs.get("watchlist.flags"), mapOf("YAHOO:SPY" to "Green"))
            prefs.put("snapshot.prefs", prefs.get("snapshot.prefs"), mapOf("scale" to "X2"))
            assertEquals(5, db.changes())
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            assertEquals("Dark", real.settings.get("appTheme")!!.value)
            real.sync(listOf(msft), null)
            channel.sample("settings")
            until("phone setting changes") { lab("workspace=read-settings") == "ok" }
            assertEquals(0, db.changes())
            assertEquals(mapOf("scale" to "X2"), real.settings.get("snapshot.prefs")!!.value)
            assertEquals(listOf("Note"), real.settings.get("drawing.favorites")!!.value)
            command("layouts")
            channel.reset()
            val received = real.sync(listOf(msft), null).layouts.single()
            assertEquals("layout.9007199254742103", received.id)
            assertEquals(listOf("57","58"), received.slots.map { it.chartId })
            assertTrue(received.slots.first().extendedDays)
            val desk = real.layouts.open(received.id)!!
            val slots = desk.fields["charts"] as List<*>
            assertFalse((slots.first() as Map<*, *>).containsKey("title"))
            val grid = desk.fields["columns"] as List<*>
            real.layouts.replace(desk, desk.copy(fields = desk.fields + ("columns" to grid.reversed()))
                .renamed("Revised").replaceSlot("58", LayoutSlot(msft,"15m")))
            val created = WorkspaceLayout.new(55319, "Phone layout", listOf(LayoutSlot(msft,"5m")))
            real.layouts.add(created)
            val shape = real.artwork.forChart("YAHOO:MSFT").first {
                (it.drawing.document["drawing"] as Map<*, *>).containsKey("Shape")
            }.drawing
            val id = (1L shl 52) + 422
            val scoped = WorkspaceDrawing.read("syncdrawing.$id", shape.document + mapOf("id" to id,
                "scope" to mapOf("layout" to 55319L), "drawing" to mapOf("Shape" to (shape.shape + ("id" to id)))))
            real.artwork.add(scoped)
            val fresh = requireNotNull(real.layouts.open(created.name))
            refused("conflict") { real.layouts.replace(fresh, null) }
            assertEquals(fresh, real.layouts.open(created.name))
            assertTrue(real.artwork.forChart("YAHOO:MSFT", "55319").any { it.drawing.name == scoped.name })
            // Only a matching symbol should read this pending value.
            val matching = mutableListOf<String>()
            db.editedDrawings("YAHOO:SPY") { name, _ -> matching += name }
            assertTrue(matching.isEmpty())
            db.editedDrawings("YAHOO:MSFT") { name, _ -> matching += name }
            assertEquals(listOf(scoped.name), matching)
            assertEquals("58", real.snapshot(null).layouts.single { it.title == "Revised" }.slots.first().chartId)
        }
        WorkspaceDb(file, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val sync = real.sync(listOf(msft), null)
            val updated = sync.layouts.single { it.title == "Revised" }
            assertEquals("58",updated.slots.first().chartId)
            assertEquals("15m",updated.slots.first().period)
            assertEquals(msft,updated.slots.first().instrument)
            assertEquals(2,sync.layouts.size)
            until("PC opened both layouts") { lab("workspace=read-layouts") == "2|true" }
            val item = real.artwork.forChart("YAHOO:MSFT","55319").single { it.drawing.layout == "55319" }
            assertNotNull(item.parent)
            assertFalse(real.artwork.forChart("YAHOO:MSFT").any { it.drawing.name == item.drawing.name })
            real.artwork.replace(item,null)
            real.layouts.replace(real.layouts.open("layout.55319")!!,null)
            refused("deleted") { real.artwork.add(item.drawing) }
            val last = real.sync(listOf(msft), null)
            assertEquals(listOf(updated),last.layouts)
            assertEquals(0, db.changes())
            channel.sample("layouts")
            until("PC dropped only the new layout") { lab("workspace=read-layouts") == "1|false" }
            val list = last.lists.single()
            real.namedLists.change(ListChange(list, add = listOf(spy)))
            val changed = real.snapshot(null)
            assertSame(last.layouts, changed.layouts)
            assertSame(last.stars, changed.stars)
            assertNotSame(last.lists, changed.lists)
            assertTrue(spy in changed.lists.single().symbols)
            command("drop-list")
            refused("deleted") { real.sync(listOf(msft), null) }
            assertEquals("absent", ordinary())
            assertEquals(listOf(nvda, qqq, spy), real.snapshot(null).lists.single().symbols)
            command("revoke")
            refused("unpaired") { real.preview(listOf(msft)) }
            assertTrue(phone.view.workspaceAvailable)
        }
        refused("unpaired") { WorkspaceDb(file, "other").close() }
        report("workspace bytes " + file.length())
        phone.link.hold(false)
    }

    /** End-to-end interval Favorites sync: untouched defaults, UI toggling,
     * hidden preset unhide, custom/desktop-only/>8 preservation, concurrent
     * offline edits, lost reply recovery, restart, and byte-identical idle check. */
    @Test fun pairedIntervalFavorites() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val app = runner.targetContext
        val folder = File(root, "intervals")
        val prefsName = "intervals-" + UUID.randomUUID()
        val link = WorkspaceEndpoint(phone)
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun pcTimeframes() = lab("workspace=read-timeframes")
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        command("allow")
        command("timeframes")
        val expectedInitialPc = "22m,5D|30s,1m,2m,3m,5m,10m,22m,30m,1h,4h,6h,1D,1Y|15m,12h"
        assertEquals(expectedInitialPc, pcTimeframes())

        var sync = DeviceSync(app, MobileState(app, prefsName), link, folder)
        fun settle(what: String, ready: () -> Boolean = { true }) {
            until(what, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        try {
            // Untouched phone defaults must never overwrite customized PC preferences
            // before, during, or after first review/merge.
            main {
                sync.start {}
                sync.panel(true)
            }
            until("link open") { phone.view.workspaceAvailable }
            main { link.listener!!(); sync.preview() }
            settle("preview ready") { sync.review != null || sync.issue != null }
            assertNull(sync.issue)
            assertNull(sync.intervals)
            assertEquals(expectedInitialPc, pcTimeframes())

            main { sync.confirm() }
            settle("first sync done") { sync.lastSync > 0 || sync.issue != null }
            assertNull(sync.issue)
            assertEquals(expectedInitialPc, pcTimeframes())
            val expectedPhoneInitial = listOf(
                Interval.MINUTE, Interval.TWO, Interval.THREE, Interval.FIVE,
                Interval.TEN, Interval.THIRTY, Interval.HOUR, Interval.FOUR_HOURS, Interval.DAY
            )
            assertEquals(expectedPhoneInitial, sync.intervals?.favorites)

            // Drive the real IntervalChoices UI on a Yahoo chart (8 visible choices)
            // to star hidden 15m and unstar 5m while preserving custom/desktop-only/>8 entries.
            var refreshUi: (() -> Unit)? = null
            var editError: DeviceSync.Problem? = null
            val yahoo = Series(Instrument("YAHOO", "SPY"), Interval.DAY)
            lateinit var picker: ViewGroup
            main {
                picker = app.intervalChoices(
                    sync.state, yahoo, 360,
                    synced = { sync.intervals },
                    editSynced = { change, done ->
                        sync.editIntervals(change, done) { editError = it }
                    },
                    onRefresh = { refreshUi = it }
                ) {} as ViewGroup
                fun cell(label: String) = picker.descendants.filterIsInstance<TextView>().single { it.text == label }
                cell(app.getString(R.string.sync_favorites)).performClick()
                assertTrue(cell("5m").isSelected)
                assertFalse(cell("15m").isSelected)
                assertTrue(cell("15m").isEnabled)
                assertTrue(cell("15m").performClick())
            }
            settle("15m starred locally") {
                Interval.FIFTEEN in sync.intervals?.favorites.orEmpty() || editError != null
            }
            assertNull(editError)
            main {
                refreshUi?.invoke()
                val cell5m = picker.descendants.filterIsInstance<TextView>().single { it.text == "5m" }
                assertTrue(cell5m.isSelected)
                assertTrue(cell5m.performClick())
            }
            settle("5m unstarred locally") {
                Interval.FIVE !in sync.intervals?.favorites.orEmpty() || editError != null
            }
            assertNull(editError)
            main { sync.refresh() }
            settle("phone interval edits synced") { sync.lastSync > 0 && editError == null }
            until("PC received star of hidden 15m and unstar of 5m") {
                pcTimeframes() == "22m,5D|30s,1m,2m,3m,10m,22m,30m,1h,4h,6h,1D,1Y,15m|12h"
            }
            // Local MobileState defaults were never touched or overwritten.
            assertFalse(app.getSharedPreferences(prefsName, android.content.Context.MODE_PRIVATE).contains("favoriteIntervals"))
            assertEquals(com.sublogik.localcharts.model.IntervalScrub.defaults, MobileState(app, prefsName).favoriteIntervals)
        } finally {
            main { sync.close() }
            app.deleteSharedPreferences(prefsName)
        }

        // Now exercise offline repeated toggles, undo, stale screen rejection,
        // concurrent offline PC+phone edits, lost reply + newer edit, restart,
        // and byte-identical idle check directly on the same workspace database.
        phone.link.hold(true)
        until("workspace link for direct checks") { phone.view.workspaceAvailable && phone.view.peer != null }
        val peer = requireNotNull(phone.view.peer)
        val dbFile = File(folder, "workspace.sqlite")
        val stars = listOf(Instrument("YAHOO", "SPY"))
        val channel = Meter { request ->
            phone.link.exchange(peer, request).get(20, java.util.concurrent.TimeUnit.SECONDS)
        }
        fun refused(reason: String, work: () -> Unit) {
            val error = runCatching(work).exceptionOrNull()
            assertEquals(reason, (error as? WorkspaceFailure)?.reason)
        }
        WorkspaceDb(dbFile, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            // Unchanged idle check leaves workspace file byte-identical.
            real.sync(stars, null)
            channel.reset()
            val beforeIdle = dbFile.readBytes()
            real.sync(stars, null)
            assertTrue(channel.sample("idle") < 1024)
            assertArrayEquals("idle check modified workspace database", beforeIdle, dbFile.readBytes())

            // Repeated offline toggles keep at most one draft; clean undo removes it.
            val base = real.timeframes.snapshot()
            repeat(40) {
                real.timeframes.change(IntervalChange(real.timeframes.snapshot(), Interval.WEEK, true))
                assertEquals(1, db.changes())
                real.timeframes.change(IntervalChange(real.timeframes.snapshot(), Interval.WEEK, false))
            }
            assertEquals(0, db.changes())

            // Offline phone edit: star 1M and unstar 30m. Stale snapshot rejected.
            real.timeframes.change(IntervalChange(base, Interval.MONTH, true))
            refused("conflict") {
                real.timeframes.change(IntervalChange(base, Interval.DAY, false))
            }
            real.timeframes.change(IntervalChange(real.timeframes.snapshot(), Interval.THIRTY, false))
            assertEquals(1, db.changes())
        }

        // Concurrent desktop edit while phone is offline/restarting:
        // PC stars 1W & custom 45m, unstars 1m, hides 2h.
        command("edit-timeframes")

        // Phone restarts offline, verifies draft persisted, then syncs and merges concurrently.
        WorkspaceDb(dbFile, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val offline = real.timeframes.snapshot()
            assertTrue(Interval.MONTH in offline.favorites)
            assertFalse(Interval.THIRTY in offline.favorites)
            channel.reset()
            val merged = real.sync(stars, null)
            channel.sample("changed")
            assertEquals(0, db.changes())
            assertTrue(Interval.WEEK in merged.intervals!!.favorites)
            assertTrue(Interval.MONTH in merged.intervals!!.favorites)
            assertFalse(Interval.MINUTE in merged.intervals!!.favorites)
            assertFalse(Interval.THIRTY in merged.intervals!!.favorites)
            until("concurrent PC and phone timeframe edits merged") {
                val parts = pcTimeframes().split('|')
                parts.size == 3 &&
                    parts[0].split(',').toSet() == setOf("22m", "5D", "45m") &&
                    parts[1].split(',').toSet() == setOf(
                        "30s", "2m", "3m", "10m", "15m", "22m", "45m",
                        "1h", "4h", "6h", "1D", "1W", "1M", "1Y"
                    ) &&
                    parts[2].split(',').toSet() == setOf("12h", "2h")
            }

            // Lost reply after commit + newer offline edit starring hidden 2h + restart.
            real.timeframes.change(IntervalChange(real.timeframes.snapshot(), Interval.FIVE, true))
            val lose = DirectWorkspace(db) { request ->
                val response = channel.request(request)
                if (JSONObject(String(request)).has("edit")) {
                    response.use { it.readBytes() }
                    throw java.io.EOFException()
                }
                response
            }
            assertTrue(runCatching { lose.sync(stars, null) }.exceptionOrNull() is java.io.EOFException)
            assertNotNull(db.get("pending"))
            until("first edit landed on PC despite lost reply") {
                "5m" in pcTimeframes().split('|')[1].split(',')
            }
            // While recovery is pending, user also explicitly stars hidden 2h.
            real.timeframes.change(IntervalChange(real.timeframes.snapshot(), Interval.TWO_HOURS, true))
            assertEquals(1, db.changes())
        }

        // Restart phone, recover lost reply + push newer edit without duplicate or stale overwrite.
        WorkspaceDb(dbFile, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            channel.reset()
            val recovered = real.sync(stars, null)
            channel.sample("retry")
            assertNull(db.get("pending"))
            assertEquals(0, db.changes())
            assertTrue(Interval.FIVE in recovered.intervals!!.favorites)
            assertTrue(Interval.TWO_HOURS in recovered.intervals!!.favorites)
            until("PC has both 5m and unhidden 2h") {
                val parts = pcTimeframes().split('|')
                parts.size == 3 &&
                    parts[0].split(',').toSet() == setOf("22m", "5D", "45m") &&
                    parts[1].split(',').toSet() == setOf(
                        "30s", "2m", "3m", "5m", "10m", "15m", "22m", "45m",
                        "1h", "2h", "4h", "6h", "1D", "1W", "1M", "1Y"
                    ) &&
                    parts[2] == "12h"
            }
        }

        // Final restart + idle check: exact membership preserved and file byte-identical.
        WorkspaceDb(dbFile, peer).use { db ->
            val real = DirectWorkspace(db, channel)
            val reopened = real.snapshot(null)
            assertEquals(
                listOf(
                    Interval.TWO, Interval.THREE, Interval.FIVE, Interval.TEN, Interval.FIFTEEN,
                    Interval.HOUR, Interval.TWO_HOURS, Interval.FOUR_HOURS, Interval.DAY, Interval.WEEK, Interval.MONTH
                ),
                reopened.intervals!!.favorites
            )
            channel.reset()
            val quiet = dbFile.readBytes()
            real.sync(stars, null)
            channel.sample("idle")
            assertArrayEquals("final idle check modified workspace database", quiet, dbFile.readBytes())
        }
        report("workspace bytes " + dbFile.length())
        phone.link.hold(false)
    }

    /** Regression test for DeviceSync.editLocal conflict-refresh hardening:
     * when sync() fails mid-exchange after fetch() already committed a newer
     * tag to SQLite, the first stale offline edit returns CONFLICT and refreshes
     * cached UI state from workspace.offline(peer) so the next offline edit succeeds. */
    @Test fun editLocalConflictRefreshesOfflineState() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val app = runner.targetContext
        val folder = File(root, "conflict-refresh")
        val prefsName = "conflict-refresh-" + UUID.randomUUID()
        val failNextAck = java.util.concurrent.atomic.AtomicBoolean(false)
        val link = object : WorkspaceLink {
            @Volatile var live = true
            var listener: (() -> Unit)? = null
            override val view: LinkView
                get() = if (live) phone.view else LinkView(Phase.NO_NETWORK, paired = true, peer = phone.view.peer)
            override fun watch(watcher: () -> Unit) { listener = watcher }
            override fun unwatch(watcher: () -> Unit) { if (listener === watcher) listener = null }
            override fun hold(on: Boolean) = phone.link.hold(on)
            override fun exchange(peer: String, request: ByteArray): java.util.concurrent.CompletableFuture<java.io.InputStream> {
                if (failNextAck.get() && JSONObject(String(request)).has("ack")) {
                    failNextAck.set(false)
                    return java.util.concurrent.CompletableFuture.failedFuture(java.io.EOFException("cut after fetch"))
                }
                return phone.link.exchange(peer, request)
            }
        }
        val sync = DeviceSync(app, MobileState(app, prefsName), link, folder)
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        fun settle(what: String, ready: () -> Boolean = { true }) {
            until(what, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        val qqq = Instrument("YAHOO", "QQQ")
        val nvda = Instrument("YAHOO", "NVDA")
        try {
            command("allow")
            command("list")
            main {
                sync.start {}
                sync.panel(true)
            }
            until("workspace link") { phone.view.workspaceAvailable }
            main { link.listener!!(); sync.preview() }
            settle("preview ready") { sync.review != null || sync.issue != null }
            main { sync.confirm() }
            settle("initial sync") { sync.lastSync > 0 && sync.lists.size == 1 }
            val staleList = sync.lists.single()
            assertEquals(listOf("AMD"), staleList.symbols.map { it.symbol })

            // PC updates Research while phone sync() will fail mid-exchange right AFTER
            // fetch() commits the newer watchlist tag into workspace.sqlite.
            command("extend")
            failNextAck.set(true)
            main { sync.refresh() }
            settle("mid-exchange failure") { sync.problem == DeviceSync.Problem.OFFLINE }
            // Cached UI still displays the pre-fetch stale list.
            assertEquals(listOf("AMD"), sync.lists.single().symbols.map { it.symbol })

            // Go offline and attempt an edit bound to the stale list.
            link.live = false
            main { link.listener!!() }
            val firstError = java.util.concurrent.atomic.AtomicReference<DeviceSync.Problem?>()
            val firstDone = java.util.concurrent.CountDownLatch(1)
            main {
                sync.editList(ListChange(staleList, add = listOf(qqq))) {
                    firstError.set(it)
                    firstDone.countDown()
                }
            }
            assertTrue(firstDone.await(10, java.util.concurrent.TimeUnit.SECONDS))
            assertEquals(DeviceSync.Problem.CONFLICT, firstError.get())
            // Cached UI state MUST now be refreshed from workspace.offline(peer) with NVDA!
            var refreshed: com.sublogik.localcharts.sync.NamedList? = null
            main { refreshed = sync.lists.single() }
            assertEquals(listOf("AMD", "NVDA"), refreshed!!.symbols.map { it.symbol })

            // A subsequent offline edit against the refreshed list succeeds immediately!
            val secondError = java.util.concurrent.atomic.AtomicReference<DeviceSync.Problem?>()
            main {
                sync.editList(ListChange(refreshed!!, add = listOf(qqq))) { secondError.set(it) }
            }
            settle("second offline edit") {
                sync.lists.single().symbols.any { it == qqq } || secondError.get() != null
            }
            assertNull(secondError.get())
            assertEquals(listOf("AMD", "NVDA", "QQQ"), sync.lists.single().symbols.map { it.symbol })

            // Reconnect and confirm the merged list arrives cleanly on PC.
            link.live = true
            main { link.listener!!(); sync.refresh() }
            settle("resynced after conflict recovery") { sync.issue == null && sync.lastSync > 0 }
            until("PC received offline addition after refresh") {
                lab("workspace=read-list") == "Research,Stocks,AMD,NVDA,QQQ"
            }
            assertTrue(nvda in sync.lists.single().symbols && qqq in sync.lists.single().symbols)
        } finally {
            main { sync.close() }
            app.deleteSharedPreferences(prefsName)
            phone.link.hold(false)
        }
    }

    /** Regression test: deleting a desktop layout that PC policy refuses to remove
     * (e.g. Desk has desktop-only `title: "Desktop title"`) must NOT wedge Direct
     * Device Sync. `pending` and the rejected draft are rolled back, Desk returns in
     * UI state, `preview()` stays usable, and subsequent edits sync cleanly. */
    @Test fun pairedLayoutDeletePolicyRefusalDoesNotWedgeSync() {
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val app = runner.targetContext
        val folder = File(root, "layout-delete-refused")
        val prefsName = "layout-delete-refused-" + UUID.randomUUID()
        val link = WorkspaceEndpoint(phone)
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        command("allow")
        command("layouts")

        val sync = DeviceSync(app, MobileState(app, prefsName), link, folder)
        fun settle(what: String, ready: () -> Boolean = { true }) {
            until(what, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        try {
            main {
                sync.start {}
                sync.panel(true)
            }
            until("workspace link") { phone.view.workspaceAvailable }
            main { link.listener!!(); sync.preview() }
            settle("preview ready") { sync.review != null || sync.issue != null }
            main { sync.confirm() }
            settle("initial sync with Desk") { sync.lastSync > 0 && sync.layouts.size == 1 }
            val desk = sync.layouts.single()
            assertEquals("Desk", desk.title)
            val version = requireNotNull(sync.layoutVersions[desk.id])

            // Stage offline deletion of Desk (which has desktop-only "Desktop title").
            var editErr: DeviceSync.Problem? = null
            main {
                sync.setPaused(true)
                sync.editLayout(LayoutChange.Delete(desk.id, version)) { editErr = it }
            }
            settle("Desk delete staged locally") { sync.layouts.isEmpty() || editErr != null }
            assertNull(editErr)

            // Resume and sync: PC `clear_to_remove` returns `forbidden`!
            // Sync must clear `pending`, discard the refused delete draft, surface CONFLICT
            // (not APPROVAL), and restore Desk in cached UI state.
            main {
                sync.setPaused(false)
                sync.refresh()
            }
            settle("policy refusal handled cleanly") {
                sync.problem == DeviceSync.Problem.CONFLICT && sync.layouts.any { it.id == desk.id }
            }
            assertEquals("Desk", sync.layouts.single().title)

            // Subsequent sync and preview succeed cleanly — zero wedge!
            main { sync.refresh() }
            settle("subsequent sync healthy") { sync.issue == null && sync.lastSync > 0 }
            main {
                sync.panel(true)
                sync.preview()
            }
            settle("preview works after refusal") { sync.review != null && sync.issue == null }
            main { sync.cancelPreview(); sync.panel(false) }

            // Subsequent valid rename of Desk syncs to PC cleanly!
            val freshVer = requireNotNull(sync.layoutVersions[desk.id])
            main {
                sync.editLayout(LayoutChange.Rename(desk.id, freshVer, "Desk Recovered")) { editErr = it }
            }
            settle("Desk renamed locally") { sync.layouts.single().title == "Desk Recovered" || editErr != null }
            assertNull(editErr)
            main { sync.refresh() }
            settle("Desk rename synced") { sync.issue == null && sync.lastSync > 0 }
            until("PC received Desk Recovered with Desktop title intact") {
                lab("workspace=read-layouts-summary").contains("Desk Recovered[57:SPY::Desktop title:41,")
            }
        } finally {
            main { sync.close() }
            app.deleteSharedPreferences(prefsName)
            phone.link.hold(false)
        }
    }

    /** End-to-end usable phone layouts + synced chart drawings & annotations:
     * real LayoutScreen UI, real ChartScreen + ChartView + DrawingSheet UI,
     * symbol-scoped decoding efficiency, unfinished local placement, lock/hide/move/delete,
     * offline app restart, PC round-trip verification, storage/wire measurements, and idle check. */
    @androidx.test.filters.SdkSuppress(minSdkVersion = 29)
    @Test fun pairedLayoutsAndDrawingsUi() {
        val app = runner.targetContext
        assumeTrue(app.applicationContext is com.sublogik.localcharts.OfflineApp)
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val folder = File(root, "layouts-drawings-ui")
        val prefsName = "layouts-drawings-ui-" + UUID.randomUUID()
        val link = WorkspaceEndpoint(phone)
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        command("allow")
        command("layouts")
        command("drawings")

        var sync = DeviceSync(app, MobileState(app, prefsName), link, folder)
        fun settle(what: String, ready: () -> Boolean = { true }) {
            until(what, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        fun dialogViews(): Sequence<View> = WindowInspector.getGlobalWindowViews().asReversed()
            .asSequence().filterIsInstance<ViewGroup>().flatMap { it.descendants }.filter { it.isShown }
        fun clickLabel(rootView: ViewGroup, text: String) {
            val match = rootView.descendants.first {
                it.isShown && (it.contentDescription?.toString() == text ||
                    (it is TextView && it.text.toString() == text))
            }
            val target = generateSequence(match) { it.parent as? View }.first { it.isClickable }
            assertTrue("Clickable $text", target.isEnabled && target.performClick())
        }
        fun clickDialogLabel(text: String) {
            val tv = dialogViews().filterIsInstance<TextView>().first { it.text.toString() == text }
            val list = generateSequence<View>(tv) { it.parent as? View }
                .filterIsInstance<android.widget.ListView>().firstOrNull()
            if (list != null) {
                val pos = list.getPositionForView(tv)
                assertTrue("List item $text", pos >= 0 && list.performItemClick(tv, pos, list.getItemIdAtPosition(pos)))
                return
            }
            val target = generateSequence<View>(tv) { it.parent as? View }.first { it.isClickable }
            assertTrue("Dialog clickable $text", target.isEnabled && target.performClick())
        }
        fun loadDrawingsSync(market: String, layout: String?, chart: String?): WorkspaceArtwork.ChartArtwork {
            val box = java.util.concurrent.atomic.AtomicReference<WorkspaceArtwork.ChartArtwork>()
            val latch = java.util.concurrent.CountDownLatch(1)
            main {
                sync.loadDrawings(market, layout, chart) {
                    box.set(it)
                    latch.countDown()
                }
            }
            assertTrue(latch.await(10, java.util.concurrent.TimeUnit.SECONDS))
            return requireNotNull(box.get())
        }
        val spy = Instrument("YAHOO", "SPY")
        val msft = Instrument("YAHOO", "MSFT")
        var pcClient: PcCharts? = null
        var phoneLayoutId = ""
        try {
            main {
                sync.start {}
                sync.panel(true)
            }
            until("workspace link") { phone.view.workspaceAvailable }
            main { link.listener!!(); sync.preview() }
            settle("preview ready") { sync.review != null || sync.issue != null }
            assertNull(sync.issue)
            main { sync.confirm() }
            settle("first sync done") { sync.lastSync > 0 && sync.layouts.size == 1 }
            assertNull(sync.issue)
            val desk = sync.layouts.single()
            assertEquals("Desk", desk.title)
            assertEquals(listOf("57", "58"), desk.slots.map { it.chartId })
            assertEquals(41, desk.slots.first().ema)

            // Efficiency invariant: opening SPY decodes ZERO MSFT drawings and ZERO pictures.
            val spyInitial = loadDrawingsSync("YAHOO:SPY", "9007199254742103", "57")
            assertTrue(spyInitial.items.isEmpty() && spyInitial.pictures.isEmpty())
            val msftInitial = loadDrawingsSync("YAHOO:MSFT", null, null)
            assertEquals(86, msftInitial.items.size)
            assertEquals(1, msftInitial.pictures.size)

            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                lateinit var layoutScreen: LayoutScreen
                lateinit var chartScreen: ChartScreen
                var openedChart: Pair<Series, LayoutChartRef?>? = null
                var layoutErr: DeviceSync.Problem? = null
                var drawingErr: DeviceSync.Problem? = null
                val lib = LayoutLibrary(app, "lib-$prefsName")

                // 1. Real LayoutScreen UI: open Desktop tab -> Desk -> open slot 57 -> edit slot 58 -> rename Desk.
                scenario.onActivity { host ->
                    pcClient = PcCharts(app.applicationContext as android.app.Application)
                    layoutScreen = LayoutScreen(host, sync.state, lib, pcClient!!, {}, {}, {}, { s, ref ->
                        openedChart = s to ref
                    }, {}).apply {
                        layoutVersions = { sync.layoutVersions }
                        editLayout = { change, done ->
                            sync.editLayout(change, done) { layoutErr = it }
                        }
                    }
                    host.setContentView(layoutScreen.root)
                    layoutScreen.syncChanged(sync.layouts, sync.paired)
                    clickLabel(layoutScreen.root, host.getString(R.string.desktop))
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    // Open Desk card onto grid (do not match the "Desktop" tab!)
                    val card = layoutScreen.root.descendants.filterIsInstance<TextView>()
                        .first {
                            it.isShown && it.text.toString().startsWith("Desk") &&
                                it.text.toString() != host.getString(R.string.desktop)
                        }
                    generateSequence<View>(card) { it.parent as? View }.first { it.isClickable }.performClick()
                }
                runner.waitForIdleSync()
                scenario.onActivity {
                    // Tap SPY tile -> verify Series + LayoutChartRef(9007199254742103, 57)
                    clickLabel(layoutScreen.root, "SPY")
                    assertEquals(spy, openedChart?.first?.instrument)
                    assertEquals(LayoutChartRef("9007199254742103", "57"), openedChart?.second)

                    // Select NVDA tile (slot index 1), edit interval to 15m via UI!
                    val nvdaLabel = layoutScreen.root.descendants.filterIsInstance<TextView>()
                        .first { it.isShown && it.text.toString() == "NVDA" }
                    val nvdaTile = generateSequence<View>(nvdaLabel) { it.parent as? View }.first { it.isLongClickable }
                    assertTrue(nvdaTile.performLongClick())
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    clickLabel(layoutScreen.root, host.getString(R.string.layout_edit))
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    clickDialogLabel(host.getString(R.string.interval))
                }
                runner.waitForIdleSync()
                scenario.onActivity {
                    clickDialogLabel("15m")
                }
                settle("slot 58 updated to 15m") {
                    sync.layouts.single { it.id == "layout.9007199254742103" }.slots[1].period == "15m" || layoutErr != null
                }
                assertNull(layoutErr)
                scenario.onActivity { host ->
                    layoutScreen.syncChanged(sync.layouts, sync.paired)
                    // Rename Desk -> Desk Mobile via Layout options menu!
                    val opts = layoutScreen.root.descendants.first {
                        it.isShown && it.contentDescription == host.getString(R.string.layout_menu)
                    }
                    assertTrue(opts.performClick())
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    clickDialogLabel(host.getString(R.string.layout_rename))
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val input = dialogViews().filterIsInstance<android.widget.EditText>().first()
                    input.setText("Desk Mobile")
                    clickDialogLabel(host.getString(R.string.save))
                }
                settle("Desk renamed to Desk Mobile") {
                    sync.layouts.any { it.title == "Desk Mobile" } || layoutErr != null
                }
                assertNull(layoutErr)

                // Also create a new synced layout via DeviceSync.editLayout (as LayoutScreen '+' does).
                val newId = com.sublogik.localcharts.sync.WorkspaceLayout.newId()
                phoneLayoutId = newId.toString()
                main {
                    sync.editLayout(LayoutChange.Create(newId, "Phone Desk", listOf(LayoutSlot(spy, "5m")))) {
                        layoutErr = it
                    }
                }
                settle("Phone Desk created") {
                    sync.layouts.any { it.title == "Phone Desk" } || layoutErr != null
                }
                assertNull(layoutErr)

                // 2. Real ChartScreen + ChartView + DrawingSheet UI:
                // Open Desk Mobile chart 57 (SPY, EMA 41) & MSFT (86 drawings + image).
                val spySeries = Series(spy, Interval.HOUR, Hours.EXTENDED)
                val msftSeries = Series(msft, Interval.DAY)
                val barsMsft = List(120) { i ->
                    val p = 210.0 + (i % 35)
                    Candle(1_699_990_000L + i * 300L, p, p + 5.0, p - 4.0, p + 2.0, 100.0)
                }
                val barsSpy = List(120) { i ->
                    val p = 480.0 + i * 0.25
                    Candle(1_700_000_000L + i * 3600L, p, p + 2.0, p - 2.0, p + 0.5, 100.0)
                }
                scenario.onActivity { host ->
                    chartScreen = ChartScreen(host, sync.state, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }.apply {
                        canEditDrawings = { true }
                        editDrawing = { change, done ->
                            sync.editDrawing(change, done) { drawingErr = it }
                        }
                    }
                    host.setContentView(chartScreen.root)
                    // Apply Desk Mobile's chart 57 slot -> EMA 41 active without mutating MobileState.options!
                    val deskSlot = sync.layouts.single { it.title == "Desk Mobile" }.slots.first()
                    chartScreen.activeLayoutId = "9007199254742103"
                    chartScreen.applyLayoutSlot(deskSlot)
                    chartScreen.bind(spySeries)
                    chartScreen.render(QuoteState(spySeries, History(spySeries, barsSpy, barsSpy.last().time), QuoteState.Status.DELAYED))
                    assertNull(sync.state.options.ema)
                    assertTrue(chartScreen.root.descendants.filterIsInstance<TextView>()
                        .any { it.isShown && it.text.toString().contains("EMA 41") })
                }
                runner.waitForIdleSync()

                // Render all 86 desktop drawings + synced image on MSFT ChartView to verify zero draw errors.
                val msftArt = loadDrawingsSync("YAHOO:MSFT", null, null)
                scenario.onActivity {
                    chartScreen.activeLayoutId = null
                    chartScreen.applyLayoutSlot(null)
                    chartScreen.bind(msftSeries)
                    chartScreen.render(QuoteState(msftSeries, History(msftSeries, barsMsft, barsMsft.last().time), QuoteState.Status.DELAYED))
                    chartScreen.setDrawings(msftArt)
                    assertEquals(86, chartScreen.chart.visibleDrawingCount())
                    val bmp = Bitmap.createBitmap(
                        chartScreen.chart.width.coerceAtLeast(360),
                        chartScreen.chart.height.coerceAtLeast(480),
                        Bitmap.Config.ARGB_8888
                    )
                    chartScreen.chart.draw(Canvas(bmp))
                    bmp.recycle()
                }
                runner.waitForIdleSync()

                // Test unfinished local 2-point placement: tap 1st point, verify ZERO DB writes, then cancel!
                val versionBeforeUnfinished = sync.artworkVersion
                scenario.onActivity {
                    chartScreen.beginPlacement(PhoneDrawingTool.TREND_LINE, layoutOnly = false)
                    chartScreen.chart.onPlacementAnchor(DrawingAnchor(1_700_000_300_000L, 225.0))
                    assertNotNull(chartScreen.chart.placementFirst)
                    assertTrue(chartScreen.chart.back())
                    assertNull(chartScreen.chart.placementTool)
                    assertNull(chartScreen.chart.placementFirst)
                }
                assertEquals(versionBeforeUnfinished, sync.artworkVersion)

                // Place a layout-scoped Horizontal line on YAHOO:SPY inside Phone Desk!
                val spyBeforeHline = loadDrawingsSync("YAHOO:SPY", phoneLayoutId, "1")
                scenario.onActivity {
                    chartScreen.activeLayoutId = phoneLayoutId
                    chartScreen.bind(spySeries)
                    chartScreen.render(QuoteState(spySeries, History(spySeries, barsSpy, barsSpy.last().time), QuoteState.Status.DELAYED))
                    chartScreen.setDrawings(spyBeforeHline)
                    chartScreen.beginPlacement(PhoneDrawingTool.HORIZONTAL_LINE, layoutOnly = true)
                    chartScreen.chart.onPlacementAnchor(DrawingAnchor(1_700_010_000_000L, 495.5))
                }
                settle("layout-scoped horizontal line created") {
                    sync.artworkVersion > versionBeforeUnfinished || drawingErr != null
                }
                assertNull(drawingErr)
                val spyAfterHline = loadDrawingsSync("YAHOO:SPY", phoneLayoutId, "1")
                assertEquals(1, spyAfterHline.items.size)
                assertEquals(phoneLayoutId, spyAfterHline.items.single().drawing.layout)
                // Global SPY query does NOT show the layout-scoped horizontal line!
                assertTrue(loadDrawingsSync("YAHOO:SPY", null, null).items.isEmpty())

                // Place a global Note via ChartScreen placement + Panel text input!
                val vBeforeNote = sync.artworkVersion
                scenario.onActivity {
                    chartScreen.setDrawings(spyAfterHline)
                    chartScreen.beginPlacement(PhoneDrawingTool.NOTE, layoutOnly = false)
                    chartScreen.chart.onPlacementAnchor(DrawingAnchor(1_700_010_000_000L, 492.0))
                    chartScreen.chart.onPlacementAnchor(DrawingAnchor(1_700_020_000_000L, 502.0))
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val input = dialogViews().filterIsInstance<android.widget.EditText>().first()
                    input.setText("Phone canvas note")
                    clickDialogLabel(host.getString(R.string.save))
                }
                settle("global Note created") {
                    sync.artworkVersion > vBeforeNote || drawingErr != null
                }
                assertNull(drawingErr)

                // Edit MSFT Note text, lock it (verify locked drag refused), hide another, move HLine, delete one!
                val msftNote = msftArt.items.single { it.drawing.text == "Local note\nTwo lines" }
                val vBeforeMsftEdits = sync.artworkVersion
                main {
                    sync.editDrawing(DrawingChange.Replace(msftNote, msftNote.drawing.withText("Edited on phone").withLocked(true))) {
                        drawingErr = it
                    }
                }
                settle("MSFT note edited and locked") {
                    sync.artworkVersion > vBeforeMsftEdits || drawingErr != null
                }
                assertNull(drawingErr)
                // Verify locked drawing refuses anchor move.
                val lockedNote = loadDrawingsSync("YAHOO:MSFT", null, null).items
                    .single { it.drawing.name == msftNote.drawing.name }
                assertTrue(lockedNote.drawing.locked)
                assertTrue(runCatching { lockedNote.drawing.withTranslated(60_000L, 1.0) }.isFailure)

                // Hide one MSFT drawing, delete another, and verify visibleDrawingCount drops by 2!
                val toHide = msftArt.items.first { it.drawing.geometryKind == "horizontal_line" }
                val toDelete = msftArt.items.first { it.drawing.geometryKind == "ray" }
                val vBeforeHide = sync.artworkVersion
                main {
                    sync.editDrawing(DrawingChange.Replace(toHide, toHide.drawing.withHidden(true))) { drawingErr = it }
                    sync.editDrawing(DrawingChange.Replace(toDelete, null)) { drawingErr = it }
                }
                settle("MSFT hline hidden and ray deleted") { sync.artworkVersion >= vBeforeHide + 2 || drawingErr != null }
                assertNull(drawingErr)
                val msftAfterHide = loadDrawingsSync("YAHOO:MSFT", null, null)
                assertEquals(85, msftAfterHide.items.size)
                scenario.onActivity {
                    chartScreen.bind(msftSeries)
                    chartScreen.render(QuoteState(msftSeries, History(msftSeries, barsMsft, barsMsft.last().time), QuoteState.Status.DELAYED))
                    chartScreen.setDrawings(msftAfterHide)
                    assertEquals(84, chartScreen.chart.visibleDrawingCount())
                }

                // Move the layout-scoped SPY horizontal line to 501.25 and verify offline persistence across restart!
                val hlineItem = loadDrawingsSync("YAHOO:SPY", phoneLayoutId, "1").items
                    .single { it.drawing.geometryKind == "horizontal_line" }
                val vBeforeMove = sync.artworkVersion
                main {
                    sync.setPaused(true)
                    sync.state.activeLayout = LayoutChartRef(phoneLayoutId, "1")
                    sync.editDrawing(
                        DrawingChange.Replace(hlineItem, hlineItem.drawing.withMovedAnchor(0, DrawingAnchor(1_700_010_000_000L, 501.25)))
                    ) { drawingErr = it }
                }
                settle("SPY hline moved offline") { sync.artworkVersion > vBeforeMove || drawingErr != null }
                assertNull(drawingErr)

                // Close DeviceSync and simulate a full offline app restart!
                main { sync.close() }
                link.live = false
                main {
                    val restartedState = MobileState(app, prefsName)
                    assertEquals(LayoutChartRef(phoneLayoutId, "1"), restartedState.activeLayout)
                    sync = DeviceSync(app, restartedState, link, folder)
                    sync.start {}
                }
                settle("reopened offline after restart") {
                    sync.layouts.any { it.title == "Desk Mobile" } && sync.layouts.any { it.title == "Phone Desk" }
                }
                val offlineSpy = loadDrawingsSync("YAHOO:SPY", phoneLayoutId, "1")
                assertEquals(2, offlineSpy.items.size)
                assertEquals(
                    501.25,
                    offlineSpy.items.single { it.drawing.geometryKind == "horizontal_line" }.drawing.anchors().single().price,
                    1e-6
                )
                assertEquals(
                    "Phone canvas note",
                    offlineSpy.items.single { it.drawing.geometryKind == "leader" }.drawing.text
                )
            }

            // Reconnect and sync all offline layout + drawing edits to PC!
            link.live = true
            main {
                link.listener!!()
                sync.setPaused(false)
                sync.refresh()
            }
            settle("synced all layouts and drawings to PC") { sync.issue == null && sync.lastSync > 0 }
            until("PC received Desk Mobile (with Desktop title & EMA 41 intact) + Phone Desk") {
                val summary = lab("workspace=read-layouts-summary")
                summary.contains("Desk Mobile[57:SPY::Desktop title:41,58:NVDA:15m::20]") &&
                    summary.contains("$phoneLayoutId=Phone Desk[1:SPY:5m::20]")
            }
            until("PC received phone-created drawings, edits, lock, hide, move and delete") {
                val rows = lab("workspace=read-drawings-market")
                rows.contains("|YAHOO:SPY|layout:$phoneLayoutId|HorizontalLine|0|0|501.25|") &&
                    rows.contains("|YAHOO:SPY|global|Note|0|0|492.00|Phone canvas note") &&
                    rows.contains("|YAHOO:MSFT|global|Note|1|0|222.00|Edited on phone") &&
                    rows.contains("|YAHOO:MSFT|global|HorizontalLine|0|1|222.00|") &&
                    !rows.contains("|YAHOO:MSFT|global|Ray|")
            }

            // Measure storage (phone DB + side files + PC bytes) and verify byte-identical idle refresh!
            main { sync.close() }
            val dbFile = File(folder, "workspace.sqlite")
            val side = listOf("-journal", "-wal", "-shm").sumOf { File(dbFile.path + it).length() }
            val pcBytes = lab("workspace=bytes")
            report("workspace disk layouts ${dbFile.length()} $side $pcBytes")
            phone.link.hold(true)
            until("workspace link for idle check") { phone.view.workspaceAvailable && phone.view.peer != null }
            val peer = requireNotNull(phone.view.peer)
            val channel = Meter { request ->
                phone.link.exchange(peer, request).get(20, java.util.concurrent.TimeUnit.SECONDS)
            }
            WorkspaceDb(dbFile, peer).use { db ->
                val real = DirectWorkspace(db, channel)
                val stars = sync.state.favorites
                real.sync(stars, sync.state.delivery)
                channel.reset()
                val beforeIdle = dbFile.readBytes()
                real.sync(stars, sync.state.delivery)
                assertTrue(channel.sample("idle") < 1024)
                assertArrayEquals("idle check modified workspace database", beforeIdle, dbFile.readBytes())
            }
            report("workspace bytes ${dbFile.length()}")
        } finally {
            main {
                sync.close()
                pcClient?.close()
            }
            app.deleteSharedPreferences(prefsName)
            app.deleteSharedPreferences("lib-$prefsName")
            phone.link.hold(false)
        }
    }

    /** End-to-end usable synced templates, themes, drawing tool favorites, indicator
     * favorites, shared chart settings, local preference isolation, category toggles,
     * pause/resume, mid-session revocation, and full storage + wire measurements. */
    @androidx.test.filters.SdkSuppress(minSdkVersion = 29)
    @Test fun pairedTemplatesThemesFavoritesAndSettingsUi() {
        val app = runner.targetContext
        assumeTrue(app.applicationContext is com.sublogik.localcharts.OfflineApp)
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val folder = File(root, "templates-settings-ui")
        val prefsName = "templates-settings-ui-" + UUID.randomUUID()
        val link = WorkspaceEndpoint(phone)
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        command("allow")
        command("drawings")
        command("templates")
        command("settings")

        // Pre-populate strictly device-local preferences before syncing.
        val initialState = MobileState(app, prefsName).apply {
            themeMode = ThemeMode.DARK
            handPreference = com.sublogik.localcharts.model.HandPreference.LEFT
            colorBlindSafe = true
            preferred = Instrument.BINANCE
            knownFallback = false
        }
        var sync = DeviceSync(app, initialState, link, folder)
        fun settle(what: String, ready: () -> Boolean = { true }) {
            until(what, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        fun dialogViews(): Sequence<View> = WindowInspector.getGlobalWindowViews().asReversed()
            .asSequence().filterIsInstance<ViewGroup>().flatMap { it.descendants }.filter { it.isShown }
        fun clickDialogText(text: String) {
            val match = dialogViews().first {
                it.contentDescription?.toString() == text || (it is TextView && it.text.toString() == text)
            }
            val target = generateSequence(match) { it.parent as? View }.first { it.isClickable }
            assertTrue("Clickable $text", target.isEnabled && target.performClick())
        }
        fun measureStorage(phase: String) {
            val dbFile = File(folder, "workspace.sqlite")
            val side = listOf("-journal", "-wal", "-shm").sumOf { File(dbFile.path + it).length() }
            val pcFull = lab("workspace=bytes-full")
            report("workspace storage $phase ${dbFile.length()} $side $pcFull")
        }
        var syncErr: DeviceSync.Problem? = null
        var createdChartTemplateId = ""
        try {
            main {
                sync.start {}
                sync.panel(true)
            }
            until("workspace link") { phone.view.workspaceAvailable }
            measureStorage("fresh")
            main { link.listener!!(); sync.preview() }
            settle("preview ready") { sync.review != null || sync.issue != null }
            assertNull(sync.issue)
            main { sync.confirm() }
            settle("initial sync with templates & settings") {
                sync.lastSync > 0 && sync.templates.size == 4 && sync.preferences?.appTheme != null
            }
            assertNull(sync.issue)
            measureStorage("steady")

            // Synced appTheme ("Light") applied automatically while device-local settings stayed intact!
            assertEquals(ThemeMode.LIGHT, sync.state.themeMode)
            assertEquals(com.sublogik.localcharts.model.HandPreference.LEFT, sync.state.handPreference)
            assertTrue(sync.state.colorBlindSafe)
            assertEquals(Instrument.BINANCE, sync.state.preferred)
            assertFalse(sync.state.knownFallback)

            // Switching to phone-only OUTDOOR stays local and never overwrites PC appTheme.
            main { sync.state.themeMode = ThemeMode.OUTDOOR }
            assertNull(WorkspaceSetting.desktopThemeName(ThemeMode.OUTDOOR))
            main { sync.refresh() }
            settle("outdoor stays local") { sync.issue == null && sync.lastSync > 0 }
            assertEquals(ThemeMode.OUTDOOR, sync.state.themeMode)
            assertTrue(lab("workspace=read-prefs-all").startsWith("Light|"))

            // Use real ChartScreen, TemplatesSheet, DrawingSheet, and showStudies UI!
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                lateinit var chartScreen: ChartScreen
                scenario.onActivity { host ->
                    chartScreen = ChartScreen(host, sync.state, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }.apply {
                        canEditDrawings = { true }
                        editDrawing = { change, done -> sync.editDrawing(change, done) { syncErr = it } }
                        syncedTemplates = { sync.templates }
                        syncedPreferences = { sync.preferences }
                        syncedFavoriteTools = { sync.favoriteTools }
                        syncedFavoriteIndicators = { sync.favoriteIndicators }
                        editTemplate = { change, done -> sync.editTemplate(change, done) { syncErr = it } }
                        editPreference = { change, done -> sync.editPreference(change, done) { syncErr = it } }
                        editToolFavorite = { change, done -> sync.editToolFavorite(change, done) { syncErr = it } }
                        editIndicatorFavorite = { change, done -> sync.editIndicatorFavorite(change, done) { syncErr = it } }
                        onThemeChanged = { mode ->
                            WorkspaceSetting.desktopThemeName(mode)?.let { name ->
                                sync.editPreference(PreferenceChange.SetAppTheme(sync.preferences?.appTheme, name)) { syncErr = it }
                            }
                        }
                    }
                    host.setContentView(chartScreen.root)
                }
                runner.waitForIdleSync()

                // 1. Switch theme to DARK via synced preference edit (as SettingsView / ChartOptions do).
                main {
                    sync.state.themeMode = ThemeMode.DARK
                    sync.editPreference(PreferenceChange.SetAppTheme(sync.preferences?.appTheme, "Dark")) { syncErr = it }
                }
                settle("appTheme staged Dark") { sync.preferences?.appTheme?.value == "Dark" || syncErr != null }
                assertNull(syncErr)

                // 2. Open TemplatesSheet -> apply Daily -> save new chart template "Phone Clean" -> rename Daily.
                scenario.onActivity {
                    sync.state.options = com.sublogik.localcharts.model.ChartOptions(
                        candles = false, volume = true, grid = false, events = false,
                        ema = 21, sma = 50, scalePriceOnly = true, countdown = false
                    )
                    chartScreen.openTemplates()
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    clickDialogText(host.getString(R.string.template_save_current))
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val input = dialogViews().filterIsInstance<android.widget.EditText>().first()
                    input.setText("Phone Clean")
                    clickDialogText(host.getString(R.string.save))
                }
                settle("Phone Clean template created") {
                    sync.templates.any { it.title == "Phone Clean" } || syncErr != null
                }
                assertNull(syncErr)
                val phoneClean = sync.templates.single { it.title == "Phone Clean" }
                createdChartTemplateId = phoneClean.idString

                // Set Phone Clean as default chart template & rename Daily -> Daily Mobile via TemplatesSheet!
                scenario.onActivity { chartScreen.openTemplates() }
                runner.waitForIdleSync()
                scenario.onActivity { clickDialogText("Phone Clean") }
                runner.waitForIdleSync()
                scenario.onActivity { host -> clickDialogText(host.getString(R.string.template_set_default)) }
                settle("default template set") {
                    sync.preferences?.defaultTemplateId == createdChartTemplateId || syncErr != null
                }
                assertNull(syncErr)

                scenario.onActivity { chartScreen.openTemplates() }
                runner.waitForIdleSync()
                scenario.onActivity { clickDialogText("Daily") }
                runner.waitForIdleSync()
                scenario.onActivity { host -> clickDialogText(host.getString(R.string.template_rename)) }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val input = dialogViews().filterIsInstance<android.widget.EditText>().first()
                    input.setText("Daily Mobile")
                    clickDialogText(host.getString(R.string.save))
                }
                settle("Daily renamed to Daily Mobile") {
                    sync.templates.any { it.title == "Daily Mobile" } || syncErr != null
                }
                assertNull(syncErr)

                // Apply Daily Mobile onto chart -> restores candles=true, grid=true while keeping EMA 21!
                scenario.onActivity { chartScreen.openTemplates() }
                runner.waitForIdleSync()
                scenario.onActivity { clickDialogText("Daily Mobile") }
                runner.waitForIdleSync()
                scenario.onActivity { host -> clickDialogText(host.getString(R.string.template_apply)) }
                runner.waitForIdleSync()
                assertTrue(sync.state.options.candles)
                assertTrue(sync.state.options.grid)
                assertEquals(21, sync.state.options.ema)

                // 3. Open DrawingSheet -> star HorizontalLine & unstar Note -> verify cursor:Cross stays intact!
                val msftArt = java.util.concurrent.atomic.AtomicReference<WorkspaceArtwork.ChartArtwork>()
                val latch = java.util.concurrent.CountDownLatch(1)
                main { sync.loadDrawings("YAHOO:MSFT", null, null) { msftArt.set(it); latch.countDown() } }
                assertTrue(latch.await(10, java.util.concurrent.TimeUnit.SECONDS))
                scenario.onActivity {
                    chartScreen.setDrawings(msftArt.get())
                    chartScreen.openDrawings()
                }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    val addHline = host.getString(R.string.favorite_tool_add, host.getString(R.string.drawing_tool_hline))
                    clickDialogText(addHline)
                }
                settle("HorizontalLine starred") {
                    PhoneDrawingTool.HORIZONTAL_LINE in (sync.favoriteTools ?: return@settle false) || syncErr != null
                }
                assertNull(syncErr)
                scenario.onActivity { host ->
                    val remNote = host.getString(R.string.favorite_tool_remove, host.getString(R.string.drawing_tool_note))
                    clickDialogText(remNote)
                }
                settle("Note unstarred") {
                    PhoneDrawingTool.NOTE !in (sync.favoriteTools ?: return@settle false) || syncErr != null
                }
                assertNull(syncErr)
                assertTrue("cursor:Cross" in sync.favoriteTools!!.items)

                // Also apply synced Notes drawing template to a drawing and create a Phone Note Style template!
                val notesTpl = sync.templates.single { it.isDrawing && it.title == "Notes" }
                val noteDrawing = msftArt.get().items.single { it.drawing.text == "Local note\nTwo lines" }
                val restyled = notesTpl.applyToDrawing(noteDrawing.drawing)
                assertEquals("Follow up", restyled.text)
                val phoneNoteTpl = WorkspaceTemplate.createDrawingTemplate("Phone Note Style", restyled)
                main {
                    sync.editDrawing(DrawingChange.Replace(noteDrawing, restyled)) { syncErr = it }
                    sync.editTemplate(TemplateChange.Create(phoneNoteTpl)) { syncErr = it }
                }
                settle("drawing template applied and saved") {
                    sync.templates.any { it.title == "Phone Note Style" } || syncErr != null
                }
                assertNull(syncErr)

                // 4. Open showStudies -> star EMA & Volume via real star buttons, confirm desktop RSI displayed!
                scenario.onActivity { chartScreen.settings(showStudies = true) }
                runner.waitForIdleSync()
                scenario.onActivity { host ->
                    assertTrue(dialogViews().filterIsInstance<TextView>().any { it.text.toString().contains("RSI") })
                    val addEma = host.getString(R.string.favorite_indicator_add, host.getString(R.string.ema))
                    clickDialogText(addEma)
                }
                settle("EMA starred") {
                    SyncedFavoriteIndicators.KEY_EMA in (sync.favoriteIndicators ?: return@settle false) || syncErr != null
                }
                assertNull(syncErr)
                scenario.onActivity { host ->
                    val addVol = host.getString(R.string.favorite_indicator_add, host.getString(R.string.volume))
                    clickDialogText(addVol)
                }
                settle("Volume starred") {
                    SyncedFavoriteIndicators.KEY_VOLUME in (sync.favoriteIndicators ?: return@settle false) || syncErr != null
                }
                assertNull(syncErr)
                assertTrue("bundled:rsi" in sync.favoriteIndicators!!.items)
            }

            // 5. Pause + concurrent desktop favorite edits + full offline restart + reconnect!
            main { sync.setPaused(true) }
            measureStorage("offline")
            command("edit-favs-pc")
            main { sync.close() }
            link.live = false
            main {
                sync = DeviceSync(app, MobileState(app, prefsName), link, folder)
                sync.start {}
            }
            settle("reopened offline after restart") {
                sync.templates.any { it.title == "Phone Clean" } &&
                    sync.templates.any { it.title == "Daily Mobile" } &&
                    sync.templates.any { it.title == "Phone Note Style" } &&
                    PhoneDrawingTool.HORIZONTAL_LINE in sync.favoriteTools!!
            }
            link.live = true
            main {
                link.listener!!()
                sync.setPaused(false)
                sync.refresh()
            }
            settle("synced templates, themes, and favorites to PC") { sync.issue == null && sync.lastSync > 0 }
            until("PC received all template, theme, and merged favorite edits intact") {
                val tpls = lab("workspace=read-templates-all")
                val prefs = lab("workspace=read-prefs-all")
                tpls.contains("chart_template:9007199254741999:Daily Mobile:Price:") &&
                    tpls.contains("chart_template:$createdChartTemplateId:Phone Clean::line:false") &&
                    tpls.contains("drawing_template:") && tpls.contains(":Phone Note Style:Note:Follow up") &&
                    prefs.startsWith("Dark|$createdChartTemplateId|") &&
                    prefs.contains("cursor:Cross") && prefs.contains("FibRetracement") && prefs.contains("HorizontalLine") &&
                    !prefs.split('|')[2].split(',').contains("Note") &&
                    prefs.contains("bundled:rsi") && prefs.contains("native:bollinger") &&
                    prefs.contains("native:ema") && prefs.contains("native:volume") &&
                    prefs.endsWith("|private|true")
            }
            measureStorage("recovered")

            // 6. Category toggle: disable Preferences -> phone hides preferences while keeping templates!
            command("cat-prefs-off")
            main { sync.refresh() }
            settle("preferences category disabled") {
                sync.preferences?.sharingPreferences == false && sync.favoriteTools == null && sync.templates.isNotEmpty()
            }
            command("cat-prefs-on")
            main { sync.refresh() }
            settle("preferences category restored") {
                sync.preferences?.sharingPreferences == true && sync.favoriteTools != null && sync.favoriteIndicators != null
            }

            // Measure idle byte-identity BEFORE revocation while phone is actively enrolled.
            main { sync.close() }
            val dbFile = File(folder, "workspace.sqlite")
            val peer = requireNotNull(phone.view.peer)
            val channel = Meter { req -> phone.link.exchange(peer, req).get(20, java.util.concurrent.TimeUnit.SECONDS) }
            WorkspaceDb(dbFile, peer).use { db ->
                val real = DirectWorkspace(db, channel)
                val stars = MobileState(app, prefsName).favorites
                real.sync(stars, MobileState(app, prefsName).delivery)
                channel.reset()
                val beforeIdle = dbFile.readBytes()
                real.sync(stars, MobileState(app, prefsName).delivery)
                assertTrue(channel.sample("idle") < 1024)
                assertArrayEquals("idle check modified workspace database", beforeIdle, dbFile.readBytes())
            }
            measureStorage("idle")

            // 7. Mid-session revocation immediately blocks sync while ordinary chart link stays usable!
            main {
                sync = DeviceSync(app, MobileState(app, prefsName), link, folder)
                sync.start {}
            }
            settle("reopened before revocation") { sync.templates.isNotEmpty() }
            command("revoke")
            main { sync.refresh() }
            settle("revoked mid-session") { sync.issue == DeviceSync.Problem.APPROVAL }
            val chart = share("AAPL")
            phone.link.display(listOf(chart))
            until("chart stream still works after workspace revocation") { phone.note(chart) == Say.LIVE }
        } finally {
            main { sync.close() }
            app.deleteSharedPreferences(prefsName)
            phone.link.hold(false)
        }
    }

    /** Full DIRECT-SYNC.md two-phone acceptance check over real TLS links to the real PC host:
     * two distinct paired phones (Phone A + Phone B) edit watchlists, Favorites, drawings
     * (including edit vs delete on the same drawing), templates, and tool favorites offline
     * while the PC also edits concurrently, then reconnect in BOTH orders (A then B, and B then A). */
    @Test fun pairedTwoPhonesConcurrentSyncBothOrders() {
        val app = runner.targetContext
        assumeTrue(app.applicationContext is com.sublogik.localcharts.OfflineApp)
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun main(block: () -> Unit) = runner.runOnMainSync(block)

        for (order in listOf(listOf("A", "B"), listOf("B", "A"))) {
            freshWorkspace()
            val phoneA = phone("two-a-${order[0]}").add()
            phoneA.link.cancelPairing()
            val phoneB = phone("two-b-${order[0]}").add()
            phoneB.link.cancelPairing()
            command("allow")
            command("list")
            command("drawings")
            command("templates")
            command("settings")

            val folderA = File(root, "two-a-${order[0]}")
            val folderB = File(root, "two-b-${order[0]}")
            val prefsA = "two-a-${order[0]}-" + UUID.randomUUID()
            val prefsB = "two-b-${order[0]}-" + UUID.randomUUID()
            val linkA = WorkspaceEndpoint(phoneA)
            val linkB = WorkspaceEndpoint(phoneB)
            val syncA = DeviceSync(app, MobileState(app, prefsA), linkA, folderA)
            val syncB = DeviceSync(app, MobileState(app, prefsB), linkB, folderB)

            fun settle(s: DeviceSync, what: String, ready: () -> Boolean = { true }) {
                until("$order $what", 25_000) {
                    var ok = false
                    main { ok = !s.busy && ready() }
                    ok
                }
            }
            fun loadMsft(s: DeviceSync): WorkspaceArtwork.ChartArtwork {
                val box = java.util.concurrent.atomic.AtomicReference<WorkspaceArtwork.ChartArtwork>()
                val latch = java.util.concurrent.CountDownLatch(1)
                main { s.loadDrawings("YAHOO:MSFT", null, null) { box.set(it); latch.countDown() } }
                assertTrue(latch.await(10, java.util.concurrent.TimeUnit.SECONDS))
                return requireNotNull(box.get())
            }

            try {
                for ((s, l, p) in listOf(Triple(syncA, linkA, phoneA), Triple(syncB, linkB, phoneB))) {
                    main { s.start {}; s.panel(true) }
                    until("link ready") { p.view.workspaceAvailable }
                    main { l.listener!!(); s.preview() }
                    settle(s, "preview") { s.review != null || s.issue != null }
                    assertNull(s.issue)
                    main { s.confirm() }
                    settle(s, "initial sync") {
                        s.lastSync > 0 && s.lists.size == 1 && s.templates.size == 4 && s.favoriteTools != null
                    }
                    main { s.panel(false) }
                }

                val noteA = loadMsft(syncA).items.single { it.drawing.text == "Local note\nTwo lines" }
                val noteB = loadMsft(syncB).items.single { it.drawing.text == "Local note\nTwo lines" }
                val dailyA = syncA.templates.single { it.title == "Daily" }

                // Disconnect BOTH phones and perform concurrent offline edits on A, B, and PC!
                linkA.live = false
                linkB.live = false
                main { linkA.listener!!(); linkB.listener!!() }
                var errA: DeviceSync.Problem? = null
                var errB: DeviceSync.Problem? = null

                // Phone A: +QQQ Favorites, +NVDA Research, EDIT Note text, rename Daily -> Daily A, star HorizontalLine.
                main {
                    syncA.state.addFavorites(listOf(Instrument("YAHOO", "QQQ")))
                    syncA.editList(ListChange(syncA.lists.single(), add = listOf(Instrument("YAHOO", "NVDA")))) { errA = it }
                    syncA.editDrawing(DrawingChange.Replace(noteA, noteA.drawing.withText("Phone A offline edit"))) { errA = it }
                    syncA.editTemplate(TemplateChange.Replace(dailyA, dailyA.renamed("Daily A"))) { errA = it }
                    syncA.editToolFavorite(ToolFavoriteChange(syncA.favoriteTools!!, PhoneDrawingTool.HORIZONTAL_LINE, true)) { errA = it }
                }
                settle(syncA, "A offline edits staged") {
                    syncA.templates.any { it.title == "Daily A" } &&
                        PhoneDrawingTool.HORIZONTAL_LINE in syncA.favoriteTools!! || errA != null
                }
                assertNull(errA)

                // Phone B: +TSLA Favorites, +AAPL Research, DELETE same Note, add SPY HLine, star TrendLine.
                val bDrawing = WorkspaceDrawing.create(
                    PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", null, 10L,
                    listOf(DrawingAnchor(1_700_000_000_000L, 512.5))
                )
                main {
                    syncB.state.addFavorites(listOf(Instrument("YAHOO", "TSLA")))
                    syncB.editList(ListChange(syncB.lists.single(), add = listOf(Instrument("YAHOO", "AAPL")))) { errB = it }
                    syncB.editDrawing(DrawingChange.Replace(noteB, null)) { errB = it }
                    syncB.editDrawing(DrawingChange.Add(bDrawing)) { errB = it }
                    syncB.editToolFavorite(ToolFavoriteChange(syncB.favoriteTools!!, PhoneDrawingTool.TREND_LINE, true)) { errB = it }
                }
                settle(syncB, "B offline edits staged") {
                    PhoneDrawingTool.TREND_LINE in syncB.favoriteTools!! || errB != null
                }
                assertNull(errB)

                // PC concurrently edits Favorites (+MSFT) and drawing.favorites (+FibRetracement)!
                command("edit")
                command("edit-favs-pc")

                // Reconnect in the order under test!
                if (order[0] == "A") {
                    // A reconnects first -> commits edit on Note, Daily A, NVDA, QQQ, HorizontalLine.
                    linkA.live = true
                    main { linkA.listener!!(); syncA.refresh() }
                    settle(syncA, "A synced first") { syncA.issue == null && syncA.lastSync > 0 }

                    // B reconnects second -> hits CONFLICT on stale Note delete (because A edited Note).
                    // B recovers cleanly via discardConflicts() (keeping SPY HLine, AAPL, TSLA, TrendLine!),
                    // observes A's updated Note, confirms its delete against the fresh tag, and resyncs!
                    linkB.live = true
                    main { linkB.listener!!(); syncB.refresh() }
                    settle(syncB, "B conflict surfaced") {
                        syncB.problem == DeviceSync.Problem.CONFLICT
                    }
                    val vBeforeDiscardB = syncB.artworkVersion
                    main { syncB.discardConflicts() }
                    settle(syncB, "B discarded stale conflict draft") { syncB.artworkVersion > vBeforeDiscardB }
                    val freshNoteB = loadMsft(syncB).items.single { it.drawing.name == noteB.drawing.name }
                    assertEquals("Phone A offline edit", freshNoteB.drawing.text)
                    val vBeforeDeleteB = syncB.artworkVersion
                    main { syncB.editDrawing(DrawingChange.Replace(freshNoteB, null)) { errB = it } }
                    settle(syncB, "B re-applied delete") { syncB.artworkVersion > vBeforeDeleteB || errB != null }
                    assertNull(errB)
                    main { syncB.refresh() }
                    settle(syncB, "B synced after conflict recovery") { syncB.issue == null && syncB.lastSync > 0 }
                    // A pulls B's updates.
                    main { syncA.refresh() }
                    settle(syncA, "A pulled B updates") { syncA.issue == null && syncA.lastSync > 0 }
                } else {
                    // B reconnects first -> DELETES Note, commits SPY HLine, AAPL, TSLA, TrendLine.
                    linkB.live = true
                    main { linkB.listener!!(); syncB.refresh() }
                    settle(syncB, "B synced first") { syncB.issue == null && syncB.lastSync > 0 }

                    // A reconnects second -> hits CONFLICT because Note was deleted on B!
                    // A recovers via discardConflicts() -> drops ONLY the stale edit to deleted Note
                    // (never resurrects Note!), keeps Daily A / NVDA / QQQ / HorizontalLine, and syncs cleanly!
                    linkA.live = true
                    main { linkA.listener!!(); syncA.refresh() }
                    settle(syncA, "A conflict on deleted Note") {
                        syncA.problem == DeviceSync.Problem.CONFLICT
                    }
                    val vBeforeDiscardA = syncA.artworkVersion
                    main { syncA.discardConflicts() }
                    settle(syncA, "A discarded stale Note edit") { syncA.artworkVersion > vBeforeDiscardA }
                    main { syncA.refresh() }
                    settle(syncA, "A synced remaining edits without resurrecting Note") {
                        syncA.issue == null && syncA.lastSync > 0
                    }
                    main { syncB.refresh() }
                    settle(syncB, "B pulled A updates") { syncB.issue == null && syncB.lastSync > 0 }
                    assertTrue(loadMsft(syncA).items.none { it.drawing.name == noteA.drawing.name })
                    assertEquals(setOf("AMD", "AAPL", "NVDA"), syncA.lists.single().symbols.map { it.symbol }.toSet())
                }

                // Final convergence verification on PC + Phone B:
                // - Deleted Note NEVER resurrected!
                // - B's SPY drawing, A's Daily A rename, merged Research (AMD, AAPL, NVDA),
                //   merged Favorites (MSFT, QQQ, TSLA), and merged drawing.favorites all present!
                until("PC converged with both phones in order $order") {
                    val drawings = lab("workspace=read-drawings-market")
                    val list = lab("workspace=read-list")
                    val stars = lab("workspace=stars")
                    val tpls = lab("workspace=read-templates-all")
                    val prefs = lab("workspace=read-prefs-all")
                    !drawings.contains("|YAHOO:MSFT|global|Note|") &&
                        drawings.contains("|YAHOO:SPY|global|HorizontalLine|") &&
                        list.contains("AMD") && list.contains("AAPL") && list.contains("NVDA") &&
                        stars.contains("MSFT") && stars.contains("QQQ") && stars.contains("TSLA") &&
                        tpls.contains("Daily A") &&
                        prefs.contains("cursor:Cross") && prefs.contains("FibRetracement") &&
                        prefs.contains("HorizontalLine") && prefs.contains("TrendLine")
                }
                assertTrue(loadMsft(syncB).items.none { it.drawing.name == noteB.drawing.name })
                assertEquals(setOf("AMD", "AAPL", "NVDA"), syncB.lists.single().symbols.map { it.symbol }.toSet())
                assertTrue(syncB.templates.any { it.title == "Daily A" })
            } finally {
                main {
                    syncA.close()
                    syncB.close()
                }
                app.deleteSharedPreferences(prefsA)
                app.deleteSharedPreferences(prefsB)
                phoneA.link.hold(false)
                phoneB.link.hold(false)
                lab("remove")
            }
        }
    }

    /** Simulated upgrade from a legacy Android sync marker: proves zero legacy transport
     * starts, zero storage picker prompts, zero workspace requests, zero files written,
     * ordinary chart access keeps working, and all local data stays 100% intact. */
    @androidx.test.filters.SdkSuppress(minSdkVersion = 29)
    @Test fun legacyWorkspaceUpgradePreservesLocalDataAndPromptsNothing() {
        val app = runner.targetContext
        assumeTrue(app.applicationContext is com.sublogik.localcharts.OfflineApp)
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val folder = File(root, "legacy-upgrade")
        val prefsName = "legacy-upgrade-" + UUID.randomUUID()
        val libName = "legacy-lib-" + UUID.randomUUID()
        val link = WorkspaceEndpoint(phone)
        val localStars = listOf(Instrument("YAHOO", "SPY"), Instrument("YAHOO", "QQQ"))
        val localOptions = com.sublogik.localcharts.model.ChartOptions(candles = false, ema = 21, grid = false)
        val store = MobileState(app, prefsName).apply {
            favorites = localStars
            options = localOptions
            themeMode = ThemeMode.LIGHT
            install("folder:/storage/emulated/0/OldLocalCharts", null, null)
        }
        val library = LayoutLibrary(app, libName)
        library.open(com.sublogik.localcharts.model.ChartLayout("phone.seed", "Keep Layout", listOf(LayoutSlot(Instrument("YAHOO", "AAPL"), "15m"))))
        assertTrue(library.saveCopy("Keep Layout"))
        val sync = DeviceSync(app, store, link, folder)

        try {
            ActivityScenario.launch(MainActivity::class.java).use { scenario ->
                lateinit var panel: DevicePanel
                scenario.onActivity { host ->
                    panel = DevicePanel(host, sync, { error("Should not re-pair") }, {})
                    sync.start(onStatus = { panel.render() }) {}
                    panel.show()
                }
                runner.waitForIdleSync()
                scenario.onActivity {
                    assertEquals(DeviceSync.Problem.LEGACY, sync.issue)
                    assertFalse(sync.paired)
                    val views = WindowInspector.getGlobalWindowViews().asReversed()
                        .filterIsInstance<ViewGroup>().flatMap { it.descendants.toList() }
                        .filterIsInstance<TextView>().filter { it.isShown }.map { it.text.toString() }
                    assertTrue(app.getString(R.string.sync_legacy) in views)
                    assertFalse(app.getString(R.string.sync_check) in views)
                    assertFalse(app.getString(R.string.sync_confirm) in views)
                    // Attempting preview/refresh on legacy profile does nothing.
                    sync.preview()
                    sync.refresh()
                    panel.close()
                }
            }
            assertEquals(0, link.requests.get())
            assertFalse(folder.exists())
            // Ordinary paired chart streaming stays completely independent and working.
            val chart = share("AAPL")
            phone.link.display(listOf(chart))
            until("ordinary chart works on legacy sync profile") { phone.note(chart) == Say.LIVE }
            // Local favorites, chart options, theme, and saved layouts are 100% preserved.
            val reopened = MobileState(app, prefsName)
            assertEquals("folder:/storage/emulated/0/OldLocalCharts", reopened.workspace)
            assertEquals(localStars, reopened.favorites)
            assertEquals(localOptions, reopened.options)
            assertEquals(ThemeMode.LIGHT, reopened.themeMode)
            assertEquals(1, LayoutLibrary(app, libName).local.size)
        } finally {
            runner.runOnMainSync { sync.close() }
            app.deleteSharedPreferences(prefsName)
            app.deleteSharedPreferences(libName)
            phone.link.hold(false)
        }
    }

    /** Regression suite for verifier findings:
     * 1. Phone-only ThemeMode.OUTDOOR survives both initial sync and later desktop appTheme changes.
     * 2. discardConflicts() drops stale deleted named-watchlist (`list:*`) drafts without resurrecting them.
     * 3. Fault::Newer on private script:* in indicatorPicker.favorites never discards concurrent drawing.favorites edits.
     * 4. Tombstoned singleton setting (`chart.defaultTemplate`) can be set again on phone. */
    @Test fun pairedSyncEdgeCasesOutdoorListConflictPrivateScriptAndTombstoneSetting() {
        val app = runner.targetContext
        assumeTrue(app.applicationContext is com.sublogik.localcharts.OfflineApp)
        freshWorkspace()
        val phone = phone().add()
        phone.link.cancelPairing()
        val folder = File(root, "edge-cases")
        val prefsName = "edge-cases-" + UUID.randomUUID()
        val link = WorkspaceEndpoint(phone)
        fun command(action: String) = assertEquals("ok", lab("workspace=$action"))
        fun main(block: () -> Unit) = runner.runOnMainSync(block)
        command("allow")
        command("list")
        command("templates")
        command("settings")

        // 1a. Phone starts in OUTDOOR before initial sync -> PC's "Light" must NOT overwrite OUTDOOR!
        val state = MobileState(app, prefsName).apply { themeMode = ThemeMode.OUTDOOR }
        val sync = DeviceSync(app, state, link, folder)
        fun settle(what: String, ready: () -> Boolean = { true }) {
            until(what, 20_000) {
                var ok = false
                main { ok = !sync.busy && ready() }
                ok
            }
        }
        var editErr: DeviceSync.Problem? = null
        try {
            main { sync.start {}; sync.panel(true) }
            until("workspace link") { phone.view.workspaceAvailable }
            main { link.listener!!(); sync.preview() }
            settle("preview ready") { sync.review != null || sync.issue != null }
            main { sync.confirm() }
            settle("initial sync") {
                sync.lastSync > 0 && sync.lists.size == 1 && sync.preferences?.appTheme?.value == "Light"
            }
            assertEquals(ThemeMode.OUTDOOR, sync.state.themeMode)

            // 1b. PC changes appTheme to "Dark" while phone is in OUTDOOR -> STILL stays OUTDOOR!
            command("theme-dark")
            main { sync.refresh() }
            settle("PC theme changed to Dark") {
                sync.preferences?.appTheme?.value == "Dark" && sync.issue == null
            }
            assertEquals(ThemeMode.OUTDOOR, sync.state.themeMode)

            // 2. Named watchlist offline edit vs PC deletion -> CONFLICT -> discardConflicts() unblocks cleanly!
            val research = sync.lists.single()
            main {
                sync.setPaused(true)
                sync.editList(ListChange(research, add = listOf(Instrument("YAHOO", "NVDA")))) { editErr = it }
            }
            settle("list edit staged") {
                sync.lists.single().symbols.any { it.symbol == "NVDA" } || editErr != null
            }
            assertNull(editErr)
            command("drop-list")
            main {
                sync.setPaused(false)
                sync.refresh()
            }
            settle("list delete conflict surfaced") { sync.problem == DeviceSync.Problem.CONFLICT }
            main { sync.discardConflicts() }
            settle("stale list draft discarded") { sync.lists.isEmpty() }
            main { sync.refresh() }
            settle("sync healthy after list conflict discard") { sync.issue == null && sync.lastSync > 0 }
            assertEquals("absent", lab("workspace=read-list"))

            // 3. Private script:* in indicatorPicker.favorites + concurrent drawing.favorites edit:
            //    drawing.favorites MUST commit cleanly while only fav:indicator is discarded!
            command("private-indicator-fav")
            main { sync.refresh() }
            settle("private indicator fav synced") { sync.issue == null && sync.lastSync > 0 }
            main {
                sync.setPaused(true)
                sync.editToolFavorite(ToolFavoriteChange(sync.favoriteTools!!, PhoneDrawingTool.HORIZONTAL_LINE, true)) { editErr = it }
                sync.editIndicatorFavorite(IndicatorFavoriteChange(sync.favoriteIndicators!!, SyncedFavoriteIndicators.KEY_EMA, true)) { editErr = it }
            }
            settle("both favorite deltas staged") {
                PhoneDrawingTool.HORIZONTAL_LINE in sync.favoriteTools!! &&
                    SyncedFavoriteIndicators.KEY_EMA in sync.favoriteIndicators!! || editErr != null
            }
            assertNull(editErr)
            main {
                sync.setPaused(false)
                sync.refresh()
            }
            // drawing.favorites commits first; indicatorPicker.favorites hits Fault::Newer -> CONFLICT (discarded).
            settle("private script refusal handled") { sync.problem == DeviceSync.Problem.CONFLICT }
            main { sync.refresh() }
            settle("sync unwedged after private script refusal") { sync.issue == null && sync.lastSync > 0 }
            until("PC kept valid HorizontalLine drawing favorite and intact private script indicator favorite") {
                val prefs = lab("workspace=read-prefs-all")
                val parts = prefs.split('|')
                parts.size >= 4 &&
                    "HorizontalLine" in parts[2].split(',') &&
                    "script:private" in parts[3].split(',') &&
                    "native:ema" !in parts[3].split(',')
            }

            // 4. Tombstoned singleton setting (`chart.defaultTemplate`): PC clears it -> phone re-sets it cleanly!
            command("clear-default-template")
            main { sync.refresh() }
            settle("default template cleared tombstone received") {
                sync.preferences?.defaultTemplate == null && sync.issue == null
            }
            main {
                sync.editPreference(PreferenceChange.SetDefaultTemplate(null, 9_007_199_254_741_999L)) { editErr = it }
            }
            settle("default template re-staged over tombstone") {
                sync.preferences?.defaultTemplateId == "9007199254741999" || editErr != null
            }
            assertNull(editErr)
            main { sync.refresh() }
            settle("default template re-created on PC") { sync.issue == null && sync.lastSync > 0 }
            until("PC received recreated chart.defaultTemplate") {
                lab("workspace=read-prefs-all").split('|')[1] == "9007199254741999"
            }
        } finally {
            main { sync.close() }
            app.deleteSharedPreferences(prefsName)
            phone.link.hold(false)
        }
    }

    @Test fun everyWayThatPairingEnds() {
        val phone = phone()
        phone.add()
        assertEquals(1, view().getJSONArray("phones").length())
        phone.link.remove {}
        until("removed") { !phone.view.paired }
        lab("remove")

        val code = lab("code=$HOST")
        assertEquals("refused", Pairing.Result.NOT_ALLOWED, phone.ends(code) {
            until("the PC asks") { view().getString("code") == "asking" }
            Thread.sleep(4_100)
            lab("deny")
        })
        assertEquals("used", Pairing.Result.DEAD, phone.ends(code))
        val old = lab("code=$HOST")
        lab("code=$HOST")
        assertEquals("replaced", Pairing.Result.DEAD, phone.ends(old))
        lab("endcode")
        val gone = lab("code=$HOST")
        lab("close")
        assertEquals("the app is not open", Pairing.Result.UNREACHABLE, phone.ends(gone))
        assertFalse(phone.view.paired)
    }

    @Test fun anotherCertificateIsSentNothing() {
        val phone = phone().add()
        phone.link.hold(true)
        until("connected") { phone.view.phase == Phase.OPEN }
        lab("close"); lab("identity"); lab("open")
        val code = lab("code=$HOST")
        val wrong = code.split('.').toMutableList().also { it[2] = PairingCode.write(ByteArray(32) { 1 }) }.joinToString(".")
        until("not found") { phone.view.trouble != null && phone.view.phase == Phase.WAITING }
        Thread.sleep(4_000)
        assertNotEquals(Phase.OPEN, phone.view.phase)
        assertEquals(Pairing.Result.OTHER, phone("two").ends(wrong))
        assertEquals("the PC never saw a request with the code", "waiting", view().getString("code"))
    }

    @Test fun eightChartsAtEverySpeed() {
        var phone = phone().add()
        for (delay in listOf(0, 60, 520)) {
            for (saved in listOf(false, true)) {
                // The app as it starts: nothing in memory, and candles on the storage or not.
                phone.link.foreground(false)
                until("closed", 20_000) { phone.view.phase == Phase.ASLEEP }
                line("delay=$delay")
                val written = java.util.concurrent.CountDownLatch(1)
                phone.disk.execute(written::countDown)
                written.await()
                phone = phone()
                if (!saved) phone.shelf.wipe()
                until("loaded") { phone.view.paired }
                val before = line("bytes").split(' ').map(String::toLong)
                val from = SystemClock.elapsedRealtime()
                phone.link.display(eight)
                until("eight live charts", 20_000) { phone.lives.size == 8 }
                val after = line("bytes").split(' ').map(String::toLong)
                report("delay $delay ms, ${if (saved) "with" else "without"} saved candles: first candles ${phone.firsts.values.min() - from} ms, " +
                    "8 charts live ${phone.lives.values.max() - from} ms, ${(after[0] - before[0]) / 1024} KB in, " +
                    "${(after[1] - before[1]) / 1024} KB out, ${after[2] - before[2]} connection")
                assertEquals("one connection", 1L, after[2] - before[2])
                if (phone.lives.values.max() - from > 4_000) report("slow, from ${from % 1_000_000}: ${phone.told}")
                Thread.sleep(300)
            }
            phone.told.clear()
            line("cut")
            val back = until("lost") { eight.all { phone.note(it) != Say.LIVE } } + until("back", 15_000) { eight.all { phone.note(it) == Say.LIVE } }
            report("delay $delay ms: live again $back ms after the connection broke")
            if (back > 5_000) report("slow: ${phone.told}")
        }
        for (series in eight) {
            val truth = JSONArray(lab("candles=${series.instrument.symbol};${series.interval.wire};${series.shown.wire}"))
            val times = (0 until truth.length()).associate { truth.getJSONArray(it).let { row -> row.getLong(0) / 1000 to row.getDouble(1) } }
            val held = phone.bars(series)
            assertTrue(series.key, held.size >= 300)
            // The PC sends prices with fewer digits than the market made up.
            for (bar in held.dropLast(1)) assertEquals(series.key, times.getValue(bar.time), bar.open, 0.006)
        }
    }

    /** The night of the exchanges is not the one with every venue, and the PC says what the market is. */
    @Test fun theExchangesNightAndTheNameComeFromThePc() {
        val phone = phone().add()
        val told = ConcurrentHashMap<String, About>()
        phone.link.told = { symbol, about -> if (about.name != null) told[symbol] = about }
        val nights = listOf(share("AAPL", hours = Hours.EXCHANGES), share("AAPL", hours = Hours.ALL))
        phone.link.display(nights)
        until("live") { nights.all { phone.note(it) == Say.LIVE } }
        assertEquals(listOf(Hours.EXCHANGES, Hours.ALL), nights.map { phone.shown[it.key]!!.hours })
        until("named") { nights.all { phone.shown[it.key]!!.history!!.venue == "NASDAQ" } }
        assertEquals("Apple Inc.", told["AAPL"]?.name)
        assertEquals(2, phone.shown[nights[0].key]!!.history!!.decimals)
        // The app as it starts again shows it before the PC answers.
        phone.link.foreground(false)
        until("closed", 20_000) { phone.view.phase == Phase.ASLEEP }
        val written = java.util.concurrent.CountDownLatch(1)
        phone.disk.execute(written::countDown)
        written.await()
        assertEquals("NASDAQ", phone.shelf.read(nights[0])!!.history.venue)
    }

    @Test fun thePcsAppClosesAndOpensAgain() {
        val phone = phone().add(HOST)
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        lab("close")
        until("said") { phone.note(chart) == Say.APP_CLOSED }
        assertTrue(phone.bars(chart).size >= 300)
        Thread.sleep(5_000)
        // The emulator can take longer than a phone waits to say that nothing listens on the computer.
        assertTrue("${phone.note(chart)}", phone.note(chart) in listOf(Say.APP_CLOSED, Say.UNREACHABLE))
        lab("open")
        report("live ${until("live again", 12_000) { phone.note(chart) == Say.LIVE }} ms after the PC's app opened")
    }

    @Test fun theGatewayAndIbkrComeAndGo() {
        val phone = phone().add()
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        for ((path, expected) in listOf("gateway=closed" to Say.GATEWAY_CLOSED, "gateway=signed_out" to Say.GATEWAY_SIGNED_OUT,
            "gateway=connected" to Say.LIVE, "taken=1" to Say.TAKEN, "taken=0" to Say.LIVE, "delayed=1" to Say.DELAYED,
            "delayed=0" to Say.LIVE, "silent=1" to Say.SILENT, "market=closed" to Say.SHUT, "market=" to Say.LAST, "market=open" to Say.SILENT,
            "silent=0" to Say.LIVE)) {
            lab(path)
            val ms = until(path, 75_000) { phone.note(chart) == expected }
            if (expected == Say.LIVE || expected == Say.TAKEN) report("$path: $expected after $ms ms")
            assertTrue("the candles stay", phone.bars(chart).size >= 300)
        }
    }

    @Test fun whatIbkrDoesNotHaveIsSaid() {
        val phone = phone().add()
        for ((fail, expected) in listOf("unknown" to Say.UNKNOWN_SYMBOL, "plan" to Say.NO_PERMISSION, "nodata" to Say.NO_DATA)) {
            lab("fail=$fail")
            val chart = share("Z$fail".uppercase())
            phone.link.display(listOf(chart))
            until(fail, 15_000) { phone.note(chart) == expected }
            lab("fail=")
            // The PC looks once a second. Asked again before that, it gives the answer it has.
            Thread.sleep(2_500)
            phone.link.display(listOf(chart), force = true)
            until("$fail is over", 75_000) { phone.note(chart) == Say.LIVE }
        }
        lab("fail=rate")
        val chart = share("ZRATE")
        phone.link.display(listOf(chart))
        until("waits") { phone.note(chart) == Say.PAUSED }
        lab("fail=")
        until("opens by itself", 90_000) { phone.note(chart) == Say.LIVE }
    }

    @Test fun pagesBackToTheStartAndDropsWhatASplitChanged() {
        val phone = phone().add()
        val chart = share("AAPL", Interval.FIVE)
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        var size = phone.bars(chart).size
        var pages = 0
        while (true) {
            phone.link.older(chart)
            until("asked") { phone.shown[chart.key]!!.older || phone.bars(chart).size > size }
            until("page") { !phone.shown[chart.key]!!.older }
            if (phone.bars(chart).size == size) break
            size = phone.bars(chart).size
            if (++pages > 8) break
            if (size >= 2_300) break
        }
        // One more for every five minutes that the lab has run.
        assertTrue("$size candles", size in 2_300..2_400)
        val bars = phone.bars(chart)
        assertTrue(bars.zipWithNext().all { (a, b) -> a.time < b.time })
        lab("split=0.5")
        lab("close"); lab("open")
        until("half the price", 20_000) { phone.note(chart) == Say.LIVE && phone.bars(chart).first().time != bars.first().time }
        assertTrue("no candle from before the split", phone.bars(chart).maxOf { it.high } < bars.minOf { it.low })
    }

    @Test fun searchesOnThePc() {
        val phone = phone().add()
        lab("slow=400")
        phone.link.hold(true)
        val got = mutableListOf<Pair<List<Found>?, Note?>>()
        phone.link.search("app") { items, why -> got.add(items to why) }
        until("open") { phone.view.phase == Phase.OPEN }
        phone.link.search("e-mini") { items, why -> got.add(items to why) }
        until("found") { got.isNotEmpty() }
        assertEquals(listOf("MESH7", "MES"), got.single().first!!.map { it.ticker })
        val future = got.single().first!!.first()
        assertEquals(listOf("Micro E-mini S&P 500", "CME", "USD", "2027-03-19"), listOf(future.name, future.exchange, future.currency, future.expiry))
    }

    @Test fun removedOnThePc() {
        val phone = phone().add()
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        lab("remove")
        until("said") { phone.note(chart) == Say.REFUSED }
        phone.link.foreground(false)
        phone.link.foreground(true)
        Thread.sleep(2_000)
        assertEquals("not asked again", Say.REFUSED, phone.note(chart))
        phone.add()
        until("live", 10_000) { phone.note(chart) == Say.LIVE }
    }

    @Test fun aNetworkThatSwallowsEverythingIsNoticed() {
        val phone = phone().add()
        val chart = share("AAPL")
        phone.link.display(listOf(chart))
        until("live") { phone.note(chart) == Say.LIVE }
        line("stall=1")
        until("no longer live", 26_000) { phone.note(chart) != Say.LIVE }
        line("stall=0")
        until("live again", 20_000) { phone.note(chart) == Say.LIVE }
        line("stall=1")
        phone.link.network(true, true)
        val noticed = until("noticed", 2_500) { phone.note(chart) != Say.LIVE }
        line("stall=0")
        report("a dead line noticed $noticed ms after the network changed, live " +
            "${until("live again", 20_000) { phone.note(chart) == Say.LIVE }} ms after it passed traffic again")
    }

    @Test fun theBackgroundIsSilent() {
        val phone = phone().add()
        phone.link.display(eight)
        until("live", 10_000) { eight.all { phone.note(it) == Say.LIVE } }
        val before = line("bytes").split(' ')[0].toLong()
        Thread.sleep(10_000)
        report("8 live charts: ${(line("bytes").split(' ')[0].toLong() - before) / 10} bytes a second in")
        phone.link.foreground(false)
        until("closed", 17_000) { phone.view.phase == Phase.ASLEEP }
        until("the PC knows") { !view().getJSONArray("phones").getJSONObject(0).getBoolean("connected") }
        val quiet = line("bytes")
        Thread.sleep(20_000)
        assertEquals("not a byte", quiet, line("bytes"))
        phone.link.foreground(true)
        until("live again", 10_000) { eight.all { phone.note(it) == Say.LIVE } }
        phone.link.foreground(false, now = true)
        until("closed at once when the screen is off", 500) { phone.view.phase == Phase.ASLEEP }
    }
}
