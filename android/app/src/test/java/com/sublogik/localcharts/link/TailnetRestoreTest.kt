package com.sublogik.localcharts.link

import com.sublogik.localcharts.link.tailnet.TailnetEvents
import com.sublogik.localcharts.link.tailnet.TailnetNode
import com.sublogik.localcharts.link.tailnet.TailnetNode.State
import org.junit.Assert.*
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

class TailnetRestoreTest {
    @get:Rule val dir = TemporaryFolder()

    @Test fun aLateSignInOrExpiryFromAStoppedNodeCannotAffectItsReplacement() {
        val pending = LinkedBlockingQueue<() -> Unit>()
        val received = mutableListOf<String>()
        val events = TailnetEvents(pending::add, received::add)
        fun start(first: String): () -> Unit {
            val messages = ArrayDeque(listOf(first, ""))
            events.start { messages.removeFirst() }
            return requireNotNull(pending.poll(5, TimeUnit.SECONDS))
        }
        val stale = start("state 6")
        val expiry = events.whileRunning { received.add("expired") }
        events.stop()
        val fresh = start("state 5")
        stale()
        expiry()
        fresh()
        events.stop()
        assertEquals(listOf("state 5"), received)
    }

    @Test fun aKeyAloneDoesNotMeanTheBrowserSignInFinished() {
        val key = dir.newFile("tailnet.key")
        assertEquals(State.LOCKED, TailnetNode.restore(dir.root) { false })
        assertEquals(State.OFF, TailnetNode.restore(dir.root) { key.delete() })
        assertFalse(key.exists())
        assertEquals(State.OFF, TailnetNode.restore(dir.root) { error("nothing left") })
        val stale = dir.newFile("tailnet.signed")
        assertEquals(State.OFF, TailnetNode.restore(dir.root) { stale.delete() })
        assertFalse("a later key must not inherit a sign-in", stale.exists())
    }

    @Test fun aCompletedSignInKeepsItsCrashGuardAndAnUnfinishedSignOutWins() {
        dir.newFile("tailnet.key")
        dir.newFile("tailnet.signed")
        assertEquals(State.RESTING, TailnetNode.restore(dir.root) { error("still signed in") })
        dir.newFile("tailnet.starting").writeBytes(ByteArray(2))
        assertEquals(State.PAUSED, TailnetNode.restore(dir.root) { error("keep the key") })
        dir.newFile("tailnet.leaving")
        assertEquals(State.LEFT, TailnetNode.restore(dir.root) { true })
    }
}
