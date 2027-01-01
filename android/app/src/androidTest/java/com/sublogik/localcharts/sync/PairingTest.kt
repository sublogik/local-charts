package com.sublogik.localcharts.sync

import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.link.LinkView
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.model.Instrument
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.io.InputStream
import java.util.UUID
import java.util.concurrent.CompletableFuture
import java.util.concurrent.atomic.AtomicInteger

class PairingTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val app = runner.targetContext
    private val name = "test-pair-" + UUID.randomUUID()
    private val amd = Instrument("YAHOO", "AMD")
    private val spy = Instrument("IBKR", "SPY")

    private class Link : WorkspaceLink {
        override var view = LinkView(Phase.OPEN, paired = true, peer = "pc", workspaceAvailable = true)
        val listeners = linkedSetOf<() -> Unit>()
        val requests = AtomicInteger()
        var holds = 0
        override fun watch(watcher: () -> Unit) { listeners.add(watcher) }
        override fun unwatch(watcher: () -> Unit) { listeners.remove(watcher) }
        override fun hold(on: Boolean) { holds += if (on) 1 else -1 }
        override fun exchange(peer: String, request: ByteArray): CompletableFuture<InputStream> {
            requests.incrementAndGet()
            return CompletableFuture<InputStream>().apply { completeExceptionally(java.io.IOException()) }
        }
    }

    @Test fun pairingForChartsDoesNotOptInToSync() {
        val link = Link()
        val state = MobileState(app, name)
        val root = File(app.cacheDir, name)
        runner.runOnMainSync {
            val sync = DeviceSync(app, state, link, root)
            try {
                sync.start {}
                assertFalse(sync.paired)
                assertEquals(0, link.holds)
                sync.panel(true)
                assertTrue(sync.available)
                val open = link.view
                link.view = LinkView(Phase.REFUSED, paired = true, peer = open.peer)
                link.listeners.toList().forEach { it() }
                assertEquals(DeviceSync.Problem.REFUSED, sync.issue)
                assertFalse(sync.available)
                link.view = open
                link.listeners.toList().forEach { it() }
                assertNull(sync.issue)
                assertEquals(1, link.holds)
                sync.stop(leaving = false)
                sync.start {}
                assertEquals(1, link.holds)
                state.favorites = listOf(amd)
                sync.confirm()
                sync.refresh()
                sync.panel(false)
                assertEquals(0, link.holds)
                assertNull(state.workspace)
                assertNull(state.delivery)
                assertEquals(listOf(amd), state.favorites)
                assertFalse(root.exists())
            } finally {
                sync.close()
            }
            assertTrue(link.listeners.isEmpty())
        }
        assertEquals(0, link.requests.get())
        app.deleteSharedPreferences(name)
    }

    @Test fun abandonedPreviewIsDiscardedButApprovedPreviewRecoversInPlace() {
        val link = Link()
        val root = File(app.cacheDir, name)
        val preview = File(root, "workspace-review.sqlite")
        val saved = File(root, "workspace.sqlite")
        assertTrue(root.mkdirs())
        fun prepare() {
            WorkspaceDb(preview, "pc").use {
                it.set("page", mapOf("review" to true))
                it.set("test", mapOf("value" to "unfinished"))
            }
        }
        fun awaitFile(check: () -> Boolean) {
            val until = android.os.SystemClock.elapsedRealtime() + 5_000
            while (!check() && android.os.SystemClock.elapsedRealtime() < until) Thread.sleep(20)
            assertTrue(check())
        }
        var sync: DeviceSync? = null
        try {
            prepare()
            runner.runOnMainSync {
                sync = DeviceSync(app, MobileState(app, name), link, root).apply { start {} }
            }
            awaitFile { !preview.exists() }
            assertFalse(saved.exists())
            runner.runOnMainSync { sync?.close() }
            // Consent is durable, but the process did not reach the rename.
            prepare()
            val state = MobileState(app, name)
            state.install("pc1:pc", null, null)
            state.paused = true
            assertTrue(state.checkpoint("pc1:pc"))
            runner.runOnMainSync {
                sync = DeviceSync(app, MobileState(app, name), link, root).apply { start {} }
            }
            awaitFile { saved.isFile }
            assertFalse(preview.exists())
            WorkspaceDb(saved, "pc").use { assertEquals("unfinished", it.get("test")?.get("value")) }
            assertEquals(0, link.requests.get())
        } finally {
            runner.runOnMainSync { sync?.close() }
            app.deleteSharedPreferences(name)
        }
    }

    @Test fun aLegacyReferenceIsNeverReusedOrOverwritten() {
        val link = Link()
        val state = MobileState(app, name)
        val root = File(app.cacheDir, name)
        state.install("old-reference", null, null)
        runner.runOnMainSync {
            val sync = DeviceSync(app, state, link, root)
            try {
                sync.start {}
                sync.panel(true)
                assertFalse(sync.paired)
                assertEquals(DeviceSync.Problem.LEGACY, sync.issue)
                sync.preview()
                sync.confirm()
                assertFalse(sync.busy)
                assertEquals("old-reference", state.workspace)
                assertEquals(0, link.holds)
            } finally {
                sync.close()
            }
        }
        assertEquals(0, link.requests.get())
        app.deleteSharedPreferences(name)
    }

    @Test fun favoriteEditsWhileWaitingAreRebasedOntoTheIncomingList() {
        val state = MobileState(app, name)
        try {
            val before = listOf(amd)
            state.favorites = before
            val eth = Instrument("BINANCE", "ETHUSDT")
            state.favorites = listOf(eth)
            state.install("checkpoint", before, listOf(amd, spy), "id")
            assertEquals("id", MobileState(app, name).delivery)
            assertTrue(state.checkpoint("checkpoint"))
            assertFalse(state.checkpoint("stale"))
            assertEquals(listOf(spy, eth), MobileState(app, name).favorites)
        } finally {
            app.deleteSharedPreferences(name)
        }
    }
}
