package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.Viewport
import com.sublogik.localcharts.ui.ChartCoord
import org.junit.Assert.*
import org.junit.Test

class WorkspaceDrawingModelTest {
    @Test fun createdDrawingsAndAnnotationsRoundTripAnchorsLockVisibilityAndText() {
        val a0 = DrawingAnchor(1_700_000_000_000L, 225.5)
        val a1 = DrawingAnchor(1_700_000_300_000L, 240.25)

        val hline = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", null, 10L, listOf(a0)
        )
        assertNull(hline.layout)
        assertEquals("horizontal_line", hline.geometryKind)
        assertEquals(listOf(a0), hline.anchors())
        assertFalse(hline.locked)
        assertFalse(hline.hidden)
        assertTrue(hline.visibleOn(Interval.FIVE))

        val moved = hline.withMovedAnchor(0, DrawingAnchor(1_700_000_060_000L, 230.0))
        assertEquals(230.0, moved.anchors().single().price, 1e-6)
        assertEquals(hline.name, moved.name)
        assertEquals(2L, moved.shape["since"])

        val locked = moved.withLocked(true)
        assertTrue(locked.locked)
        assertTrue(runCatching { locked.withTranslated(60_000L, 1.0) }.isFailure)
        val unlocked = locked.withLocked(false).withTranslated(60_000L, 2.5)
        assertEquals(232.5, unlocked.anchors().single().price, 1e-6)

        val hidden = unlocked.withHidden(true)
        assertTrue(hidden.hidden)
        assertFalse(hidden.withHidden(false).hidden)

        val note = WorkspaceDrawing.create(
            PhoneDrawingTool.NOTE, "YAHOO:SPY", "9007199254742103", 20L, listOf(a0, a1), "Breakout"
        )
        assertEquals("9007199254742103", note.layout)
        assertEquals("leader", note.geometryKind)
        assertEquals("note", note.subKind)
        assertEquals("Breakout", note.text)
        assertEquals(listOf(a0, a1), note.anchors())
        assertTrue(note.on("YAHOO:SPY", "9007199254742103", "57"))
        assertFalse(note.on("YAHOO:SPY", null, null))
        assertFalse(note.on("YAHOO:MSFT", "9007199254742103", "57"))

        val editedNote = note.withText("Updated note\nLine 2")
        assertEquals("Updated note\nLine 2", editedNote.text)
        // Border style and layout scope remain intact across text edits.
        assertEquals("9007199254742103", editedNote.layout)
        assertNotNull((editedNote.shape["style"] as Map<*, *>)["border"])

        // Unsigned u64 layout IDs above Long.MAX_VALUE must stay layout-scoped (never fallback to global).
        val hugeLayoutId = "18446744073709551615"
        val hugeScoped = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", hugeLayoutId, 30L, listOf(a0)
        )
        assertEquals(hugeLayoutId, hugeScoped.layout)
        assertTrue(hugeScoped.on("YAHOO:SPY", hugeLayoutId, "1"))
        assertFalse(hugeScoped.on("YAHOO:SPY", null, null))
        assertTrue(runCatching {
            WorkspaceDrawing.create(PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", "not-a-u64", 30L, listOf(a0))
        }.isFailure)
    }

    @Test fun visibilityMaskMatchesDesktopLegacyAndMinutesSemantics() {
        val base = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", null, 1L, listOf(DrawingAnchor(1_700_000_000_000L, 100.0))
        )
        fun withMask(mask: Long): WorkspaceDrawing {
            val shape = base.shape + ("visibility" to mapOf("mask" to mask))
            return WorkspaceDrawing.read(base.name, base.document + ("drawing" to mapOf("Shape" to shape)))
        }
        // Legacy pre-minutes mask (63 = all 6 original rows, no HAS_MINUTES bit) shows on minutes too.
        val legacyAll = withMask(63L)
        assertTrue(legacyAll.visibleOn(Interval.FIVE))
        assertTrue(legacyAll.visibleOn(Interval.DAY))
        // Legacy daily+weekly only (bit 1 + bit 2 = 6, no Hours bit) hides minutes and hours.
        val dailyWeekly = withMask(6L)
        assertFalse(dailyWeekly.visibleOn(Interval.FIVE))
        assertFalse(dailyWeekly.visibleOn(Interval.HOUR))
        assertTrue(dailyWeekly.visibleOn(Interval.DAY))
        assertTrue(dailyWeekly.visibleOn(Interval.WEEK))
        // Explicit minutes off with HAS_MINUTES set (0b1011_1111 = 191): hides 5m, shows 1h/1D.
        val minutesOff = withMask(191L)
        assertFalse(minutesOff.visibleOn(Interval.FIVE))
        assertTrue(minutesOff.visibleOn(Interval.HOUR))
        assertTrue(minutesOff.visibleOn(Interval.DAY))
        // Damaged mask 0 falls back to visible everywhere.
        assertTrue(withMask(0L).visibleOn(Interval.MINUTE))
    }

    @Test fun layoutReplaceSlotPreservesDesktopOnlyFieldsAndGrid() {
        val desk = WorkspaceLayout.read(
            "layout.77",
            mapOf(
                "id" to 77L,
                "name" to "Desk",
                "timeframe" to "Hour",
                "charts" to listOf(
                    mapOf(
                        "id" to 57L, "source" to "yahoo", "symbol" to "SPY", "timeframe" to null,
                        "session" to "Extended", "extended_days" to true,
                        "indicators" to mapOf("show_ema" to true, "ema_period" to 41L)
                    ),
                    mapOf("id" to 58L, "source" to "yahoo", "symbol" to "NVDA", "timeframe" to "5m", "session" to null)
                ),
                "columns" to listOf(
                    mapOf("id" to 60L, "width" to 2L, "chart_ids" to listOf(57L), "heights" to listOf(1L), "horizontal" to false),
                    mapOf("id" to 61L, "width" to 3L, "chart_ids" to listOf(58L), "heights" to listOf(1L), "horizontal" to false)
                )
            ),
            tag = mapOf("seq" to 3L),
            draft = null
        )
        val spy = Instrument("YAHOO", "SPY")
        val updated = desk.renamed("Mobile Desk").replaceSlot("58", LayoutSlot(spy, "15m"))
        assertEquals("Mobile Desk", updated.title)
        val charts = updated.fields["charts"] as List<*>
        val first = charts[0] as Map<*, *>
        val second = charts[1] as Map<*, *>
        assertEquals(mapOf("show_ema" to true, "ema_period" to 41L), first["indicators"])
        assertEquals(true, first["extended_days"])
        assertEquals("SPY", second["symbol"])
        assertEquals("15m", second["timeframe"])
        assertEquals(desk.fields["columns"], updated.fields["columns"])
    }

    @Test fun chartCoordRoundTripsTimeAndPriceAcrossViewport() {
        val series = Series(Instrument("YAHOO", "SPY"), Interval.FIVE)
        val bars = List(120) { i ->
            val p = 200.0 + i * 0.5
            Candle(1_700_000_000L + i * 300L, p, p + 1.0, p - 1.0, p + 0.2, 100.0)
        }
        val history = History(series, bars, bars.last().time)
        val viewport = Viewport().apply { fit(bars) }
        val width = 1000f
        val height = 800f

        val targetTimeMs = (1_700_000_000L + 95 * 300L) * 1000L + 150_000L
        val targetPrice = 247.75
        val x = ChartCoord.timeToX(targetTimeMs, history, viewport, width)
        val y = ChartCoord.priceToY(targetPrice, viewport, height)
        assertTrue(x in 0f..width && y in 0f..height)
        assertEquals(targetTimeMs.toDouble(), ChartCoord.xToTimeMs(x, history, viewport, width).toDouble(), 200.0)
        assertEquals(targetPrice, ChartCoord.yToPrice(y, viewport, height), 1e-4)
    }
}
