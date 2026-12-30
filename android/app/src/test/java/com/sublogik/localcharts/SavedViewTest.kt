package com.sublogik.localcharts

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.Viewport
import org.junit.Assert.*
import org.junit.Test

class SavedViewTest {
    @Test fun aPriceRangeSetOnOneChartIsNotPutOnAnother() {
        val nvda = Series(Instrument(Instrument.YAHOO, "NVDA"), Interval.DAY)
        val saved = SavedView()
        assertNull(saved.of(nvda))
        val viewport = Viewport().apply {
            fit(List(100) { Candle(it * 86_400L, 130.0, 141.0, 129.0, 140.0, 1.0) })
            scalePrice(2.0, .5)
        }
        saved.keep(nvda, viewport)
        assertFalse(requireNotNull(saved.of(nvda.copy())).auto)
        assertNull(saved.of(nvda.copy(instrument = Instrument(Instrument.BINANCE, "BTCUSDT"))))
        assertNull(saved.of(nvda.copy(interval = Interval.WEEK)))
        assertNull(saved.of(null))
    }
}
