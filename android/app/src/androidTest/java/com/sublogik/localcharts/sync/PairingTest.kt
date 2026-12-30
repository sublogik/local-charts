package com.sublogik.localcharts.sync

import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.Instrument
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.util.UUID
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean

class PairingTest {
    private val runner = InstrumentationRegistry.getInstrumentation()
    private val app = runner.targetContext
    private val name = "test-pair-" + UUID.randomUUID()
    private val storage = ProtectedStore(app, name)
    private val amd = Instrument("YAHOO", "AMD")
    private val spy = Instrument("IBKR", "SPY")

    @Test fun keystoreRetainsPairingAndKeepsThePreviousSnapshotUntilCheckpoint() {
        val temp = File(app.noBackupFilesDir, name)
        val first = Pairing(Place.SERVER, "https://example.invalid", UUID.randomUUID().toString(),
            WorkspaceKey.create(), true)
        try {
            val id = storage.save(first)
            val bytes = File(temp, id).readBytes().toString(Charsets.ISO_8859_1)
            assertFalse(bytes.contains(first.key.code()))
            assertFalse(bytes.contains(first.token))
            val list = NamedList("watchlist.7", "À suivre", listOf(amd, spy), mapOf(spy.key to "SPDR S&P 500"))
            val names = mapOf(amd.key to "Advanced Micro Devices")
            val next = first.synced(Snapshot(lists = listOf(list), names = names), 133L)
            val id2 = storage.save(next)
            val reopened = ProtectedStore(app, name)
            assertTrue(reopened.load(id).create)
            assertEquals(list, reopened.load(id2).snapshot.lists.single())
            assertEquals(names, reopened.load(id2).snapshot.names)
            assertEquals(first.key.vault, reopened.load(id2).key.vault)
            assertEquals(first.token, reopened.load(id2).token)
            reopened.trim(id2)
            assertFalse(File(temp, id).exists())
            assertEquals(133L, reopened.load(id2).syncedAt)
            storage.forget()
            assertTrue(runCatching { reopened.load(id2) }.isFailure)
        } finally {
            storage.forget()
            temp.delete()
        }
    }

    @Test fun unavailableDiskBlocksInitialUploadAndRetryUsesTheSamePairingAfterClosingThePanel() {
        val state = MobileState(app, name)
        val writable = AtomicBoolean(false)
        val mirror = object : Exchange {
            val packets = mutableMapOf<String, ByteArray>()
            override fun files() = packets.mapValues { it.value.size }
            override fun get(id: String, size: Int) = packets.getValue(id)
            override fun put(id: String, packet: ByteArray) {
                check(writable.get())
                packets[id] = packet
            }
        }
        val sync = DeviceSync(app, state, storage, { writable.get() && state.checkpoint(it) }, { mirror })
        fun step(done: () -> Boolean, action: () -> Unit) {
            val ready = CountDownLatch(1)
            runner.runOnMainSync {
                sync.update = { if (!sync.busy && done()) ready.countDown() }
                action()
            }
            assertTrue("Sync did not settle. Problem = ${sync.problem}", ready.await(10, TimeUnit.SECONDS))
        }
        try {
            runner.runOnMainSync { sync.start {} }
            state.favorites = listOf(amd)
            step({ sync.review != null }) {
                sync.preview(Place.SERVER, "https://example.invalid", UUID.randomUUID().toString(), "", true)
            }
            val vault = requireNotNull(sync.review).pairing.key.vault
            step({ sync.problem == Problem.STORE }) {
                sync.confirm()
                sync.cancelPreview()
            }
            assertTrue(mirror.packets.isEmpty())
            assertTrue(sync.paired)
            writable.set(true)
            step({ sync.lastSync > 0 }) { sync.refresh() }
            assertEquals(1, mirror.packets.size)
            val latest = storage.load(requireNotNull(MobileState(app, name).workspace))
            assertEquals(vault, latest.key.vault)
            assertEquals(mirror.packets.keys, latest.snapshot.packets)
            assertEquals(setOf(amd.key), latest.snapshot.previous.keys)
            step({ !sync.paired }) { sync.forget() }
            assertEquals(listOf(amd), state.favorites)
            assertEquals(1, mirror.packets.size)
        } finally {
            runner.runOnMainSync { sync.close() }
            storage.forget()
            File(app.noBackupFilesDir, name).delete()
            app.deleteSharedPreferences(name)
        }
    }

    @Test
    fun failedUploadsKeepOneCheckpoint() {
        val storage = ProtectedStore(app, name)
        val state = MobileState(app, name)
        val refuse = AtomicBoolean(false)
        val tries = java.util.concurrent.atomic.AtomicInteger()
        val mirror = object : Exchange {
            val packets = java.util.concurrent.ConcurrentHashMap<String, ByteArray>()
            override fun files() = packets.mapValues { it.value.size }
            override fun get(id: String, size: Int) = packets.getValue(id)
            override fun put(id: String, packet: ByteArray) {
                tries.incrementAndGet()
                if (refuse.get()) throw java.io.IOException("no network")
                packets[id] = packet
            }
        }
        val sync = DeviceSync(app, state, storage, exchange = { mirror })
        fun step(done: () -> Boolean, action: () -> Unit) {
            val ready = CountDownLatch(1)
            runner.runOnMainSync {
                sync.update = { if (!sync.busy && done()) ready.countDown() }
                action()
            }
            assertTrue("Sync did not settle. Problem = ${sync.problem}", ready.await(10, TimeUnit.SECONDS))
        }
        try {
            runner.runOnMainSync { sync.start {} }
            step({ sync.review != null }) {
                sync.preview(Place.SERVER, "https://example.invalid", UUID.randomUUID().toString(), "", true)
            }
            step({ sync.lastSync > 0 }) { sync.confirm() }
            refuse.set(true)
            for (attempt in 1..5) {
                val before = tries.get()
                val list = (1..attempt).map { amd.copy(symbol = "TRY$it") }
                step({ tries.get() > before && sync.problem == Problem.NETWORK }) {
                    state.favorites = list
                    sync.refresh()
                }
            }
            val files = File(app.noBackupFilesDir, name).list().orEmpty().toList()
            assertEquals(listOf(MobileState(app, name).workspace), files)
            storage.load(files.single())
        } finally {
            runner.runOnMainSync { sync.close() }
            storage.forget()
            File(app.noBackupFilesDir, name).delete()
            app.deleteSharedPreferences(name)
        }
    }

    /** Storage that can stop answering: a download until it is cancelled, an upload
     * until the test answers it or loses the answer. */
    private class Slow : Exchange {
        val packets = java.util.concurrent.ConcurrentHashMap<String, ByteArray>()
        @Volatile var hold: String? = null
        val held = java.util.concurrent.Semaphore(0)
        val calls = java.util.concurrent.atomic.AtomicInteger()
        private val cancelled = java.util.concurrent.Semaphore(0)
        val answers = java.util.concurrent.LinkedBlockingQueue<Boolean>()
        private fun step(name: String) {
            calls.incrementAndGet()
            if (hold != name) return
            hold = null
            held.release()
            assertTrue(cancelled.tryAcquire(10, TimeUnit.SECONDS))
            throw java.io.IOException("Canceled")
        }
        override fun files() = step("files").let { packets.mapValues { it.value.size } }
        override fun get(id: String, size: Int) = step("get").let { packets.getValue(id) }
        override fun put(id: String, packet: ByteArray) {
            calls.incrementAndGet()
            packets[id] = packet
            if (hold != "put") return
            hold = null
            held.release()
            if (requireNotNull(answers.poll(10, TimeUnit.SECONDS)) { "Not answered" }) return
            throw java.io.IOException("The answer is lost")
        }
        override fun cancel() = cancelled.release()
    }

    /** The app as it is after a cold start, on the same saved state and storage. */
    private inner class Phone(private val slow: Slow) {
        val state = MobileState(app, name)
        val sync = DeviceSync(app, state, storage, exchange = { slow })

        fun until(what: String, done: () -> Boolean) {
            val deadline = System.currentTimeMillis() + 10_000
            var ready = false
            while (!ready) {
                assertTrue("$what. Problem = ${sync.problem}", System.currentTimeMillis() < deadline)
                Thread.sleep(20)
                runner.runOnMainSync { ready = done() }
            }
        }

        fun start() = runner.runOnMainSync { sync.start {} }

        fun leaveDuring(call: String, answered: Boolean = false, action: () -> Unit) {
            slow.hold = call
            runner.runOnMainSync(action)
            assertTrue("$call was not reached", slow.held.tryAcquire(10, TimeUnit.SECONDS))
            val calls = slow.calls.get()
            runner.runOnMainSync { sync.stop() }
            if (call == "put") {
                Thread.sleep(200)
                runner.runOnMainSync { assertTrue("The upload was cut short", sync.busy) }
                slow.answers.add(answered)
            }
            until("The task did not end") { !sync.busy }
            runner.runOnMainSync { assertNull(sync.problem) }
            Thread.sleep(300)
            assertEquals("Connected after leaving", calls, slow.calls.get())
        }

        fun pair() {
            start()
            runner.runOnMainSync {
                sync.preview(Place.SERVER, "https://example.invalid", UUID.randomUUID().toString(), "", true)
            }
            until("No review") { sync.review != null }
            runner.runOnMainSync { sync.confirm() }
            settled()
        }

        /** Everything the phone has to say is in storage, and it has read all there is. */
        fun settled() = until("Not synced") {
            !sync.busy && sync.lastSync > 0 && saved().packets == slow.packets.keys &&
                saved().previous.keys == state.favorites.mapTo(hashSetOf()) { it.key }
        }

        fun saved() = storage.load(requireNotNull(state.workspace)).snapshot
        fun close() = runner.runOnMainSync { sync.close() }
    }

    private fun clean() {
        storage.forget()
        File(app.noBackupFilesDir, name).delete()
        app.deleteSharedPreferences(name)
    }

    @Test fun leavingTheAppFinishesAnUploadAndReturningDoesTheRest() {
        val slow = Slow()
        val phone = Phone(slow)
        val sync = phone.sync
        try {
            phone.start()
            phone.state.favorites = listOf(amd)
            phone.leaveDuring("files") {
                sync.preview(Place.SERVER, "https://example.invalid", UUID.randomUUID().toString(), "", true)
            }
            phone.start()
            phone.until("No review") { sync.review != null }
            phone.leaveDuring("files") { sync.confirm() }
            assertFalse(sync.paired)
            // Pairing goes on, and the first upload is answered after the user has left.
            phone.leaveDuring("put", answered = true) { sync.start {} }
            assertTrue(sync.paired)
            assertTrue(sync.lastSync > 0)
            assertEquals(slow.packets.keys, phone.saved().packets)
            assertEquals(setOf(amd.key), phone.saved().previous.keys)
            assertNull(phone.saved().pending)
            phone.start()
            phone.settled()
            assertEquals("The same edit was sent twice", 1, slow.packets.size)
            assertEquals(listOf(amd), phone.state.favorites)

            // A rotation is not leaving.
            val calls = slow.calls.get()
            runner.runOnMainSync {
                sync.refresh()
                sync.stop(leaving = false)
            }
            phone.until("The task did not end") { !sync.busy }
            assertTrue(slow.calls.get() > calls)
            runner.runOnMainSync { assertNull(sync.problem) }
        } finally {
            phone.close()
            clean()
        }
    }

    /** Storage took the edit, but the phone never heard. What the desktop does with it
     * next is not undone, whether the app was only left or has been started again. */
    @Test fun aLostAnswerDoesNotUndoWhatTheDesktopDoesNext() {
        for (restarted in listOf(false, true)) {
            val slow = Slow()
            var phone = Phone(slow)
            try {
                phone.state.favorites = listOf(amd)
                phone.pair()
                phone.leaveDuring("put") { phone.state.favorites = listOf(amd, spy) }
                assertEquals(2, slow.packets.size)
                assertEquals(slow.packets.keys - phone.saved().packets, setOf(phone.saved().pending?.packet))

                val key = storage.load(requireNotNull(phone.state.workspace)).key
                val desktop = Journal(key, slow).run(Snapshot(), emptyList(), "desktop", preview = true)
                val nvda = Instrument("YAHOO", "NVDA")
                Journal(key, slow).run(desktop.snapshot, listOf(amd, nvda), "desktop")
                assertEquals(3, slow.packets.size)

                if (restarted) {
                    phone.close()
                    phone = Phone(slow)
                }
                phone.start()
                phone.settled()
                assertEquals(listOf(amd, nvda), phone.state.favorites)
                assertEquals(3, slow.packets.size)
                assertNull(phone.saved().pending)
            } finally {
                phone.close()
                clean()
            }
        }
    }

    @Test fun cancellingEndsAServerRequestThatIsWaiting() {
        java.net.ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { silent ->
            val remote = Remote("https://127.0.0.1:${silent.localPort}", UUID.randomUUID().toString(), "0".repeat(32))
            val ended = CountDownLatch(1)
            val thread = Thread {
                if (runCatching { remote.files() }.exceptionOrNull() is java.io.IOException) ended.countDown()
            }
            thread.start()
            silent.accept().use {
                Thread.sleep(200)
                assertEquals(1L, ended.count)
                runner.runOnMainSync { remote.cancel() }
                assertTrue(ended.await(3, TimeUnit.SECONDS))
            }
            assertTrue(runCatching { remote.files() }.exceptionOrNull() is java.io.InterruptedIOException)
        }
    }

    @Test fun cancellingLetsAnUploadThatHasBegunFinish() {
        java.net.ServerSocket(0, 1, java.net.InetAddress.getByName("127.0.0.1")).use { silent ->
            val remote = Remote("https://127.0.0.1:${silent.localPort}", UUID.randomUUID().toString(), "0".repeat(32))
            val ended = CountDownLatch(1)
            val thread = Thread {
                runCatching { remote.put("0".repeat(64), ByteArray(64)) }
                ended.countDown()
            }
            thread.start()
            silent.accept().use {
                Thread.sleep(200)
                runner.runOnMainSync { remote.cancel() }
                assertFalse(ended.await(1, TimeUnit.SECONDS))
            }
            assertTrue(ended.await(5, TimeUnit.SECONDS))
        }
    }

    @Test fun favoriteEditsWhileWaitingAreRebasedOntoTheIncomingList() {
        val state = MobileState(app, name)
        try {
            val before = listOf(amd)
            state.favorites = before
            val eth = Instrument("BINANCE", "ETHUSDT")
            state.favorites = listOf(eth)
            state.install("checkpoint", before, listOf(amd, spy))
            assertTrue(state.checkpoint("checkpoint"))
            assertFalse(state.checkpoint("stale"))
            assertEquals(listOf(spy, eth), MobileState(app, name).favorites)
        } finally {
            app.deleteSharedPreferences(name)
        }
    }
}
