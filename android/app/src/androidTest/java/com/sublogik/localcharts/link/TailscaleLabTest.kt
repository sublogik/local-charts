package com.sublogik.localcharts.link

import android.os.Bundle
import android.os.SystemClock
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.link.tailnet.TailnetNode
import com.sublogik.localcharts.link.tailnet.TailnetNode.State
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.io.File
import java.io.IOException
import java.net.URI
import java.util.concurrent.Executors

/** The app's own Tailscale against a tailnet on the computer: `android/lab/tailnet`, beside the link's lab. There is
 * no account and nothing leaves the computer. Skipped without them. */
class TailscaleLabTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val app = runner.targetContext

    private fun until(what: String, ms: Long = 30_000, state: () -> Any? = { "" }, check: () -> Boolean): Long {
        val from = SystemClock.elapsedRealtime()
        while (!check()) {
            if (SystemClock.elapsedRealtime() - from > ms) throw AssertionError("not in time: $what; ${state()}")
            Thread.sleep(10)
        }
        return SystemClock.elapsedRealtime() - from
    }

    private fun report(text: String) = runner.sendStatus(0, Bundle().apply { putString("measured", text) })

    @Test fun signsInReachesThePcExpiresAndForgets() {
        assumeTrue("no lab", labWanted() && try { ask(31900, "open") == "ok" && ask(18080, "lab/ip").startsWith("100.") } catch (_: IOException) { false })
        for (path in listOf("remove", "gateway=connected", "taken=0", "silent=0", "market=open", "fail=")) ask(31900, path)
        ask(18080, "lab/approval?off")
        val pc = ask(18080, "lab/ip")
        val loop = LinkThread()
        val disk = Executors.newSingleThreadExecutor()
        lateinit var link: PcLink
        val network = NetWatch(app) { up, changed -> link.network(up, changed) }
        val node = TailnetNode(app, network, "http://$HOST:18080")
        val dialer = Dialer(loop, node)
        val dir = File(app.noBackupFilesDir, "link")
        val shelf = LinkCache(File(app.cacheDir, "qa-tail-candles"))
        link = PcLink(loop, dialer, Vault(File(app.cacheDir, "qa-tail"), "qa.tail"), shelf, { disk.execute(it) }, { it() }, "test", { "Lab phone" })
        var page = ""
        var view = LinkView()
        var shown: QuoteState? = null
        val series = Series(Instrument("IBKR", "AAPL"), Interval.MINUTE)
        fun about() = "${node.current} ${view.phase} ${view.trouble} ${shown?.note}"
        fun signIn() {
            page = ""
            node.signIn()
            until("a page", state = ::about) { page.isNotEmpty() }
            // What the browser would do.
            assertTrue(page.startsWith("http://$HOST:18080/auth/"))
            ask(18080, "lab/seen?page=" + URI(page).path)
        }
        try {
            node.browse = { page = it }
            node.ready = link::tailnetChanged
            link.tailnetNeeded = node::need
            link.watcher = { view = it }
            link.sink = { shown = it }
            link.start(); network.start(); node.resume(); link.foreground(true)
            until("loaded") { view.phase == Phase.UNPAIRED }
            signIn()
            assertEquals(State.SIGNING_IN, node.current)
            assertEquals("true", ask(18080, "lab/ok"))
            report("signed in ${until("ready", state = ::about) { node.current == State.READY }} ms after the page was done")
            assertTrue("no logs, and nothing may connect to the phone", ask(18080, "lab/phones").contains("true true"))

            link.pair((PairingCode.read(ask(31900, "code=100.64.9.9")) as PairingCode.Read.Good).code)
            until("not found", state = ::about) { view.pairing?.result == Pairing.Result.UNREACHABLE }
            assertTrue("a PC of somebody else's tailnet", view.otherAccount)
            link.cancelPairing()

            link.display(listOf(series))
            link.pair((PairingCode.read(ask(31900, "code=$pc")) as PairingCode.Read.Good).code)
            until("the PC asks", state = ::about) { "asking" in ask(31900, "view") }
            ask(31900, "allow")
            until("live", state = ::about) { shown?.note?.say == Say.LIVE }
            assertTrue(view.tailscale)

            // The app comes back after the node has stopped.
            link.foreground(false); node.rest()
            until("asleep", 20_000) { view.phase == Phase.ASLEEP }
            until("stopped with the link", 2_000, ::about) { node.current == State.RESTING }
            val from = SystemClock.elapsedRealtime()
            node.resume(); link.foreground(true)
            until("live after a cold start", state = ::about) { shown?.note?.say == Say.LIVE }
            report("cold start of Tailscale: live after ${SystemClock.elapsedRealtime() - from} ms")

            ask(31900, "close")
            until("said", 40_000, ::about) { shown?.note?.say == Say.APP_CLOSED }
            ask(31900, "open")
            until("live", 40_000, ::about) { shown?.note?.say == Say.LIVE }

            // Nothing that Tailscale or the link keeps can be read in the files of the app.
            val files = listOf(app.dataDir).flatMap { it.walk().filter(File::isFile).toList() }
            for (file in files.filter { it.length() < 4_000_000 }) {
                val text = file.readBytes().toString(Charsets.ISO_8859_1)
                for (word in listOf("privkey:", "nodekey:", "nlpriv:", "machinekey", "\"Persist\"", pc)) {
                    assertFalse("${file.path} has $word", word in text)
                }
            }
            assertTrue(files.any { it.name == "node.bin" })

            ask(18080, "lab/expire")
            until("expired", 40_000, ::about) { node.current == State.EXPIRED }
            assertFalse(node.usable)
            signIn()
            ask(18080, "lab/ok")
            until("ready again", state = ::about) { node.current == State.READY }
            until("live again", 70_000, ::about) { shown?.note?.say == Say.LIVE }

            val done = java.util.concurrent.CountDownLatch(1)
            node.signOut { done.countDown() }
            assertTrue("marked before Tailscale is asked", File(dir, "tailnet.leaving").exists())
            assertTrue(done.await(20, java.util.concurrent.TimeUnit.SECONDS))
            assertEquals(State.OFF, node.current)
            assertFalse(File(dir, "tailnet").exists() || File(dir, "tailnet.key").exists() || File(dir, "tailnet.signed").exists() ||
                File(dir, "tailnet.leaving").exists())

            // The next one needs an admin first.
            ask(18080, "lab/approval?on")
            signIn()
            ask(18080, "lab/ok")
            until("approval", state = ::about) { node.current == State.APPROVAL }
            ask(18080, "lab/approve")
            until("let in", state = ::about) { node.current == State.READY }
        } finally {
            ask(18080, "lab/approval?off")
            val gone = java.util.concurrent.CountDownLatch(1)
            node.signOut { gone.countDown() }
            gone.await(20, java.util.concurrent.TimeUnit.SECONDS)
            link.remove {}
            Thread.sleep(500)
            node.close(); network.close(); link.close()
            loop.post { dialer.close(); disk.shutdown(); loop.close() }
            shelf.wipe()
        }
    }
}
