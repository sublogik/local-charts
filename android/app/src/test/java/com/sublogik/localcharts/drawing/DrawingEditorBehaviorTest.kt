package com.sublogik.localcharts.drawing

import com.sublogik.localcharts.model.Candle
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.nio.file.Files
import java.util.regex.Pattern

class DrawingEditorBehaviorTest {

    private class FakeCoords(
        override val candles: List<Candle> = DrawingToolsCatalogAndCodecTest.defaultCandles(),
        override val plotWidth: Float = 800f,
        override val plotHeight: Float = 500f,
        override val dp: Float = 2f,
        override val logarithmic: Boolean = false,
        override val intervalMs: Long = 3_600_000L
    ) : ChartCoords {
        private val minPrice = 80.0
        private val maxPrice = 140.0
        override fun barIndexAtTime(timeMs: Long): Double = (timeMs - candles.first().time * 1000L).toDouble() / intervalMs
        override fun timeAtBarIndex(index: Double): Long = candles.first().time * 1000L + (index * intervalMs).toLong()
        override fun timeToX(timeMs: Long): Float = ((barIndexAtTime(timeMs) / candles.lastIndex) * plotWidth).toFloat()
        override fun xToTime(x: Float): Long = timeAtBarIndex(((x / plotWidth) * candles.lastIndex).toDouble())
        override fun priceToY(price: Double): Float = (((maxPrice - price) / (maxPrice - minPrice)) * plotHeight).toFloat()
        override fun yToPrice(y: Float): Double = maxPrice - (y / plotHeight) * (maxPrice - minPrice)
    }

    @Test
    fun ohlcCandleSnappingRespectsOffWeakAndStrongModes() {
        val coords = FakeCoords()
        val bar = coords.candles[15]
        val bx = coords.timeToX(bar.time * 1000L)
        val highY = coords.priceToY(bar.high)

        // Near the candle's high (within 20 dp = 40 px): Weak and Strong both snap exactly to bar.high
        val nearX = bx + 6f
        val nearY = highY + 8f
        val off = DrawingGeometry.snapAnchor(nearX, nearY, coords, MagnetMode.OFF)
        val weakNear = DrawingGeometry.snapAnchor(nearX, nearY, coords, MagnetMode.WEAK)
        val strongNear = DrawingGeometry.snapAnchor(nearX, nearY, coords, MagnetMode.STRONG)

        assertNotEquals(bar.high, off.price, 1e-4)
        assertEquals(bar.time * 1000L, weakNear.timeMs)
        assertEquals(bar.high, weakNear.price, 1e-9)
        assertEquals(bar.time * 1000L, strongNear.timeMs)
        assertEquals(bar.high, strongNear.price, 1e-9)

        // Far away from OHLC (100 px > 20 dp): Weak stays raw, Strong still snaps to nearest OHLC
        val farY = highY - 100f
        val weakFar = DrawingGeometry.snapAnchor(bx, farY, coords, MagnetMode.WEAK)
        val strongFar = DrawingGeometry.snapAnchor(bx, farY, coords, MagnetMode.STRONG)
        assertNotEquals(bar.high, weakFar.price, 1e-2)
        assertEquals(bar.high, strongFar.price, 1e-9)
    }

    @Test
    fun antiLiftoffFilterRollsBackSuddenReleaseSpike() {
        val filter = LiftoffFilter()
        filter.record(100f, 200f, 1000L)
        filter.record(101f, 200f, 1040L)
        // Sudden 18 px jump 10 ms before UP (thumb roll-off)
        filter.record(119f, 212f, 1085L)
        val resolved = filter.resolveUp(120f, 213f, 1095L, dp = 2f)
        assertEquals(101f, resolved.x, 0.01f)
        assertEquals(200f, resolved.y, 0.01f)

        // Normal smooth release keeps final point
        filter.reset()
        filter.record(100f, 200f, 2000L)
        filter.record(102f, 201f, 2050L)
        val smooth = filter.resolveUp(103f, 201f, 2060L, dp = 2f)
        assertEquals(103f, smooth.x, 0.01f)
        assertEquals(201f, smooth.y, 0.01f)
    }

    @Test
    fun repeatDrawingModeAndMultiPointPromptsWorkCleanly() {
        val coords = FakeCoords()
        val engine = DrawingEngine(initialMarket = "YAHOO:AAPL", initialKeepDrawing = true)
        engine.selectTool(DrawingTool.HORIZONTAL_LINE)
        val d1 = engine.placePoint(Anchor(coords.timeAtBarIndex(5.0), 105.0), coords)
        assertNotNull(d1)
        assertEquals(DrawingTool.HORIZONTAL_LINE, engine.activeTool) // Stays armed!
        val d2 = engine.placePoint(Anchor(coords.timeAtBarIndex(10.0), 115.0), coords)
        assertNotNull(d2)
        assertEquals(2, engine.drawings.size)

        // Turn repeat OFF -> returns to Cursor & selects placed drawing
        assertFalse(engine.toggleKeepDrawing())
        val d3 = engine.placePoint(Anchor(coords.timeAtBarIndex(15.0), 120.0), coords)
        assertNotNull(d3)
        assertNull(engine.activeTool)
        assertEquals(d3!!.id, engine.selectedId)

        // Multi-point Head & Shoulders (7 points): prompt updates, Undo point & Cancel work
        engine.selectTool(DrawingTool.HEAD_AND_SHOULDERS)
        assertEquals(0, engine.placementPrompt()!!.placedCount)
        assertEquals(7, engine.placementPrompt()!!.requiredCount)
        assertFalse(engine.placementPrompt()!!.canUndoPoint)

        engine.placePoint(Anchor(coords.timeAtBarIndex(1.0), 100.0), coords)
        engine.placePoint(Anchor(coords.timeAtBarIndex(3.0), 110.0), coords)
        assertEquals(2, engine.placementPrompt()!!.placedCount)
        assertTrue(engine.placementPrompt()!!.canUndoPoint)
        assertTrue(engine.undoDraftPoint())
        assertEquals(1, engine.placementPrompt()!!.placedCount)

        engine.cancelDraft()
        assertNull(engine.activeTool)
        assertFalse(engine.hasDraft)
        assertEquals(3, engine.drawings.size) // No stray partial H&S added!
    }

    @Test
    fun pinchPreviewClearAndFreehandDiscardLeaveCleanDraftState() {
        val coords = FakeCoords()
        val engine = DrawingEngine(initialMarket = "YAHOO:NVDA")

        // 1. Mid-placement pinch: point 1 is kept, live preview cleared cleanly
        engine.selectTool(DrawingTool.TREND_LINE)
        val p1 = Anchor(coords.timeAtBarIndex(5.0), 100.0)
        val pPreview = Anchor(coords.timeAtBarIndex(15.0), 115.0)
        assertNull(engine.placePoint(p1, coords))
        engine.updatePreview(pPreview, coords)
        assertEquals(pPreview, engine.draftPreview)
        engine.clearPreview()
        assertNull(engine.draftPreview)
        assertEquals(listOf(p1), engine.draftAnchors)

        // 2. Temporary ruler preview cleared on pinch cancel without stranding ruler
        engine.selectTool(DrawingTool.RULER)
        engine.placePoint(p1, coords)
        engine.updatePreview(pPreview, coords)
        assertNotNull(engine.ruler)
        engine.undoDraftPoint()
        engine.clearPreview()
        assertNull(engine.ruler)
        assertNull(engine.draftPreview)
        assertTrue(engine.draftAnchors.isEmpty())

        // 3. Freehand stroke cancel discards unfinished stroke while keeping tool armed
        engine.selectTool(DrawingTool.BRUSH)
        engine.beginFreehand(p1)
        engine.appendFreehand(pPreview, coords)
        assertEquals(2, engine.draftAnchors.size)
        engine.discardFreehandDraft()
        assertTrue(engine.draftAnchors.isEmpty())
        assertNull(engine.draftPreview)
        assertEquals(DrawingTool.BRUSH, engine.activeTool)
        assertTrue(engine.drawings.isEmpty())
    }

    @Test
    fun lockVisibilityDuplicateStackingDeleteAndUndoRedoWorkEndToEnd() {
        val coords = FakeCoords()
        val engine = DrawingEngine(initialMarket = "BINANCE:ETHUSDT")
        engine.selectTool(DrawingTool.TREND_LINE)
        val a = Anchor(coords.timeAtBarIndex(5.0), 100.0)
        val b = Anchor(coords.timeAtBarIndex(20.0), 120.0)
        engine.placePoint(a, coords)
        val first = engine.placePoint(b, coords)!!

        // Lock prevents handle & body drag
        assertTrue(engine.toggleLock(first.id))
        val locked = engine.drawings.single()
        assertTrue(locked.locked)
        assertEquals(locked, DrawingGeometry.moveHandle(locked, 0, Anchor(a.timeMs, 110.0)))
        assertEquals(locked, DrawingGeometry.moveBody(locked, 40f, 40f, coords))
        assertTrue(engine.toggleLock(first.id)) // Unlock

        // Duplicate creates distinct ID on top of original
        val dup = engine.duplicate(first.id, timeOffsetMs = 0L, priceOffset = 0.0)!!
        assertNotEquals(first.id, dup.id)
        assertTrue(dup.z > first.z)
        assertEquals(2, engine.drawings.size)

        // Stacking order controls pickTopmost when overlapping
        val overlap = dup.copy(anchors = first.anchors)
        engine.liveReplace(overlap)
        val midX = coords.timeToX((a.timeMs + b.timeMs) / 2)
        val midY = coords.priceToY((a.price + b.price) / 2)
        assertEquals(dup.id, DrawingGeometry.pickTopmost(engine.drawings, midX, midY, coords)?.id)
        assertTrue(engine.sendToBack(dup.id))
        assertEquals(first.id, DrawingGeometry.pickTopmost(engine.drawings, midX, midY, coords)?.id)
        assertTrue(engine.bringToFront(dup.id))
        assertEquals(dup.id, DrawingGeometry.pickTopmost(engine.drawings, midX, midY, coords)?.id)

        // Visibility hides drawing from hit-testing
        assertTrue(engine.toggleHidden(dup.id))
        assertEquals(first.id, DrawingGeometry.pickTopmost(engine.drawings, midX, midY, coords)?.id)
        assertTrue(engine.toggleHidden(dup.id))

        // Delete + Undo + Redo
        assertTrue(engine.delete(first.id))
        assertEquals(1, engine.drawings.size)
        assertTrue(engine.undo())
        assertEquals(2, engine.drawings.size)
        assertTrue(engine.redo())
        assertEquals(1, engine.drawings.size)

        // Reverse Long/Short position swaps target & stop
        engine.selectTool(DrawingTool.LONG_POSITION)
        val pos = engine.placePoint(Anchor(coords.timeAtBarIndex(10.0), 100.0), coords)!!
        val oldTarget = pos.anchors[1]
        val oldStop = pos.anchors[2]
        assertTrue(engine.reversePosition(pos.id))
        val rev = engine.drawings.first { it.id == pos.id }
        assertEquals(DrawingTool.SHORT_POSITION, rev.tool)
        assertEquals(oldStop, rev.anchors[1])
        assertEquals(oldTarget, rev.anchors[2])
    }

    @Test
    fun searchAndFavoritesFilterAndPersistOrder() {
        val fibs = DrawingTool.search("fibonacci")
        assertTrue(fibs.contains(DrawingTool.FIB_RETRACEMENT))
        assertTrue(fibs.contains(DrawingTool.FIB_SPIRAL))
        assertTrue(fibs.size >= 10)

        val hs = DrawingTool.search("shoulder")
        assertEquals(listOf(DrawingTool.HEAD_AND_SHOULDERS), hs)

        val rulerResults = DrawingTool.search("ruler", includeRuler = true)
        assertTrue(DrawingTool.RULER in rulerResults)
        assertFalse(DrawingTool.RULER in DrawingTool.search("ruler", includeRuler = false))

        val engine = DrawingEngine(initialFavorites = listOf(DrawingTool.TREND_LINE))
        assertTrue(engine.toggleFavorite(DrawingTool.GANN_FAN))
        assertEquals(listOf(DrawingTool.TREND_LINE, DrawingTool.GANN_FAN), engine.favoriteTools)
        assertFalse(engine.toggleFavorite(DrawingTool.RULER)) // Temporary ruler cannot be starred
        assertFalse(engine.toggleFavorite(DrawingTool.TREND_LINE)) // Unstar
        assertEquals(listOf(DrawingTool.GANN_FAN), engine.favoriteTools)
    }

    @Test
    fun storeRoundTripsOfflineByContractHandlesImagesAndSurfacesFailedSaves() {
        val tmpRoot = Files.createTempDirectory("lc-drawing-store").toFile()
        try {
            val store = DrawingStore(tmpRoot)
            val coords = FakeCoords()
            val market = "IBKR:ES|202606|CME|USD"
            val d1 = DrawingGeometry.buildDrawing(
                DrawingTool.TREND_LINE, ChartDrawing.newId(), market,
                listOf(Anchor(coords.timeAtBarIndex(2.0), 100.0), Anchor(coords.timeAtBarIndex(12.0), 115.0)),
                ChartDrawing.Z_STEP
            )!!
            val d2 = DrawingGeometry.buildDrawing(
                DrawingTool.FIB_RETRACEMENT, ChartDrawing.newId(setOf(d1.id)), market,
                listOf(Anchor(coords.timeAtBarIndex(4.0), 95.0), Anchor(coords.timeAtBarIndex(24.0), 125.0)),
                ChartDrawing.Z_STEP * 2
            )!!

            assertTrue(store.save(market, listOf(d1, d2)).isSuccess)
            val loaded = store.load(market).getOrThrow()
            assertEquals(2, loaded.size)
            assertEquals(listOf(d1.id, d2.id), loaded.map { it.id })

            // Different market stays isolated
            assertTrue(store.load("YAHOO:^GSPC").getOrThrow().isEmpty())

            // Content-addressed PNG asset round-trip & invalid payload rejection
            val fakePng = byteArrayOf(0x89.toByte(), 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4)
            val hash = store.saveImageAsset(fakePng).getOrThrow()
            assertEquals(64, hash.length)
            assertArrayEquals(fakePng, store.loadImageAsset(hash))
            assertTrue(store.saveImageAsset(byteArrayOf(0, 1, 2, 3)).isFailure)

            // Failed save: point DrawingStore at a regular file instead of directory -> returns Failure cleanly
            val blocker = File(tmpRoot, "blocked-root").apply { writeText("not a dir") }
            val brokenStore = DrawingStore(blocker)
            assertTrue(brokenStore.save(market, listOf(d1)).isFailure)
        } finally {
            tmpRoot.deleteRecursively()
        }
    }

    @Test
    fun all9LocaleCatalogsContainEveryDrawingStringWithMatchingPlaceholders() {
        val resDir = locateResDir()
        val baseFile = File(resDir, "values/strings.xml")
        assertTrue("Base strings.xml not found at ${baseFile.path}", baseFile.isFile)
        val baseEntries = parseDrawStrings(baseFile)
        assertTrue("Expected >= 60 draw_* strings, got ${baseEntries.size}", baseEntries.size >= 60)

        val locales = listOf(
            "values-de", "values-es", "values-fr", "values-hi",
            "values-pl", "values-ru", "values-zh", "values-b+zh+Hant"
        )
        for (loc in locales) {
            val file = File(resDir, "$loc/strings.xml")
            assertTrue("Missing $loc/strings.xml", file.isFile)
            val entries = parseDrawStrings(file)
            for ((key, baseVal) in baseEntries) {
                val translated = entries[key]
                assertNotNull("Missing key '$key' in $loc/strings.xml", translated)
                assertTrue("Empty key '$key' in $loc/strings.xml", translated!!.isNotBlank())
                assertEquals(
                    "Placeholder mismatch for '$key' in $loc/strings.xml",
                    placeholders(baseVal), placeholders(translated)
                )
            }
        }
    }

    private fun locateResDir(): File {
        val candidates = listOf(
            File("src/main/res"),
            File("app/src/main/res"),
            File("android/app/src/main/res")
        )
        return candidates.firstOrNull { File(it, "values/strings.xml").isFile }
            ?: error("Could not locate android res directory from ${File(".").absolutePath}")
    }

    private fun parseDrawStrings(file: File): Map<String, String> {
        val text = file.readText(Charsets.UTF_8)
        val matcher = Pattern.compile("""<string name="(draw_[^"]+)">([^<]*)</string>""").matcher(text)
        val map = linkedMapOf<String, String>()
        while (matcher.find()) {
            map[matcher.group(1)!!] = matcher.group(2)!!
        }
        return map
    }

    private fun placeholders(s: String): List<String> =
        Regex("""%\d+\$[sd]""").findAll(s).map { it.value }.sorted().toList()
}
