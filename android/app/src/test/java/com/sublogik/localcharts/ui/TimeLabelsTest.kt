package com.sublogik.localcharts.ui

import org.junit.Assert.assertEquals
import org.junit.Test
import java.util.Locale

class TimeLabelsTest {
    @Test fun aClosureBetweenSessionsKeepsIntradayTimesReadable() {
        val labels = TimeLabels(Locale.US)
        labels.configure("UTC", intraday = true)
        val day = 86_400L
        val first = 14 * 3600L
        val end = first + 4 * day
        assertEquals("Jan 1", labels.short(first, first, end, null))
        assertEquals("14:05", labels.short(first + 300, first, end, first))
        assertEquals("Jan 5", labels.short(end, first, end, first + 300))
        labels.configure("America/New_York", intraday = true)
        assertEquals("09:05", labels.short(first + 300, first, end, first))
        labels.configure("America/New_York", intraday = false)
        assertEquals("Jan 1", labels.short(first, first, end, null))
    }
}
