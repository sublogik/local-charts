package com.sublogik.localcharts.data

import okhttp3.Protocol
import okhttp3.Request
import okhttp3.Response
import org.junit.Assert.*
import org.junit.Test

class ProviderLimitsTest {
    private var now = 1_800_000_000_000L
    private val limits = ProviderLimits { now }

    @Test fun aRefusalPausesOneProviderForEveryChartAsLongAsItSays() {
        limits.refused("YAHOO", 60)
        assertEquals(60_000, limits.remaining("YAHOO"))
        assertEquals(0, limits.remaining("BINANCE"))
        now += 59_999
        assertEquals(1, limits.remaining("YAHOO"))
        // A shorter pause does not end a longer one.
        limits.refused("YAHOO", 300)
        limits.refused("YAHOO", 20)
        assertEquals(300_000, limits.remaining("YAHOO"))
        // A late good answer to an earlier request does not end it either.
        limits.answered("YAHOO")
        now += 300_000
        assertEquals(0, limits.remaining("YAHOO"))
        assertEquals(0, limits.turn("YAHOO"))
    }

    @Test fun chartsComeBackOneByOne() {
        limits.refused("YAHOO", 60)
        assertEquals(List(8) { 60_000L + it * 1000 }, List(8) { limits.turn("YAHOO") })
        assertEquals(60_000, limits.turn("YAHOO"))
    }

    @Test fun repeatedRefusalsWithoutATimeWaitLonger() {
        val pauses = List(6) {
            // Eight requests that were under way are one refusal.
            repeat(8) { limits.refused("YAHOO", null) }
            limits.remaining("YAHOO").also { now += it }
        }
        assertEquals(listOf(120L, 240L, 480L, 960L, 960L, 960L), pauses.map { it / 1000 })
        limits.answered("YAHOO")
        limits.refused("YAHOO", null)
        assertEquals(120_000, limits.remaining("YAHOO"))
    }

    @Test fun anAbsurdTimeOrAChangedClockCannotBlockAProviderForGood() {
        limits.refused("BINANCE", Long.MAX_VALUE)
        assertEquals(3 * 86_400_000L, limits.remaining("BINANCE"))
        now -= 90 * 86_400_000L
        assertEquals(3 * 86_400_000L, limits.remaining("BINANCE"))
        limits.refused("YAHOO", -5)
        assertEquals(10_000, limits.remaining("YAHOO"))
    }

    @Test fun retryAfterIsSecondsOrADate() {
        fun parse(value: String?) = Feed.retryAfter(Response.Builder().request(Request.Builder().url("https://example.com").build())
            .protocol(Protocol.HTTP_1_1).code(429).message("").apply { value?.let { header("Retry-After", it) } }.build(), 784_111_777_000)
        assertEquals(37L, parse("37"))
        assertEquals(60L, parse("Sun, 06 Nov 1994 08:50:37 GMT"))
        assertNull(parse("soon"))
        assertNull(parse(null))
    }
}
