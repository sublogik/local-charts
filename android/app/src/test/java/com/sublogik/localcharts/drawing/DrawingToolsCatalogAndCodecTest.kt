package com.sublogik.localcharts.drawing

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.sync.WorkspaceDrawing
import org.junit.Assert.*
import org.junit.Test
import kotlin.math.abs

class DrawingToolsCatalogAndCodecTest {

    private class FakeCoords(
        override val candles: List<Candle> = defaultCandles(),
        override val plotWidth: Float = 800f,
        override val plotHeight: Float = 500f,
        override val dp: Float = 2f,
        override val logarithmic: Boolean = false,
        override val intervalMs: Long = 3_600_000L
    ) : ChartCoords {
        private val minPrice = 80.0
        private val maxPrice = 140.0

        override fun barIndexAtTime(timeMs: Long): Double {
            val base = candles.first().time * 1000L
            return (timeMs - base).toDouble() / intervalMs.toDouble()
        }

        override fun timeAtBarIndex(index: Double): Long {
            val base = candles.first().time * 1000L
            return base + (index * intervalMs).toLong()
        }

        override fun timeToX(timeMs: Long): Float =
            ((barIndexAtTime(timeMs) / candles.lastIndex.coerceAtLeast(1)) * plotWidth).toFloat()

        override fun xToTime(x: Float): Long =
            timeAtBarIndex(((x / plotWidth) * candles.lastIndex.coerceAtLeast(1)).toDouble())

        override fun priceToY(price: Double): Float =
            (((maxPrice - price) / (maxPrice - minPrice)) * plotHeight).toFloat()

        override fun yToPrice(y: Float): Double =
            maxPrice - (y / plotHeight) * (maxPrice - minPrice)
    }

    private fun sampleAnchorsFor(tool: DrawingTool, coords: ChartCoords): List<Anchor> {
        val count = when (val p = tool.placement) {
            PlacementMode.Single -> 1
            is PlacementMode.FixedPoints -> p.count
            PlacementMode.Freehand -> 6
            is PlacementMode.Open -> 4
        }
        return List(count) { i ->
            val barIdx = 5 + i * 5
            val price = when (i % 4) {
                0 -> 100.0 + i * 2.0
                1 -> 118.0 - i
                2 -> 104.0 + i
                else -> 124.0 - i * 0.5
            }
            Anchor(coords.timeAtBarIndex(barIdx.toDouble()), price)
        }
    }

    @Test
    fun catalogMatchesAll86DesktopToolsPlusTemporaryRulerExactly() {
        assertEquals(86, DrawingTool.ALL_86.size)
        assertEquals(87, DrawingTool.ALL_WITH_RULER.size)
        assertEquals(86, DrawingTool.ALL_86.map { it.desktopId }.toSet().size)
        assertTrue(DrawingTool.RULER.isTemporary)
        assertEquals(1, DrawingTool.entries.count { it.isTemporary })

        // Verify exact family breakdown matches desktop Tool::GROUPED (13+4+11+4+14+12+16+12 = 86)
        assertEquals(13, DrawingTool.inFamily(DrawingFamily.LINES_CHANNELS).size)
        assertEquals(4, DrawingTool.inFamily(DrawingFamily.PITCHFORKS).size)
        assertEquals(11, DrawingTool.inFamily(DrawingFamily.FIBONACCI).size)
        assertEquals(4, DrawingTool.inFamily(DrawingFamily.GANN).size)
        assertEquals(14, DrawingTool.inFamily(DrawingFamily.PATTERNS_WAVES).size)
        assertEquals(12, DrawingTool.inFamily(DrawingFamily.FORECAST_VOLUME).size)
        assertEquals(16, DrawingTool.inFamily(DrawingFamily.SHAPES_BRUSHES).size)
        assertEquals(12, DrawingTool.inFamily(DrawingFamily.ANNOTATIONS_CONTENT).size)
        assertEquals(1, DrawingTool.inFamily(DrawingFamily.MEASURE).size)

        // Spot-check round-trip desktopId lookup for all 87 tools
        for (tool in DrawingTool.ALL_WITH_RULER) {
            assertEquals(tool, DrawingTool.fromDesktopId(tool.desktopId))
            assertTrue("Step prompt missing for $tool", tool.stepPrompt(0).isNotBlank())
        }
    }

    @Test
    fun everySingleOneOfThe86ToolsPlacesProjectsHitTestsDragsAndRoundTripsDesktopSchema() {
        val coords = FakeCoords()
        val market = "IBKR:ES|202606|CME|USD"

        for (tool in DrawingTool.ALL_86) {
            val engine = DrawingEngine(initialMarket = market, initialKeepDrawing = false)
            engine.selectTool(tool)
            val anchors = sampleAnchorsFor(tool, coords)

            val placed: ChartDrawing? = when (val mode = tool.placement) {
                PlacementMode.Freehand -> {
                    engine.beginFreehand(anchors.first())
                    for (a in anchors.drop(1)) engine.appendFreehand(a, coords)
                    engine.finishFreehand(coords)
                }
                is PlacementMode.Open -> {
                    for (a in anchors) assertNull(engine.placePoint(a, coords))
                    engine.finishDraft(coords, close = mode.closable)
                }
                PlacementMode.Single -> engine.placePoint(anchors.first(), coords)
                is PlacementMode.FixedPoints -> {
                    var res: ChartDrawing? = null
                    for ((i, a) in anchors.withIndex()) {
                        res = engine.placePoint(a, coords)
                        if (i < mode.count - 1) assertNull("Early commit for $tool at $i", res)
                    }
                    res
                }
            }

            assertNotNull("Failed to place $tool", placed)
            val drawing = placed!!
            assertEquals(tool, drawing.tool)
            assertEquals(market, drawing.market)
            assertTrue("ID out of desktop SyncedDrawing range for $tool", drawing.id in ChartDrawing.FIRST_ID until ChartDrawing.END_ID)

            // 1. Projection yields non-empty geometry & handles
            val proj = DrawingGeometry.project(drawing, coords)
            assertTrue("No handles projected for $tool", proj.handles.isNotEmpty())
            val primitiveCount = proj.segments.size + proj.polylines.size + proj.rects.size +
                proj.circles.size + proj.ovals.size + proj.arcs.size + proj.labels.size + proj.images.size
            assertTrue("No geometry projected for $tool", primitiveCount > 0)

            // 2. Selection hit-testing: handle hit within 22 dp and pickTopmost finds the drawing
            val h0 = proj.handles.first()
            assertEquals("Handle hit failed for $tool", 0, DrawingGeometry.hitTestHandle(proj, h0.x + 5f, h0.y - 5f, coords.dp))
            assertEquals("Topmost pick failed for $tool", drawing.id, DrawingGeometry.pickTopmost(listOf(drawing), h0.x, h0.y, coords)?.id)
            assertNull("Miss test failed for $tool", DrawingGeometry.hitTestHandle(proj, h0.x + 200f, h0.y + 200f, coords.dp))

            // 3. Handle drag moves anchor (or price/time per constraint)
            val dragTarget = Anchor(drawing.anchors[0].timeMs + coords.intervalMs * 2, drawing.anchors[0].price + 3.5)
            val afterHandle = DrawingGeometry.moveHandle(drawing, 0, dragTarget)
            assertNotEquals("Handle drag did not move $tool", drawing.anchors[0], afterHandle.anchors[0])

            // 4. Body drag translates drawing
            val afterBody = DrawingGeometry.moveBody(drawing, 24f, -18f, coords)
            assertNotEquals("Body drag did not move $tool", drawing.anchors, afterBody.anchors)

            // 5. Desktop SyncedDrawing JSON round-trip AND WorkspaceDrawing.read verification!
            val workspaceDoc = DrawingCodec.toWorkspaceDocument(drawing)
            val wsParsed = WorkspaceDrawing.read(drawing.syncName, workspaceDoc)
            assertEquals(market, wsParsed.market)
            assertEquals(drawing.z, wsParsed.z)

            val json = DrawingCodec.encodeListToJson(listOf(drawing))
            val decodedList = DrawingCodec.decodeListFromJson(json)
            assertEquals("JSON round-trip count for $tool", 1, decodedList.size)
            val back = decodedList.single()
            assertEquals("Tool mismatch after round-trip for $tool", drawing.tool, back.tool)
            assertEquals("ID mismatch after round-trip for $tool", drawing.id, back.id)
            assertEquals("Market mismatch after round-trip for $tool", drawing.market, back.market)
            assertEquals("Anchors count mismatch for $tool", drawing.anchors.size, back.anchors.size)
            for (i in drawing.anchors.indices) {
                assertEquals(drawing.anchors[i].timeMs, back.anchors[i].timeMs)
                assertEquals(drawing.anchors[i].price, back.anchors[i].price, 1e-6)
            }
        }
    }

    @Test
    fun temporaryRulerMeasuresAccuratelyAndIsNeverPersistedOrUndone() {
        val coords = FakeCoords()
        val engine = DrawingEngine(initialMarket = "BINANCE:BTCUSDT")
        var persistCalls = 0
        engine.onPersistNeeded = { _, _ -> persistCalls++ }

        engine.selectTool(DrawingTool.RULER)
        val a = Anchor(coords.timeAtBarIndex(10.0), 100.0)
        val b = Anchor(coords.timeAtBarIndex(20.0), 115.0)
        assertNull(engine.placePoint(a, coords))
        assertNull(engine.placePoint(b, coords))

        val m = engine.ruler
        assertNotNull(m)
        assertEquals(15.0, m!!.priceDelta, 1e-9)
        assertEquals(15.0, m.percentDelta!!, 1e-9)
        assertEquals(10, m.barCount)
        assertEquals(10 * coords.intervalMs, m.durationMs)
        assertTrue((m.volumeSum ?: 0.0) > 0.0)

        // Never in persisted list, never persisted, never in undo stack
        assertTrue(engine.drawings.isEmpty())
        assertEquals(0, persistCalls)
        assertFalse(engine.canUndo)
        assertNull(engine.activeTool) // Auto-disarmed when keepDrawing=false

        assertTrue(engine.dismissRuler())
        assertNull(engine.ruler)
    }

    @Test
    fun desktopUnknownFieldsSurviveCodecRoundTrip() {
        val coords = FakeCoords()
        val d = DrawingGeometry.buildDrawing(
            tool = DrawingTool.TREND_LINE,
            id = ChartDrawing.FIRST_ID + 42L,
            market = "YAHOO:NVDA",
            rawAnchors = listOf(Anchor(coords.timeAtBarIndex(2.0), 100.0), Anchor(coords.timeAtBarIndex(12.0), 120.0)),
            z = 2048L
        )!!.copy(rawExtras = mapOf("filing" to mapOf("name" to "Weekly resistance", "pane" to 3L)))

        val doc = DrawingCodec.toWorkspaceDocument(d)
        val back = DrawingCodec.fromWorkspaceDocument(doc)!!
        assertEquals(d.rawExtras, back.rawExtras)
        // Still passes WorkspaceDrawing.read!
        assertEquals("YAHOO:NVDA", WorkspaceDrawing.read(d.syncName, doc).market)
    }

    @Test
    fun desktopPostCardSizeAndNestedStyleAndVisibilityMaskSurviveRoundTrip() {
        val id = ChartDrawing.FIRST_ID + 99L
        val avatarHash = "a".repeat(64)
        val desktopPostDoc: Map<String, Any?> = linkedMapOf(
            "id" to id,
            "scope" to "global",
            "market" to "BINANCE:BTCUSDT",
            "z" to 4096L,
            "drawing" to mapOf(
                "Shape" to linkedMapOf(
                    "id" to id,
                    "since" to 5L,
                    "geometry" to mapOf(
                        "card" to mapOf(
                            "anchor" to mapOf("time_ms" to 1_700_000_000_000L, "price" to 105.0),
                            "card" to linkedMapOf(
                                "link" to mapOf("id" to 1750000000000000000L, "handle" to "analyst"),
                                "size" to listOf(420.0, 210.0),
                                "meta" to mapOf(
                                    "title" to "Breakout",
                                    "author" to "Analyst",
                                    "excerpt" to "Watch 105",
                                    "fetched_at_ms" to 1_700_000_123_000L,
                                    "avatar" to avatarHash
                                ),
                                "collapsed" to true,
                                "local_text" to "My local note"
                            )
                        )
                    ),
                    "style" to linkedMapOf(
                        "stroke" to mapOf("color" to listOf(41, 98, 255, 255), "width" to 2.0, "dash" to "solid"),
                        "text" to mapOf(
                            "color" to listOf(255, 255, 255, 255), "size" to 14.0, "bold" to false, "italic" to false,
                            "align" to "left", "valign" to "top", "orientation" to "horizontal"
                        ),
                        "middle_line" to mapOf("enabled" to true, "color" to listOf(10, 20, 30, 255), "width" to 1.5, "dash" to "dashed"),
                        "fib" to mapOf("reverse" to true, "log_levels" to true),
                        "stats" to mapOf("price_range" to true, "bars" to true),
                        "middle_point" to true
                    ),
                    "visibility" to mapOf("mask" to 130L), // HAS_MINUTES (128) | Days (2) -> Days only
                    "text" to "",
                    "locked" to false,
                    "hidden" to false
                )
            )
        )

        val decoded = DrawingCodec.fromWorkspaceDocument(desktopPostDoc)!!
        assertEquals(DrawingTool.POST, decoded.tool)
        assertEquals(420f, decoded.post!!.sizeWidth, 0.01f)
        assertEquals(210f, decoded.post!!.sizeHeight, 0.01f)
        assertEquals(1_700_000_123_000L, decoded.post!!.fetchedAtMs)
        assertEquals(avatarHash, decoded.post!!.avatar)
        assertEquals("My local note", decoded.post!!.localText)
        assertTrue(decoded.post!!.collapsed)
        // Desktop visibility mask (Days only) honored!
        assertTrue(decoded.isVisibleOn("1D"))
        assertFalse(decoded.isVisibleOn("5m"))
        assertFalse(decoded.isVisibleOn("1h"))

        // Re-encode after a phone style tweak -> verify all desktop-only nested fields & Post size survive!
        val edited = decoded.copy(style = decoded.style.copy(strokeWidth = 3f))
        val reEncoded = DrawingCodec.toWorkspaceDocument(edited)
        WorkspaceDrawing.read(edited.syncName, reEncoded) // Must pass WorkspaceDrawing.read!

        @Suppress("UNCHECKED_CAST")
        val shape = (reEncoded["drawing"] as Map<String, Any?>)["Shape"] as Map<String, Any?>
        @Suppress("UNCHECKED_CAST")
        val cardOut = ((shape["geometry"] as Map<String, Any?>)["card"] as Map<String, Any?>)["card"] as Map<String, Any?>
        assertEquals(listOf(420.0, 210.0), cardOut["size"])
        assertEquals("My local note", cardOut["local_text"])
        @Suppress("UNCHECKED_CAST")
        val metaOut = cardOut["meta"] as Map<String, Any?>
        assertEquals(avatarHash, metaOut["avatar"])
        assertEquals(1_700_000_123_000L, metaOut["fetched_at_ms"])

        @Suppress("UNCHECKED_CAST")
        val styleOut = shape["style"] as Map<String, Any?>
        assertEquals(mapOf("reverse" to true, "log_levels" to true), styleOut["fib"])
        assertEquals(mapOf("price_range" to true, "bars" to true), styleOut["stats"])
        assertEquals(true, styleOut["middle_point"])
        @Suppress("UNCHECKED_CAST")
        val textOut = styleOut["text"] as Map<String, Any?>
        assertEquals("left", textOut["align"])
        assertEquals("top", textOut["valign"])
        assertEquals("horizontal", textOut["orientation"])
        @Suppress("UNCHECKED_CAST")
        val middleOut = styleOut["middle_line"] as Map<String, Any?>
        assertEquals(listOf(10, 20, 30, 255), middleOut["color"])
        assertEquals(1.5, middleOut["width"])
        @Suppress("UNCHECKED_CAST")
        val visOut = shape["visibility"] as Map<String, Any?>
        assertEquals(130L, visOut["mask"])

        // Phone-created POST also emits required desktop LinkCard.size default [338.0, 180.0]
        val phonePost = DrawingGeometry.buildDrawing(
            DrawingTool.POST, ChartDrawing.FIRST_ID + 100L, "YAHOO:AAPL",
            listOf(Anchor(1_700_000_000_000L, 150.0)), 1024L
        )!!
        val phoneDoc = DrawingCodec.toWorkspaceDocument(phonePost)
        @Suppress("UNCHECKED_CAST")
        val phoneCard = ((((phoneDoc["drawing"] as Map<String, Any?>)["Shape"] as Map<String, Any?>)["geometry"] as Map<String, Any?>)["card"] as Map<String, Any?>)["card"] as Map<String, Any?>
        assertEquals(listOf(338.0, 180.0), phoneCard["size"])
    }

    companion object {
        fun defaultCandles(): List<Candle> {
            val baseSec = 1_700_000_000L
            return List(60) { i ->
                val open = 100.0 + (i % 10) * 1.5
                val close = open + (if (i % 2 == 0) 2.0 else -1.5)
                val high = maxOf(open, close) + 2.5
                val low = minOf(open, close) - 2.0
                Candle(baseSec + i * 3600L, open, high, low, close, 1000.0 + i * 50.0)
            }
        }
    }
}
