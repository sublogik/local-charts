package com.sublogik.localcharts.model

import org.junit.Assert.*
import org.junit.Test

class ViewportTest {
    private fun bars(n: Int) = (1..n).map { i ->
        val c = i.toDouble()
        Candle(i.toLong(), c, c + 1, c - 1, c, c * 10)
    }

    @Test fun autoLocksVerticalMovementUntilAScaleDrag() {
        val v = Viewport()
        val candles = bars(300)
        v.fit(candles)
        val bottom = v.bottom
        v.pan(0.0, .2)
        v.fit(candles)
        assertEquals(bottom, v.bottom, 0.0)
        v.scalePrice(1.2, .5)
        assertFalse(v.auto)
        val manualBottom = v.bottom
        v.pan(0.0, .25)
        v.fit(candles, legendFraction = .3)
        assertEquals(manualBottom + v.range * .25, v.bottom, 1e-8)
        v.setAuto(true)
        v.fit(candles)
        assertEquals(bottom, v.bottom, 0.0)
        for (inverted in listOf(false, true)) {
            v.inverted = inverted
            v.mode = PriceScaleMode.LOGARITHMIC
            v.fit(candles, legendFraction = .25)
            val extreme = if (inverted) candles[v.start].low else candles[v.end].high
            assertTrue(v.y(extreme) >= .24999)
            val before = v.y(extreme)
            v.scalePrice(1.2, before)
            v.fit(candles, legendFraction = .1)
            assertEquals(before, v.y(extreme), 1e-8)
            v.setAuto(true)
        }
    }

    @Test fun pinchZoomKeepsTheCandleUnderTheFingers() {
        val v = Viewport()
        val candles = bars(600)
        v.fit(candles)
        v.pan(.7, 0.0)
        val index = v.indexAt(.33)
        val before = v.x(index)
        v.zoom(1.85, before)
        v.fit(candles)
        assertEquals(before, v.x(index), 1e-9)
        v.fit(bars(603))
        assertEquals(before, v.x(index), 1e-9)
    }

    @Test fun olderPagesNeverShiftAPannedWindow() {
        val v = Viewport()
        val data = bars(1500)
        v.fit(data.drop(1000))
        v.pan(2.0, 0.0)
        v.fit(data.drop(1000))
        val before = data.drop(1000)[v.indexAt(.45)].time
        v.fit(data)
        assertEquals(before, data[v.indexAt(.45)].time)
    }

    @Test fun overdragAlwaysLeavesAVisibleBarAndFiniteRange() {
        for (n in listOf(1, 2, 28, 5000)) {
            val v = Viewport()
            val bars = bars(n)
            v.fit(bars)
            for (f in listOf(.0001, .02, 1.0, 300.0)) {
                v.zoom(f, .2)
                for (dx in listOf(-1e6, 1e6)) {
                    v.pan(dx, 0.0)
                    v.fit(bars)
                    assertTrue((v.start..v.end).any { v.x(it) in 0.0..1.0 })
                    assertTrue(v.range.isFinite() && v.range > 0)
                }
            }
        }
    }

    @Test fun instrumentsAreQualifiedAndNeverFallThroughToAnotherProvider() {
        assertEquals(Instrument("BINANCE", "ETHUSDT"), Instrument.typed("ethusdt", "BINANCE"))
        assertEquals("BINANCE:BTCUSDT", Instrument.typed("Binance:btc/usdt", "YAHOO")?.key)
        assertEquals("YAHOO:MES=F", Instrument.typed("mes=f", "YAHOO")?.key)
        assertNull(Instrument.typed("IBKR:NVDA", "YAHOO"))
        assertNull(Instrument.typed("BTC USDT", "BINANCE"))
        assertNotEquals(Instrument("IBKR", "NVDA"), Instrument("YAHOO", "NVDA"))
    }

    @Test fun onlyStockSessionChoicesChangeThePriceRequest() {
        for (name in listOf("MES=F", "MESH27.CME", "EURUSD=X", "^SPX", "ETH-USD", "SPY270219C00610000")) {
            val normal = Series(Instrument("YAHOO", name), Interval.FIVE)
            assertFalse(normal.supportsSession)
            assertEquals(normal.key, normal.copy(hours = Hours.EXTENDED).key)
        }
        for (name in listOf("NVDA", "QQQ", "BRK-B")) {
            val day = Series(Instrument("YAHOO", name), Interval.DAY)
            assertFalse(day.supportsSession)
            val hour = day.copy(interval = Interval.HOUR)
            assertTrue(hour.copy(hours = Hours.EXTENDED).prePost)
            assertNotEquals(hour.key, hour.copy(hours = Hours.EXTENDED).key)
        }
    }

    @Test fun exactSelectionsHonorPrefixesManualSourceAndFallbackPreference() {
        val nvda = Instrument("YAHOO", "NVDA")
        val eth = Instrument("BINANCE", "ETHUSDT")
        val known = setOf(nvda, eth)
        assertEquals(eth, Instrument.resolve("ethusdt", "YAHOO", true, known::contains))
        assertEquals(nvda, Instrument.resolve("nvda", "BINANCE", true, known::contains))
        assertEquals("YAHOO", Instrument.resolve("ethusdt", "YAHOO", false, known::contains)?.feed)
        assertEquals("YAHOO", Instrument.resolve("yf:ethusdt", "BINANCE", true, known::contains)?.feed)
        assertEquals("BINANCE", Instrument.resolve("ETHUSDT", "BINANCE", true) { true }?.feed)
        assertNull(Instrument.resolve("IBKR:NVDA", "YAHOO", true, known::contains))
        assertEquals("YAHOO", Instrument.resolve("eth", "YAHOO", true, known::contains)?.feed)
    }

    @Test fun suggestionsUseKnownListingsAndOnlyPreviewExactInputOnceConfirmed() {
        val demo = Instrument("YAHOO", "DEMO")
        val x = Instrument("YAHOO", "XDEMO")
        val coin = Instrument("BINANCE", "DEMOUSDT")
        val known = setOf(x, Instrument("IBKR", "DE"), demo, coin)
        val suggestions = SymbolMatches.forQuery("DE", "YAHOO", true, known)
        val exact = Instrument("YAHOO", "DE")
        assertEquals(exact, suggestions.typed)
        assertEquals(demo, suggestions.preview)
        assertEquals(listOf(x, coin), suggestions.other)
        assertEquals(exact, SymbolMatches.forQuery("DE", "YAHOO", true, known, exact).preview)
        assertNull(SymbolMatches.forQuery("OTHER", "YAHOO", true, known, exact).preview)
        assertNull(SymbolMatches.forQuery("IBKR:DEMO", "YAHOO", true, known).preview)
        assertNull(SymbolMatches.forQuery("DEMO", "BINANCE", false, setOf(demo)).preview)
        assertEquals(coin, SymbolMatches.forQuery("DEMO/USDT", "YAHOO", true, known).preview)
        val explicit = SymbolMatches.forQuery("YF:DEMO", "BINANCE", true, known)
        assertEquals(demo, explicit.typed)
        assertEquals(demo, explicit.preview)
        assertEquals(listOf(x), explicit.other)
    }

    @Test fun aStreamUpdatesTheCurrentBarAndRejectsOlderOrInvalidBars() {
        val series = Series(Instrument("BINANCE", "ETHUSDT"), Interval.FIVE)
        val data = History(series, bars(5), 30)
        val last = data.bars.last()
        assertSame(data, data.tick(last.copy(open = 99.0), 31))
        assertSame(data, data.tick(data.bars[2], 32))
        val now = data.tick(last.copy(close = 5.5), 33)
        assertEquals(5, now.bars.size)
        assertEquals(5.5, now.bars.last().close, 0.0)
        assertEquals(6, now.tick(last.copy(time = 6), 34).bars.size)
        assertEquals(5.0, data.bars.last().close, 0.0)
        val capped = History(series, bars(History.MAX_BARS), 10)
        var latest = capped
        val tick = capped.bars.last()
        repeat(10_000) { i ->
            latest = latest.tick(tick.copy(volume = i.toDouble()), 11L + i)
        }
        assertEquals(capped.bars.first(), latest.bars.first())
        assertEquals(9_999.0, latest.bars.last().volume!!, 0.0)
        assertSame(latest, latest.tick(tick.copy(volume = -1.0), 12_000))
        val next = latest.tick(tick.copy(time = tick.time + 1), 12_001)
        assertEquals(History.MAX_BARS, next.bars.size)
        assertEquals(capped.bars[1], next.bars.first())
        assertEquals(latest.bars.last(), next.bars[next.bars.lastIndex - 1])
    }

    @Test fun relativeLabelsFollowTheFirstVisibleCloseAndNeverChangePriceGeometry() {
        val v = Viewport()
        val data = bars(500)
        v.fit(data)
        val y = v.y(495.0)
        v.mode = PriceScaleMode.PERCENT
        val base = data[v.start].close
        assertEquals(10.0, v.axisValue(base * 1.1), 1e-9)
        assertEquals(y, v.y(495.0), 0.0)
        v.mode = PriceScaleMode.INDEXED_100
        assertEquals(110.0, v.axisValue(base * 1.1), 1e-9)
        assertEquals(base * 1.1, v.axisPrice(110.0), 1e-9)
        v.pan(.5, 0.0)
        v.fit(data)
        assertNotEquals(base, v.referencePrice, 0.0)
        assertEquals(100.0, v.axisValue(data[v.start].close), 0.0)
        v.fit(listOf(Candle(1, 0.0, 1.0, -1.0, 0.0, null)))
        assertEquals(PriceScaleMode.REGULAR, v.effectiveMode)
        assertEquals(2.0, v.axisValue(2.0), 0.0)
        v.fit(listOf(Candle(1, -5.0, -4.0, -6.0, -5.0, null)))
        assertEquals(120.0, v.axisValue(-4.0), 1e-9)
    }

    @Test fun logRatiosSurviveZoomAndInversionAndRecoverAfterZero() {
        val v = Viewport().apply { mode = PriceScaleMode.LOGARITHMIC }
        val data = listOf(Candle(1, 1.0, 100.0, 1.0, 10.0, null))
        v.fit(data)
        assertEquals(.5, v.y(10.0), 1e-9)
        val before = v.priceAt(.3)
        v.scalePrice(.7, .3)
        assertEquals(before, v.priceAt(.3), 1e-9)
        v.inverted = true
        assertEquals(.7, v.y(before), 1e-9)
        assertEquals(before, v.priceAt(.7), 1e-9)
        v.pan(0.0, .1)
        assertEquals(.8, v.y(before), 1e-9)
        v.setAuto(true)
        v.fit(data.map { it.copy(low = -1.0) })
        assertFalse(v.logarithmic)
        assertTrue(v.y(-1.0).isFinite())
        v.fit(data)
        assertTrue(v.logarithmic)
        v.scalePrice(1e10, .5)
        assertTrue(v.top.isFinite() && v.bottom > 0)
    }

    @Test fun priceOnlyIgnoresOutlyingStudiesWhileAutoCanIncludeThem() {
        val v = Viewport()
        val data = bars(400)
        val studies = Studies().apply { update(data, ChartOptions(sma = 200)) }
        v.fit(data, studies)
        val floor = v.bottom
        v.scalePriceOnly = false
        v.fit(data, studies)
        assertTrue(v.bottom < floor)
        assertTrue(v.y(studies.sma[v.start]) in 0.0..1.0)
    }

    @Test fun timeZoomAndDoubleTapRespectTheOtherAxis() {
        val v = Viewport()
        val data = bars(600)
        v.fit(data)
        v.scalePrice(.8, .5)
        val bottom = v.bottom
        v.pan(.8, 0.0)
        val back = v.back
        v.zoomTimeAxis(2.0)
        assertEquals(back, v.back, 1e-9)
        assertEquals(36.0, v.span, 1e-9)
        v.doubleTapPlot()
        assertFalse(v.away)
        assertTrue(v.auto)
        assertEquals(36.0, v.span, 1e-9)
        v.doubleTapPlot()
        assertEquals(72.0, v.span, 1e-9)
        v.setAuto(false)
        v.resetTime()
        assertFalse(v.auto)
        assertEquals(bottom, v.bottom, 1e-9)
    }
}
