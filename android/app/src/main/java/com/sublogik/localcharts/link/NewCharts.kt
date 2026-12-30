package com.sublogik.localcharts.link

/** What this phone may still ask its PC to open, counted as the PC counts it: [BURST] charts at once, then
 * [PER_MINUTE] a minute, and nothing for one that was shown a moment ago. The PC decides. This only keeps rows of
 * a list from using up what a chart that the user opens needs. Times are [Loop.elapsed]. */
internal class NewCharts(private var filledAt: Long) {
    private var left = BURST.toDouble()
    private val shown = object : LinkedHashMap<String, Long>(16, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<String, Long>?) = size > 64
    }

    private fun fill(now: Long) {
        left = (left + (now - filledAt).coerceAtLeast(0) * PER_MINUTE / 60_000.0).coerceAtMost(BURST.toDouble())
        filledAt = now
    }

    private fun free(key: String, now: Long) = shown[key]?.let { now - it in 0 until WARM } == true

    /** Counts a chart that is asked for whatever is left. */
    fun open(key: String, now: Long) {
        fill(now)
        if (!free(key, now)) left = (left - 1).coerceAtLeast(0.0)
    }

    /** Asks for a row of a list, which leaves [KEEP] for a chart. */
    fun row(key: String, now: Long): Boolean {
        fill(now)
        if (free(key, now)) return true
        if (left < KEEP + 1) return false
        left--
        return true
    }

    /** The candles of [key] were shown until now. */
    fun closed(key: String, now: Long) { shown[key] = now }

    /** The PC says that there is nothing left. */
    fun spent(now: Long) {
        left = 0.0
        filledAt = now
    }

    companion object {
        /** NEW_CHARTS and NEW_CHARTS_PER_MINUTE in src/link/connection.rs. */
        const val BURST = 16
        const val PER_MINUTE = 12
        const val KEEP = 4
        /** A little less than the PC's WARM, which counts from when it hears of it. */
        private const val WARM = 25_000L
    }
}
