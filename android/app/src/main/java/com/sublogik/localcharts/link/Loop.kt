package com.sublogik.localcharts.link

import android.os.SystemClock
import java.util.concurrent.RejectedExecutionException
import java.util.concurrent.ScheduledThreadPoolExecutor
import java.util.concurrent.TimeUnit

/** The one thread that the state of the link lives on, and its clock. Tests run it by hand. */
internal interface Loop {
    /** Since the phone started, sleep included. How long ago something was is measured with it. */
    val elapsed: Long
    /** The phone's own date and time, for what is shown. */
    val wall: Long
    fun post(work: () -> Unit)
    /** Counts only while the processor runs. In a phone that sleeps it can be hours late, so nothing may count on it
     * to notice that time went by. */
    fun after(ms: Long, work: () -> Unit): Later

    fun interface Later { fun cancel() }
}

internal class LinkThread : Loop, AutoCloseable {
    private val worker = ScheduledThreadPoolExecutor(1) { Thread(it, "pc-link").apply { isDaemon = true } }.apply {
        removeOnCancelPolicy = true
        executeExistingDelayedTasksAfterShutdownPolicy = false
    }
    override val elapsed get() = SystemClock.elapsedRealtime()
    override val wall get() = System.currentTimeMillis()

    override fun post(work: () -> Unit) {
        // Work that comes in after the end has nobody to tell.
        try { worker.execute(work) } catch (_: RejectedExecutionException) {}
    }

    override fun after(ms: Long, work: () -> Unit): Loop.Later = try {
        val task = worker.schedule(work, ms, TimeUnit.MILLISECONDS)
        Loop.Later { task.cancel(false) }
    } catch (_: RejectedExecutionException) { Loop.Later {} }

    override fun close() { worker.shutdown() }
}
