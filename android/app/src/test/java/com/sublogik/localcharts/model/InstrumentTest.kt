package com.sublogik.localcharts.model

import org.junit.Assert.*
import org.junit.Test

class InstrumentTest {
    private fun ibkr(symbol: String) = Instrument("IBKR", symbol)

    private fun share() = ibkr("AAPL")

    /** The same symbols as `ibkr_listing` on the desktop reads. */
    @Test fun readsThePcsSymbols() {
        fun of(symbol: String) = ibkr(symbol).run { listOf(contract?.kind?.name, ticker, contract?.exchange, currency) }
        assertEquals(listOf(null, "AAPL", null, "USD"), of("AAPL"))
        assertEquals(listOf("STOCK", "SHOP", "TSE", "CAD"), of("SHOP@TSE.CAD.195014116"))
        assertEquals(listOf("FUTURE", "MESH7", "CME", "USD"), of("MESH7@CME.USD.FUT.730283085"))
        assertEquals(listOf("CONTINUOUS_FUTURE", "MES", "CME", "USD"), of("MES@CME.USD.CONTFUT.1"))
        assertEquals(listOf("FOREX", "EUR.USD", "IDEALPRO", "USD"), of("EUR.USD@IDEALPRO.USD.CASH.12087792"))
        for (bad in listOf("X@TSE.CAD.0", "X@TSE.CAD", "@TSE.CAD.1", "X@TSE.cad.1", "X@.CAD.1", "X@A@TSE.CAD.1", "X@TSE.CAD.99999999999")) {
            assertNull(bad, ibkr(bad).contract)
        }
    }

    @Test fun offersTheSessionsAndIntervalsOfTheDesktop() {
        val share = ibkr("AAPL")
        val future = ibkr("MES@CME.USD.CONTFUT.1")
        val option = ibkr("AAPL261218C00250000")
        assertEquals(listOf(Hours.REGULAR, Hours.EXTENDED, Hours.ALL, Hours.EXCHANGES), Series(share, Interval.FIVE).choices)
        assertEquals(listOf(Hours.REGULAR, Hours.EXTENDED_DAYS), Series(share, Interval.DAY).choices)
        for (other in listOf(future, option, ibkr("SHOP@TSE.CAD.1"))) {
            assertEquals(emptyList<Hours>(), Series(other, Interval.FIVE).choices)
            assertEquals(Hours.REGULAR, Series(other, Interval.FIVE, Hours.ALL).shown)
        }
        // The choice stays while a chart cannot show it, and is not a chart of its own.
        assertEquals(Hours.REGULAR, Series(share, Interval.DAY, Hours.ALL).shown)
        assertEquals(Series(share, Interval.DAY).key, Series(share, Interval.DAY, Hours.ALL).key)
        assertEquals(Hours.ALL, Series(share, Interval.HOUR, Hours.EXTENDED_DAYS).shown)
        assertEquals(Hours.EXTENDED, Series(Instrument("YAHOO", "NVDA"), Interval.FIVE, Hours.ALL).shown)
        assertEquals(14, Interval.of(share).size)
        assertEquals(8, Interval.of(Instrument("YAHOO", "NVDA")).size)
        assertEquals(Interval.HOUR, Interval.THREE_HOURS.nearest(Instrument("YAHOO", "NVDA")))
        assertEquals(Interval.MINUTE, Interval.TWO.nearest(Instrument("BINANCE", "BTCUSDT")))
    }

    @Test fun opensDesktopLayoutsWithTheirOwnHours() {
        fun slot(feed: String, symbol: String, time: String, hours: String) = LayoutSlot.desktop(Instrument(feed, symbol), time, hours).series
        assertEquals(Series(ibkr("AAPL"), Interval.FIVE, Hours.EXCHANGES), slot("IBKR", "AAPL", "5m", "Hours23"))
        assertEquals(Series(ibkr("AAPL"), Interval.FIVE, Hours.ALL), slot("IBKR", "AAPL", "5m", "Hours24"))
        assertEquals(Series(ibkr("AAPL"), Interval.DAY, Hours.EXTENDED_DAYS), slot("IBKR", "AAPL", "Day", "ExtendedDays"))
        assertEquals(Hours.REGULAR, slot("IBKR", "MES@CME.USD.CONTFUT.1", "4h", "Regular")?.shown)
        for (night in listOf("Hours24", "Hours23")) assertNull("no night there", slot("YAHOO", "NVDA", "5m", night))
        // As on the desktop, 23 hours and 24 hours are other candles.
        assertNotEquals(Series(share(), Interval.FIVE, Hours.ALL).key, Series(share(), Interval.FIVE, Hours.EXCHANGES).key)
        assertNull("no such interval there", slot("YAHOO", "NVDA", "2h", "Regular"))
        assertNull(slot("IBKR", "AAPL", "45m", "Regular"))
        for (hours in Hours.entries) assertEquals(hours, LayoutSlot(ibkr("AAPL"), "5m", LayoutSlot.name(hours)).hours)
    }
}
