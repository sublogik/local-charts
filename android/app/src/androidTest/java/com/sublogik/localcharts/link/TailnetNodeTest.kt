package com.sublogik.localcharts.link

import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.link.tailnet.TailnetNode
import com.sublogik.localcharts.link.tailnet.TailnetNode.State
import org.junit.After
import org.junit.Assert.*
import org.junit.Before
import org.junit.Test
import java.io.File
import java.io.IOException
import java.security.KeyStore

/** What the app does with a Tailscale sign-in that it finds. No node may start here: its server would be this phone
 * itself, where nothing listens. */
class TailnetNodeTest {
    private val app = InstrumentationRegistry.getInstrumentation().targetContext
    private val dir = File(app.noBackupFilesDir, "link")
    private val key = File(dir, "tailnet.key")
    private val network = NetWatch(app) { _, _ -> }.apply { start() }
    private val nodes = mutableListOf<TailnetNode>()

    private fun node() = TailnetNode(app, network, "http://127.0.0.1:9").also(nodes::add)
    private fun until(what: String, check: () -> Boolean) {
        repeat(500) { if (check()) return else Thread.sleep(10) }
        throw AssertionError("not in time: $what; ${nodes.map { it.current }}")
    }
    private fun left() = dir.list().orEmpty().filter { it.startsWith("tailnet") }

    @Before fun aSignIn() {
        SealedFile(key, "lc.tailnet.v1").write(ByteArray(32) { 1 })
        File(dir, "tailnet").mkdirs()
        File(dir, "tailnet/node.bin").writeBytes(ByteArray(40))
        File(dir, "tailnet.signed").createNewFile()
    }

    @After fun forget() {
        nodes.forEach { it.close() }
        File(dir, "tailnet.leaving").createNewFile()
        node().run { until("wiped") { left().isEmpty() }; close() }
        network.close()
    }

    @Test fun aSignOutThatWasCutShortIsFinishedAtTheNextStart() {
        File(dir, "tailnet.leaving").createNewFile()
        val node = node()
        node.resume()
        node.need(true)
        until("said") { node.current == State.LEFT }
        assertEquals(emptyList<String>(), left())
        assertFalse(KeyStore.getInstance("AndroidKeyStore").run { load(null); containsAlias("lc.tailnet.v1") })
        assertFalse(node.usable)
    }

    @Test fun aSignInThatNeverCameBackFromTheBrowserIsNotRestored() {
        assertTrue(File(dir, "tailnet.signed").delete())
        val node = node()
        until("abandoned sign-in removed") { left().isEmpty() }
        assertEquals(State.OFF, node.current)
        assertFalse(node.usable)
        assertFalse(KeyStore.getInstance("AndroidKeyStore").run { load(null); containsAlias("lc.tailnet.v1") })
    }

    @Test fun rests() {
        val node = node()
        node.resume()
        until("signed in") { node.current == State.RESTING }
        Thread.sleep(500)
        assertEquals("nothing needs it", State.RESTING, node.current)
        assertTrue(node.usable)
    }

    @Test fun aNodeThatEndedTheAppTwiceWaitsAndCanBeSignedOut() {
        File(dir, "tailnet.starting").writeBytes(ByteArray(2))
        val node = node()
        node.need(true)
        until("paused") { node.current == State.PAUSED }
        Thread.sleep(300)
        assertEquals(State.PAUSED, node.current)
        assertFalse(node.usable)
        node.signOut()
        assertTrue("before anything slow", File(dir, "tailnet.leaving").exists() || left().isEmpty())
        node.signOut()
        until("left") { node.current == State.LEFT }
        Thread.sleep(300)
        assertEquals("Tailscale was not told, and pressing twice does not change that", State.LEFT, node.current)
        assertEquals(emptyList<String>(), left())
    }

    @Test fun aFileThatStaysIsNotCalledDeleted() {
        val file = File(app.cacheDir, "qa-sealed")
        val sealed = SealedFile(file, "qa.sealed")
        try {
            sealed.write(ByteArray(8))
            sealed.wipe()
            assertFalse(file.exists())
            assertNull(sealed.read())
            File(file, "in the way").mkdirs()
            assertThrows(IOException::class.java) { sealed.wipe() }
        } finally { file.deleteRecursively() }
    }
}
