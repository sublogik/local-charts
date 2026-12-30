package com.sublogik.localcharts.ui

import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale
import java.util.TimeZone

/** A small time label cache avoids formatting the same dates on every swipe frame. */
internal class TimeLabels(locale: Locale, pattern: ((String) -> String)? = null) {
    private val clock = SimpleDateFormat("HH:mm", locale)
    private val day = SimpleDateFormat(pattern?.invoke("MMMd") ?: "MMM d", locale)
    private val month = SimpleDateFormat(pattern?.invoke("yyMMM") ?: "MMM yy", locale)
    private val year = SimpleDateFormat("yyyy", locale)
    private val date = SimpleDateFormat(pattern?.invoke("yMMMd") ?: "MMM d, yyyy", locale)
    private val session = SimpleDateFormat(pattern?.invoke("MMMdHHmm") ?: "MMM d, HH:mm", locale)
    private val stamp = Date()
    private var zone: String? = null
    private var intraday = false
    private class Labels(private val format: SimpleDateFormat, private val stamp: Date) :
        LinkedHashMap<Long, String>(64, .75f, true) {
        override fun removeEldestEntry(eldest: MutableMap.MutableEntry<Long, String>?) = size > 128

        fun at(time: Long) = getOrPut(time) {
            stamp.time = time * 1000L
            format.format(stamp)
        }
    }

    private val days = Labels(day, stamp)
    private val clocks = Labels(clock, stamp)
    private val months = Labels(month, stamp)
    private val years = Labels(year, stamp)

    fun configure(name: String, intraday: Boolean) {
        this.intraday = intraday
        if (zone == name) return
        zone = name
        val tz = TimeZone.getTimeZone(name.ifBlank { "UTC" })
        for (formatter in arrayOf(clock, day, month, year, date, session)) formatter.timeZone = tz
        for (labels in arrayOf(days, clocks, months, years)) labels.clear()
    }

    fun short(time: Long, start: Long, end: Long, previous: Long?): String {
        // A long market closure can put adjacent 5-minute bars several days
        // apart. Mark the next session and show times within each session.
        val span = end - start
        val step = previous?.let { time - it } ?: Long.MAX_VALUE
        return when {
            intraday && span < 86_400 && days.at(start) == days.at(end) -> clocks.at(time)
            intraday && previous != null && step < 2 * 86_400 && days.at(time) == days.at(previous) ->
                clocks.at(time)
            span > 6L * 365 * 86_400 && step >= 365 * 86_400 -> years.at(time)
            span > 160L * 86_400 && (previous == null || months.at(previous) != months.at(time)) ->
                months.at(time)
            else -> days.at(time)
        }
    }

    fun full(time: Long): String {
        stamp.time = time * 1000L
        return (if (intraday) session else date).format(stamp)
    }
}
