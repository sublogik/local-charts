package com.sublogik.localcharts.ui

import com.sublogik.localcharts.drawing.*
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.sync.DrawingAnchor
import com.sublogik.localcharts.sync.DrawingChange
import com.sublogik.localcharts.sync.ExactJson
import com.sublogik.localcharts.sync.PhoneDrawingTool
import com.sublogik.localcharts.sync.WorkspaceArtwork
import com.sublogik.localcharts.sync.WorkspaceDrawing
import org.junit.Assert.*
import org.junit.Test
import java.math.BigInteger

class SyncedDrawingBridgeTest {

    private fun sampleCandles(): List<Candle> = List(30) { i ->
        val base = 100.0 + i * 0.5
        Candle(1_700_000_000L + i * 3_600L, base, base + 2.0, base - 1.5, base + 0.8, 1_000.0)
    }

    private fun anchorsFor(tool: DrawingTool): List<Anchor> {
        val count = when (val p = tool.placement) {
            PlacementMode.Single -> 1
            is PlacementMode.FixedPoints -> p.count
            PlacementMode.Freehand -> 5
            is PlacementMode.Open -> 4
        }
        return List(count) { i -> Anchor(1_700_000_000_000L + i * 3_600_000L, 100.0 + i * 2.5) }
    }

    @Test
    fun all86ToolsRoundTripBetweenDrawingEngineAndWorkspaceDrawingCanonically() {
        val candles = sampleCandles()
        val market = "YAHOO:MSFT"

        for (tool in DrawingTool.ALL_86) {
            val built = DrawingGeometry.buildDrawing(
                tool = tool,
                id = ChartDrawing.FIRST_ID + tool.ordinal + 100L,
                market = market,
                rawAnchors = anchorsFor(tool),
                z = (tool.ordinal + 1) * 10L,
                candles = candles,
                intervalMs = 3_600_000L,
                text = if (tool.supportsText) "Note ${tool.ordinal}" else ""
            )!!

            val ws = SyncedDrawingBridge.toWorkspaceDrawing(built, existing = null)
            assertEquals(built.syncName, ws.name)
            assertEquals(market, ws.market)

            // Ensure canonical Rust style contains no phone-only convenience keys
            val style = ExactJson.obj(ws.shape["style"])
            assertFalse("Non-Rust show_prices leaked for $tool", "show_prices" in style)
            assertFalse("Non-Rust show_labels leaked for $tool", "show_labels" in style)
            assertFalse("Non-Rust wave_degree leaked for $tool", "wave_degree" in style)
            assertTrue("Missing canonical stats for $tool", "stats" in style)
            assertTrue("Missing canonical middle_point for $tool", "middle_point" in style)

            val item = WorkspaceArtwork.Item(ws, tag = mapOf("seq" to 1L), parent = null, draft = null)
            val part = SyncedDrawingBridge.partition(listOf(item))
            assertEquals("Failed to decode $tool", 1, part.drawings.size)
            assertTrue("Unexpected fallback for $tool", part.fallbackItems.isEmpty())
            assertEquals(tool, part.drawings.single().tool)
        }
    }

    @Test
    fun ghostFeedHighBitUnsignedSeedSerializesAsUnsignedU64() {
        val highBitSigned = -255L // 0xFFFF_FFFF_FFFF_FF01uL = 18446744073709551361
        val expectedU64 = BigInteger("18446744073709551361")
        val ghost = ChartDrawing(
            id = ChartDrawing.FIRST_ID + 501L,
            market = "YAHOO:SPY",
            tool = DrawingTool.GHOST_FEED,
            anchors = listOf(Anchor(1_700_000_000_000L, 450.0), Anchor(1_700_003_600_000L, 460.0)),
            ghostSeed = highBitSigned
        )

        val ws = SyncedDrawingBridge.toWorkspaceDrawing(ghost, existing = null)
        val ghostBody = ExactJson.obj(ExactJson.obj(ws.shape["geometry"])["ghost"])
        val seedValue = ghostBody["seed"]
        assertEquals(expectedU64, seedValue)

        // Survives JSON encoding/decoding without becoming negative
        val json = DrawingCodec.encodeListToJson(listOf(ghost))
        assertTrue("JSON must encode unsigned u64 seed", json.contains("18446744073709551361"))
        assertFalse("JSON must not contain negative seed", json.contains("-255"))
        val backFromWs = DrawingCodec.fromWorkspaceDocument(ws.document)!!
        assertEquals(highBitSigned, backFromWs.ghostSeed)
        val backFromJson = DrawingCodec.decodeListFromJson(json).single()
        assertEquals(highBitSigned, backFromJson.ghostSeed)
    }

    @Test
    fun postCardEmitsExplicitNullHandleAndCanonicalSinceUpdatesOnEdit() {
        val basePost = ChartDrawing(
            id = ChartDrawing.FIRST_ID + 502L,
            market = "BINANCE:BTCUSDT",
            tool = DrawingTool.POST,
            anchors = listOf(Anchor(1_700_000_000_000L, 90_000.0)),
            post = PostRef(postId = 1750000000000000000L, handle = null, title = "X".repeat(900), excerpt = "short")
        )
        // Title > 800 does NOT trigger since=5 (Rust LinkCard::body() is local_text or excerpt!)
        val createdWs = SyncedDrawingBridge.toWorkspaceDrawing(basePost, existing = null)
        assertEquals(2L, createdWs.shape["since"])
        val link = ExactJson.obj(ExactJson.obj(ExactJson.obj(createdWs.shape["geometry"])["card"])["card"])["link"] as Map<*, *>
        assertTrue("Post link must include explicit handle key", link.containsKey("handle"))
        assertNull(link["handle"])

        // Editing to collapsed=true OR localText != null bumps since from 2 -> 5
        val item = WorkspaceArtwork.Item(createdWs, tag = mapOf("seq" to 1L), parent = null, draft = null)
        val collapsed = basePost.copy(post = basePost.post!!.copy(collapsed = true, localText = "note"))
        val patchedWs = SyncedDrawingBridge.toWorkspaceDrawing(collapsed, existing = item)
        assertEquals(5L, patchedWs.shape["since"])

        // Clearing collapsed & localText drops since back to 2 (or 4 when filed on a pane!)
        val reverted = basePost.copy(post = basePost.post!!.copy(collapsed = false, localText = null, excerpt = "short"))
        val revertedWs = SyncedDrawingBridge.toWorkspaceDrawing(reverted, existing = WorkspaceArtwork.Item(patchedWs, null, null, null))
        assertEquals(2L, revertedWs.shape["since"])

        // Table spreadsheet toggle updates since 2 <-> 5
        val table = ChartDrawing(
            id = ChartDrawing.FIRST_ID + 503L,
            market = "YAHOO:SPY",
            tool = DrawingTool.TABLE,
            anchors = listOf(Anchor(1_700_000_000_000L, 450.0)),
            table = TableContent(spreadsheet = false)
        )
        val plainTable = SyncedDrawingBridge.toWorkspaceDrawing(table, existing = null)
        assertEquals(2L, plainTable.shape["since"])
        val sheetTable = SyncedDrawingBridge.toWorkspaceDrawing(
            table.copy(table = table.table!!.copy(spreadsheet = true)),
            existing = WorkspaceArtwork.Item(plainTable, null, null, null)
        )
        assertEquals(5L, sheetTable.shape["since"])
    }

    @Test
    fun reversePositionPreservesDesktopFilingPaneAndPositionStyle() {
        val id = ChartDrawing.FIRST_ID + 504L
        val desktopDoc: Map<String, Any?> = linkedMapOf(
            "id" to id,
            "scope" to "global",
            "market" to "YAHOO:SPY",
            "z" to 40L,
            "drawing" to mapOf(
                "Shape" to linkedMapOf(
                    "id" to id,
                    "since" to 4L,
                    "geometry" to mapOf(
                        "position" to mapOf(
                            "side" to "long",
                            "entry" to mapOf("time_ms" to 1_700_000_000_000L, "price" to 100.0),
                            "target" to mapOf("time_ms" to 1_700_003_600_000L, "price" to 110.0),
                            "stop" to mapOf("time_ms" to 1_700_003_600_000L, "price" to 95.0)
                        )
                    ),
                    "style" to linkedMapOf(
                        "stroke" to mapOf("color" to listOf(41L, 98L, 255L, 255L), "width" to 2.0, "dash" to "solid"),
                        "fill" to mapOf("enabled" to true, "color" to listOf(41L, 98L, 255L, 51L)),
                        "text" to mapOf("color" to listOf(255L, 255L, 255L, 255L), "size" to 14.0, "bold" to false, "italic" to false, "align" to "center", "valign" to "middle"),
                        "extend_left" to false,
                        "extend_right" to false,
                        "middle_line" to mapOf("enabled" to false, "color" to listOf(41L, 98L, 255L, 255L), "width" to 1.0, "dash" to "dashed"),
                        "head_start" to "plain",
                        "head_end" to "plain",
                        "middle_point" to false,
                        "price_labels" to false,
                        "stats" to mapOf("price_range" to false, "percent" to false, "bars" to false, "time" to false, "distance" to false, "angle" to false, "position" to "center", "always_show" to false),
                        "position" to mapOf("account_size" to 50000.0, "risk_percent" to 1.5)
                    ),
                    "text" to "",
                    "locked" to false,
                    "hidden" to false,
                    "visibility" to mapOf("mask" to 255L),
                    "filing" to mapOf("name" to "Breakout long", "pane" to 2L)
                )
            )
        )
        val ws = WorkspaceDrawing.read("syncdrawing.$id", desktopDoc)
        val item = WorkspaceArtwork.Item(ws, tag = mapOf("seq" to 9L), parent = null, draft = null)
        val decoded = SyncedDrawingBridge.toChartDrawing(item)!!
        assertEquals(DrawingTool.LONG_POSITION, decoded.tool)

        // Reverse LONG_POSITION -> SHORT_POSITION
        val reversed = decoded.copy(
            tool = DrawingTool.SHORT_POSITION,
            anchors = listOf(decoded.anchors[0], decoded.anchors[2], decoded.anchors[1])
        )
        val patched = SyncedDrawingBridge.toWorkspaceDrawing(reversed, existing = item)
        assertEquals("short", patched.subKind)
        assertEquals("Breakout long", patched.filingName)
        assertEquals(2L, patched.pane)
        assertEquals(4L, patched.shape["since"])
        val style = ExactJson.obj(patched.shape["style"])
        assertTrue("Desktop position options must survive reversePosition", "position" in style)
        assertTrue("Desktop stats must survive reversePosition", "stats" in style)
    }

    @Test
    fun codecPreservesUnsigned64BitLayoutScopeAboveLongMax() {
        val hugeLayout = "18446744073709551615"
        val d = ChartDrawing(
            id = ChartDrawing.FIRST_ID + 505L,
            market = "YAHOO:SPY",
            tool = DrawingTool.HORIZONTAL_LINE,
            anchors = listOf(Anchor(1_700_000_000_000L, 500.0)),
            scopeLayout = hugeLayout
        )
        val doc = DrawingCodec.toWorkspaceDocument(d)
        val scope = ExactJson.obj(doc["scope"])
        assertEquals(BigInteger(hugeLayout), scope["layout"])
        val back = DrawingCodec.fromWorkspaceDocument(doc)!!
        assertEquals(hugeLayout, back.scopeLayout)
    }

    @Test
    fun editingSyncedDrawingPreservesDesktopOnlyStyleAndFields() {
        val base = WorkspaceDrawing.create(
            PhoneDrawingTool.NOTE,
            "YAHOO:SPY",
            layoutId = "9007199254742103",
            z = 20L,
            anchors = listOf(
                DrawingAnchor(1_700_000_000_000L, 450.0),
                DrawingAnchor(1_700_003_600_000L, 455.0)
            ),
            text = "Initial note"
        )
        val item = WorkspaceArtwork.Item(base, tag = mapOf("seq" to 5L), parent = mapOf("seq" to 2L), draft = null)
        val part = SyncedDrawingBridge.partition(listOf(item))
        assertEquals(1, part.drawings.size)

        val edited = part.drawings.single().copy(
            text = "Updated note",
            locked = true,
            style = part.drawings.single().style.copy(strokeWidth = 3f)
        )
        val changes = SyncedDrawingBridge.diffChanges(part.itemsById, part.decodedById, listOf(edited), defaultLayoutScope = null)
        assertEquals(1, changes.size)
        val replace = changes.single() as DrawingChange.Replace
        val nextWs = replace.next!!
        assertEquals("Updated note", nextWs.text)
        assertTrue(nextWs.locked)
        assertEquals("9007199254742103", nextWs.layout)
        val nextStyle = ExactJson.obj(nextWs.shape["style"])
        // Border & stats from desktop Note style survived intact
        assertTrue("border" in nextStyle)
        assertTrue("stats" in nextStyle)
        assertEquals(3.0, (ExactJson.obj(nextStyle["stroke"])["width"] as Number).toDouble(), 1e-6)
        assertFalse("show_prices" in nextStyle)
    }

    @Test
    fun coordinatorSerializesRapidAddThenEditAndAddThenUndoWithoutDroppingOrResurrecting() {
        val engine = DrawingEngine(initialMarket = "YAHOO:SPY")
        val emitted = mutableListOf<DrawingChange>()
        val db = linkedMapOf<String, WorkspaceArtwork.Item>()
        var seq = 1L
        val pendingCompleters = ArrayDeque<() -> Unit>()

        lateinit var coordinator: SyncedDrawingCoordinator
        coordinator = SyncedDrawingCoordinator(
            engine = engine,
            defaultLayoutScope = { null },
            commit = { change, onSettled ->
                emitted += change
                pendingCompleters.addLast {
                    when (change) {
                        is DrawingChange.Add -> {
                            db[change.drawing.name] = WorkspaceArtwork.Item(
                                change.drawing, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                            )
                        }
                        is DrawingChange.Replace -> {
                            if (change.next == null) db.remove(change.seen.drawing.name)
                            else db[change.next.name] = WorkspaceArtwork.Item(
                                change.next, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                            )
                        }
                    }
                    onSettled(true)
                    coordinator.onArtworkLoaded("YAHOO:SPY", db.values.toList())
                }
            }
        )
        coordinator.onArtworkLoaded("YAHOO:SPY", emptyList())
        engine.onPersistNeeded = { market, items -> coordinator.onLocalMutation(market, items) }

        val coords = object : ChartCoords {
            override val plotWidth = 800f; override val plotHeight = 500f; override val dp = 2f
            override val candles = sampleCandles(); override val logarithmic = false; override val intervalMs = 3_600_000L
            override fun barIndexAtTime(timeMs: Long) = 0.0
            override fun timeAtBarIndex(index: Double) = 1_700_000_000_000L
            override fun timeToX(timeMs: Long) = 100f
            override fun xToTime(x: Float) = 1_700_000_000_000L
            override fun priceToY(price: Double) = 200f
            override fun yToPrice(y: Float) = 100.0
        }

        // 1. Add D1, then IMMEDIATELY edit D1 BEFORE async Add completes!
        engine.selectTool(DrawingTool.HORIZONTAL_LINE)
        val d1 = engine.placePoint(Anchor(1_700_000_000_000L, 450.0), coords)!!
        assertEquals(1, emitted.size)
        assertTrue(emitted[0] is DrawingChange.Add)

        engine.updateText(d1.id, "Immediate edit before reload")
        assertEquals("Must queue while Add is in flight", 1, emitted.size)

        // Complete Add -> coordinator must immediately emit Replace against the fresh Item!
        pendingCompleters.removeFirst().invoke()
        assertEquals(2, emitted.size)
        val replace = emitted[1] as DrawingChange.Replace
        assertEquals("Immediate edit before reload", replace.next!!.text)
        pendingCompleters.removeFirst().invoke()
        assertEquals(1, db.size)
        assertEquals("Immediate edit before reload", db.values.single().drawing.text)

        // 2. Add D2, then IMMEDIATELY Undo (deleting D2) before async Add completes!
        engine.selectTool(DrawingTool.HORIZONTAL_LINE)
        engine.placePoint(Anchor(1_700_003_600_000L, 460.0), coords)!!
        assertEquals(3, emitted.size)
        assertTrue(engine.undo())
        assertEquals("Undo delete waits until Add lands", 3, emitted.size)
        pendingCompleters.removeFirst().invoke() // completes Add D2 -> immediately queues Delete D2
        assertEquals(4, emitted.size)
        val del = emitted[3] as DrawingChange.Replace
        assertNull("D2 must be deleted, never resurrected", del.next)
        pendingCompleters.removeFirst().invoke()
        assertEquals(1, db.size)
    }

    @Test
    fun coordinatorAllocatesFreshIdOnDeleteThenUndoToAvoidTombstoneConflict() {
        val engine = DrawingEngine(initialMarket = "YAHOO:SPY")
        val emitted = mutableListOf<DrawingChange>()
        val db = linkedMapOf<String, WorkspaceArtwork.Item>()
        val tombstones = HashSet<String>()
        var seq = 1L

        val original = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", null, 10L,
            listOf(DrawingAnchor(1_700_000_000_000L, 500.0))
        )
        db[original.name] = WorkspaceArtwork.Item(original, tag = mapOf("seq" to seq++), parent = null, draft = null)

        lateinit var coordinator: SyncedDrawingCoordinator
        coordinator = SyncedDrawingCoordinator(
            engine = engine,
            defaultLayoutScope = { null },
            commit = { change, onSettled ->
                emitted += change
                when (change) {
                    is DrawingChange.Add -> {
                        assertFalse("Must NEVER recreate a tombstoned syncdrawing ID!", change.drawing.name in tombstones)
                        db[change.drawing.name] = WorkspaceArtwork.Item(
                            change.drawing, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                        )
                    }
                    is DrawingChange.Replace -> {
                        if (change.next == null) {
                            db.remove(change.seen.drawing.name)
                            tombstones += change.seen.drawing.name
                        } else {
                            db[change.next.name] = WorkspaceArtwork.Item(
                                change.next, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                            )
                        }
                    }
                }
                onSettled(true)
                coordinator.onArtworkLoaded("YAHOO:SPY", db.values.toList())
            }
        )
        coordinator.onArtworkLoaded("YAHOO:SPY", db.values.toList())
        engine.onPersistNeeded = { market, items -> coordinator.onLocalMutation(market, items) }

        val origId = engine.drawings.single().id
        assertTrue(engine.delete(origId))
        assertTrue(original.name in tombstones)
        assertTrue(db.isEmpty())

        // Undo the delete -> must allocate a brand-new SyncedDrawing ID, NOT the tombstoned origId!
        assertTrue(engine.undo())
        assertEquals(1, db.size)
        val restoredId = engine.drawings.single().id
        assertNotEquals("Restored drawing must have a fresh non-tombstoned ID", origId, restoredId)
        assertTrue(restoredId in ChartDrawing.FIRST_ID until ChartDrawing.END_ID)
        assertTrue(emitted.last() is DrawingChange.Add)
    }

    @Test
    fun syncFromExternalPreservesSelectionAndUndoOnSelfEcho() {
        val engine = DrawingEngine(initialMarket = "YAHOO:SPY")
        val drawing = DrawingGeometry.buildDrawing(
            tool = DrawingTool.HORIZONTAL_LINE,
            id = ChartDrawing.FIRST_ID + 10L,
            market = "YAHOO:SPY",
            rawAnchors = listOf(Anchor(1_700_000_000_000L, 500.0)),
            z = 10L,
            candles = sampleCandles(),
            intervalMs = 3_600_000L
        )!!
        engine.syncFromExternal("YAHOO:SPY", listOf(drawing))
        engine.select(drawing.id)
        engine.toggleLock(drawing.id)
        assertTrue(engine.canUndo)

        // Echoing the exact updated state back from WorkspaceDb must not clear selection or undo
        engine.syncFromExternal("YAHOO:SPY", engine.drawings)
        assertEquals(drawing.id, engine.selectedId)
        assertTrue(engine.canUndo)
    }

    @Test
    fun drawingWhilePairedBeforeInitialArtworkLoadsMergesAndQueuesIntoSyncInsteadOfDroppingOrDeleting() {
        val engine = DrawingEngine(initialMarket = "YAHOO:SPY")
        val emitted = mutableListOf<DrawingChange>()
        val db = linkedMapOf<String, WorkspaceArtwork.Item>()
        var seq = 1L

        // Existing synced drawing on NVDA stored in WorkspaceDb (offline paired state)
        val existingPcDrawing = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:NVDA", null, 10L,
            listOf(DrawingAnchor(1_700_000_000_000L, 120.0)),
            text = "PC Support"
        )
        db[existingPcDrawing.name] = WorkspaceArtwork.Item(
            existingPcDrawing, tag = mapOf("seq" to seq++), parent = null, draft = null
        )

        lateinit var coordinator: SyncedDrawingCoordinator
        coordinator = SyncedDrawingCoordinator(
            engine = engine,
            defaultLayoutScope = { null },
            commit = { change, onSettled ->
                emitted += change
                when (change) {
                    is DrawingChange.Add -> {
                        db[change.drawing.name] = WorkspaceArtwork.Item(
                            change.drawing, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                        )
                    }
                    is DrawingChange.Replace -> {
                        if (change.next == null) db.remove(change.seen.drawing.name)
                        else db[change.next.name] = WorkspaceArtwork.Item(
                            change.next, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                        )
                    }
                }
                onSettled(true)
                coordinator.onArtworkLoaded("YAHOO:NVDA", db.values.toList())
            }
        )
        engine.onPersistNeeded = { market, items -> coordinator.onLocalMutation(market, items) }

        val coords = object : ChartCoords {
            override val plotWidth = 800f; override val plotHeight = 500f; override val dp = 2f
            override val candles = sampleCandles(); override val logarithmic = false; override val intervalMs = 3_600_000L
            override fun barIndexAtTime(timeMs: Long) = 0.0
            override fun timeAtBarIndex(index: Double) = 1_700_000_000_000L
            override fun timeToX(timeMs: Long) = 100f
            override fun xToTime(x: Float) = 1_700_000_000_000L
            override fun priceToY(price: Double) = 200f
            override fun yToPrice(y: Float) = 135.0
        }

        // Simulate ChartScreen.bind(NVDA) resetting coordinator BEFORE async loadDrawings completes
        coordinator.reset("YAHOO:NVDA", awaitingInitialLoad = true)
        engine.loadMarket("YAHOO:NVDA", emptyList())

        // User immediately draws on NVDA (paired & offline!) before loadDrawings returns
        engine.selectTool(DrawingTool.HORIZONTAL_LINE)
        val phoneDrawing = engine.placePoint(Anchor(1_700_003_600_000L, 135.0), coords)!!
        assertTrue("Must wait for initial load before committing so existing PC drawings are not deleted", emitted.isEmpty())

        // Async WorkspaceDb load finishes with the existing PC drawing
        coordinator.onArtworkLoaded("YAHOO:NVDA", db.values.toList())

        // Coordinator must emit ONLY Add(phoneDrawing), NEVER Replace(existingPcDrawing, null)!
        assertEquals(1, emitted.size)
        assertTrue(emitted.single() is DrawingChange.Add)
        assertEquals(phoneDrawing.syncName, (emitted.single() as DrawingChange.Add).drawing.name)
        assertEquals(2, db.size)
        assertTrue(existingPcDrawing.name in db)
        assertTrue(phoneDrawing.syncName in db)
        assertEquals(2, engine.drawings.size)
    }

    @Test
    fun staleArtworkLoadWhileCommitIsInFlightDoesNotDuplicateAddOrDropDrawing() {
        val engine = DrawingEngine(initialMarket = "YAHOO:NVDA")
        val emitted = mutableListOf<DrawingChange>()
        val db = linkedMapOf<String, WorkspaceArtwork.Item>()
        var seq = 1L
        var completeCommit: (() -> Unit)? = null

        lateinit var coordinator: SyncedDrawingCoordinator
        coordinator = SyncedDrawingCoordinator(
            engine = engine,
            defaultLayoutScope = { null },
            commit = { change, onSettled ->
                emitted += change
                completeCommit = {
                    val add = change as DrawingChange.Add
                    db[add.drawing.name] = WorkspaceArtwork.Item(
                        add.drawing, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                    )
                    onSettled(true)
                    coordinator.onArtworkLoaded("YAHOO:NVDA", db.values.toList())
                }
            }
        )
        coordinator.onArtworkLoaded("YAHOO:NVDA", emptyList())
        engine.onPersistNeeded = { market, items -> coordinator.onLocalMutation(market, items) }

        val coords = object : ChartCoords {
            override val plotWidth = 800f; override val plotHeight = 500f; override val dp = 2f
            override val candles = sampleCandles(); override val logarithmic = false; override val intervalMs = 3_600_000L
            override fun barIndexAtTime(timeMs: Long) = 0.0
            override fun timeAtBarIndex(index: Double) = 1_700_000_000_000L
            override fun timeToX(timeMs: Long) = 100f
            override fun xToTime(x: Float) = 1_700_000_000_000L
            override fun priceToY(price: Double) = 200f
            override fun yToPrice(y: Float) = 140.0
        }

        engine.selectTool(DrawingTool.HORIZONTAL_LINE)
        val added = engine.placePoint(Anchor(1_700_000_000_000L, 140.0), coords)!!
        assertEquals(1, emitted.size)

        // Stale read from BEFORE Add arrives while commit is still in flight (before onSettled)
        coordinator.onArtworkLoaded("YAHOO:NVDA", emptyList())
        assertEquals("Stale read must NOT trigger a duplicate Add", 1, emitted.size)
        assertEquals("User drawing must stay visible while commit is in flight", 1, engine.drawings.size)

        // Now commit settles and fresh read arrives
        completeCommit!!.invoke()
        assertEquals(1, emitted.size)
        assertEquals(1, db.size)
        assertEquals(added.id, engine.drawings.single().id)
    }

    @Test
    fun coldStartMutationBeforeInitialLoadHoldsAndMergesWithoutDeletingPcDrawings() {
        // Simulates cold start (e.g. YAHOO:SPY) or local->paired transition where activeMarket == ""
        val engine = DrawingEngine(initialMarket = "")
        val emitted = mutableListOf<DrawingChange>()
        val db = linkedMapOf<String, WorkspaceArtwork.Item>()
        var seq = 1L

        val pc1 = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", null, 10L,
            listOf(DrawingAnchor(1_700_000_000_000L, 500.0)), text = "PC1"
        )
        val pc2 = WorkspaceDrawing.create(
            PhoneDrawingTool.HORIZONTAL_LINE, "YAHOO:SPY", null, 20L,
            listOf(DrawingAnchor(1_700_003_600_000L, 510.0)), text = "PC2"
        )
        db[pc1.name] = WorkspaceArtwork.Item(pc1, tag = mapOf("seq" to seq++), parent = null, draft = null)
        db[pc2.name] = WorkspaceArtwork.Item(pc2, tag = mapOf("seq" to seq++), parent = null, draft = null)

        lateinit var coordinator: SyncedDrawingCoordinator
        coordinator = SyncedDrawingCoordinator(
            engine = engine,
            defaultLayoutScope = { null },
            commit = { change, onSettled ->
                emitted += change
                val add = change as DrawingChange.Add
                db[add.drawing.name] = WorkspaceArtwork.Item(
                    add.drawing, tag = mapOf("seq" to seq++), parent = null, draft = "d$seq"
                )
                onSettled(true)
                coordinator.onArtworkLoaded("YAHOO:SPY", db.values.toList())
            }
        )
        engine.onPersistNeeded = { market, items -> coordinator.onLocalMutation(market, items) }
        engine.loadMarket("YAHOO:SPY", emptyList())

        val coords = object : ChartCoords {
            override val plotWidth = 800f; override val plotHeight = 500f; override val dp = 2f
            override val candles = sampleCandles(); override val logarithmic = false; override val intervalMs = 3_600_000L
            override fun barIndexAtTime(timeMs: Long) = 0.0
            override fun timeAtBarIndex(index: Double) = 1_700_000_000_000L
            override fun timeToX(timeMs: Long) = 100f
            override fun xToTime(x: Float) = 1_700_000_000_000L
            override fun priceToY(price: Double) = 200f
            override fun yToPrice(y: Float) = 520.0
        }

        // User draws D1 before coordinator ever saw reset() or onArtworkLoaded()
        engine.selectTool(DrawingTool.HORIZONTAL_LINE)
        val d1 = engine.placePoint(Anchor(1_700_007_200_000L, 520.0), coords)!!
        assertTrue("Coordinator with empty activeMarket must hold pre-load draw", coordinator.awaitingInitialLoad)
        assertTrue(emitted.isEmpty())

        // Initial load arrives with [PC1, PC2] -> must merge D1 and NEVER delete PC1 or PC2!
        coordinator.onArtworkLoaded("YAHOO:SPY", db.values.toList())
        assertEquals(1, emitted.size)
        assertTrue(emitted.single() is DrawingChange.Add)
        assertEquals(d1.syncName, (emitted.single() as DrawingChange.Add).drawing.name)
        assertEquals(3, db.size)
        assertTrue(pc1.name in db && pc2.name in db && d1.syncName in db)
        assertEquals(3, engine.drawings.size)
        assertFalse(coordinator.awaitingInitialLoad)
    }

    @Test
    fun artworkLoadGateNeverDeadlocksOnFastRoundTripSwitch() {
        val gate = ArtworkLoadGate<String>()
        val nvdaV1 = Triple("YAHOO:NVDA", null as String?, 1L)
        val aaplV1 = Triple("YAHOO:AAPL", null as String?, 1L)

        // 1. NVDA loads completely
        assertTrue(gate.tryBegin(nvdaV1))
        gate.finish(nvdaV1, accepted = true)
        assertEquals(nvdaV1, gate.loadedKey)
        assertFalse("Same key without changes stays deduped", gate.tryBegin(nvdaV1))

        // 2. Switch to AAPL (in-flight!) -> immediately invalidates NVDA's loadedKey!
        assertTrue(gate.tryBegin(aaplV1))
        assertNull("Loaded key for NVDA must be cleared when switching to AAPL", gate.loadedKey)
        assertEquals(aaplV1, gate.loadingKey)

        // 3. Before AAPL completes, switch back to NVDA -> MUST begin a fresh NVDA load (no deadlock!)
        assertTrue("Fast round-trip NVDA->AAPL->NVDA must NOT be blocked by stale loadedKey", gate.tryBegin(nvdaV1))
        assertEquals(nvdaV1, gate.loadingKey)

        // 4. Stale AAPL callback arrives late and is rejected -> must NOT clear NVDA's loadingKey
        gate.finish(aaplV1, accepted = false)
        assertEquals(nvdaV1, gate.loadingKey)
        assertNull(gate.loadedKey)

        // 5. NVDA callback finishes cleanly
        gate.finish(nvdaV1, accepted = true)
        assertEquals(nvdaV1, gate.loadedKey)
        assertNull(gate.loadingKey)
    }
}
