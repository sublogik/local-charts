package com.sublogik.localcharts.data

import com.sublogik.localcharts.model.ChartLayout
import kotlin.math.max

/** A refusal is about this phone, not about one chart. Every chart of a provider
 * waits until the provider said it may ask again, whatever opens or reloads it. */
internal class ProviderLimits(private val clock: () -> Long = System::currentTimeMillis) {
    private class Pause(val since: Long, val until: Long, val refusals: Int) {
        var waiting = 0
    }
    private val pauses = mutableMapOf<String, Pause>()

    /** Milliseconds until this provider may be asked, or zero. */
    @Synchronized fun remaining(feed: String): Long = pauses[feed]?.let(::left) ?: 0

    /** The same for a chart that will ask by itself. They return one at a time, so
     * the first answer tells the others whether the provider is ready again. */
    @Synchronized fun turn(feed: String): Long {
        val pause = pauses[feed] ?: return 0
        val left = left(pause)
        return if (left == 0L) 0 else left + pause.waiting++ % ChartLayout.PAGE * SPACING
    }

    @Synchronized fun refused(feed: String, retryAfter: Long?) {
        val now = clock()
        val prior = pauses[feed]
        val left = prior?.let(::left) ?: 0
        // Replies to requests that were already under way are one refusal.
        val refusals = if (prior == null) 1 else if (left > 0) prior.refusals else prior.refusals + 1
        val seconds = retryAfter?.coerceIn(SHORTEST, LONGEST)
            ?: (UNSTATED shl (refusals - 1).coerceAtMost(3))
        val until = now + max(left, seconds * 1000)
        if (prior != null && left > 0 && until == now + left) return
        pauses[feed] = Pause(now, until, refusals).also { it.waiting = if (left > 0) prior!!.waiting else 0 }
    }

    @Synchronized fun answered(feed: String) {
        if (remaining(feed) == 0L) pauses.remove(feed)
    }

    // A clock that is set back must not lengthen the pause.
    private fun left(pause: Pause) = (pause.until - max(clock(), pause.since)).coerceAtLeast(0)

    companion object {
        val shared = ProviderLimits()
        const val SPACING = 1000L
        private const val UNSTATED = 120L
        private const val SHORTEST = 10L
        // Binance documents bans of up to three days.
        private const val LONGEST = 3 * 86_400L
    }
}
