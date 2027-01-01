package com.sublogik.localcharts.sync

import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.PriceScaleMode
import com.sublogik.localcharts.ui.ThemeMode
import org.junit.Assert.*
import org.junit.Test

class WorkspaceFavoritesAndTemplatesTest {
    @Test fun favoriteDeltaPreservesDesktopOnlyOrderAndRebasesLostReply() {
        val desktop = listOf("cursor:Cross", "FibRetracement", "Note", "TrendLine")
        var delta = FavoriteDelta()
        delta = delta.toggle("HorizontalLine", true, desktop, inFlight = false)
        delta = delta.toggle("Note", false, desktop, inFlight = false)
        assertEquals(
            listOf("cursor:Cross", "FibRetracement", "TrendLine", "HorizontalLine"),
            delta.apply(desktop)
        )

        // Clean undo cancels draft completely when nothing is in flight.
        val undone = delta
            .toggle("HorizontalLine", false, desktop, inFlight = false)
            .toggle("Note", true, desktop, inFlight = false)
        assertTrue(undone.isEmpty)
        assertEquals(desktop, undone.apply(desktop))

        // Concurrent PC edit while phone is offline: PC adds Rectangle and removes TrendLine.
        val pcEdited = listOf("cursor:Cross", "FibRetracement", "Note", "Rectangle")
        assertEquals(
            listOf("cursor:Cross", "FibRetracement", "Rectangle", "HorizontalLine"),
            delta.apply(pcEdited)
        )

        // Lost reply + newer in-flight edit: phone stars PriceLabel while first delta was in flight.
        val sent = delta
        val withMore = sent.toggle("PriceLabel", true, desktop, inFlight = true)
        val remaining = withMore.afterCommit(sent)
        assertEquals(FavoriteDelta(add = listOf("PriceLabel")), remaining)
        // Applying remaining delta to a PC that later unstarred HorizontalLine must not resurrect it.
        assertEquals(
            listOf("cursor:Cross", "FibRetracement", "TrendLine", "PriceLabel"),
            remaining.apply(listOf("cursor:Cross", "FibRetracement", "TrendLine"))
        )

        // Reversing a committed add while in flight keeps the removal intent.
        val undoneInFlight = sent.toggle("HorizontalLine", false, desktop, inFlight = true)
        assertEquals(FavoriteDelta(remove = listOf("HorizontalLine")), undoneInFlight.afterCommit(sent))
    }

    @Test fun indicatorFavoritesPreserveDesktopOnlyAndRejectPrivateScripts() {
        val desktop = listOf("bundled:rsi", "native:bollinger", "bundled:macd")
        val delta = FavoriteDelta()
            .toggle(SyncedFavoriteIndicators.KEY_EMA, true, desktop, inFlight = false)
            .toggle(SyncedFavoriteIndicators.KEY_VOLUME, true, desktop, inFlight = false)
        val merged = delta.apply(desktop)
        assertEquals(
            listOf("bundled:rsi", "native:bollinger", "bundled:macd", "native:ema", "native:volume"),
            merged
        )
        val snapshot = SyncedFavoriteIndicators(merged, tag = null, draft = null)
        assertTrue(SyncedFavoriteIndicators.KEY_EMA in snapshot)
        assertTrue(SyncedFavoriteIndicators.KEY_VOLUME in snapshot)
        assertEquals(listOf("bundled:rsi", "native:bollinger", "bundled:macd"), snapshot.desktopOnly)
        assertEquals("RSI", SyncedFavoriteIndicators.displayName("bundled:rsi"))
        assertEquals("Bollinger Bands", SyncedFavoriteIndicators.displayName("native:bollinger"))
        assertEquals("MACD", SyncedFavoriteIndicators.displayName("bundled:macd"))
        assertTrue(runCatching { FavoriteDelta(add = listOf("script:private")) }.isFailure)
    }

    @Test fun chartTemplateRoundTripsSupportedOptionsAndPreservesDesktopFields() {
        val initial = ChartOptions(
            candles = false, volume = false, grid = false, events = false,
            ema = 21, sma = 50, mode = PriceScaleMode.LOGARITHMIC, inverted = true,
            scalePriceOnly = true, countdown = false
        )
        val created = WorkspaceTemplate.createChartTemplate("Clean Line", initial, id = 5000000001L, now = 100L)
        assertEquals("chart_template.5000000001", created.name)
        assertEquals("Clean Line", created.title)

        // Applying onto a chart preserves indicators, scale mode, and inversion.
        val target = ChartOptions(
            candles = true, volume = true, grid = true, events = true,
            ema = 41, sma = 100, mode = PriceScaleMode.PERCENT, inverted = true,
            scalePriceOnly = false, countdown = true
        )
        val applied = created.applyToChartOptions(target)
        assertFalse(applied.candles)
        assertFalse(applied.grid)
        assertFalse(applied.events)
        assertFalse(applied.countdown)
        assertTrue(applied.scalePriceOnly)
        assertEquals(41, applied.ema)
        assertEquals(100, applied.sma)
        assertTrue(applied.volume)
        assertEquals(PriceScaleMode.PERCENT, applied.mode)
        assertTrue(applied.inverted)

        // Updating a desktop template preserves desktop-only colors, watermark, and description.
        val desktopAppearance = WorkspaceTemplate.defaultChartAppearance().toMutableMap()
        desktopAppearance["bullish"] = listOf(10L, 200L, 120L)
        val desktopCanvas = ExactJson.obj(desktopAppearance["canvas"]).toMutableMap()
        desktopCanvas["watermark"] = mapOf("mode" to "symbol", "color" to listOf(255L, 255L, 255L, 40L))
        desktopAppearance["canvas"] = desktopCanvas
        val desktopTemplate = WorkspaceTemplate.read(
            "chart_template.9007199254741999",
            mapOf(
                "id" to 9007199254741999L,
                "name" to "Desk",
                "description" to "Keep this note",
                "appearance" to desktopAppearance,
                "created_at" to 1L,
                "updated_at" to 2L
            ),
            tag = null,
            draft = null
        )
        val updated = desktopTemplate.updatedChartOptions(
            ChartOptions(candles = false, grid = false, countdown = false, scalePriceOnly = true, events = false),
            now = 200L
        ).renamed("Desk Mobile", now = 201L)
        assertEquals("Desk Mobile", updated.title)
        assertEquals("Keep this note", updated.fields["description"])
        val afterAppearance = ExactJson.obj(updated.fields["appearance"])
        assertEquals(listOf(10L, 200L, 120L), afterAppearance["bullish"])
        val afterCanvas = ExactJson.obj(afterAppearance["canvas"])
        assertEquals(mapOf("mode" to "symbol", "color" to listOf(255L, 255L, 255L, 40L)), afterCanvas["watermark"])
        assertEquals(false, afterCanvas["bar_countdown"])
        assertEquals(true, afterCanvas["scale_chart_only"])

        // Restoring default options removes skip_serializing_if fields to match Rust serde exactly.
        val restored = updated.updatedChartOptions(
            ChartOptions(candles = true, grid = true, countdown = true, scalePriceOnly = false, events = true),
            now = 202L
        )
        val restoredCanvas = ExactJson.obj(ExactJson.obj(restored.fields["appearance"])["canvas"])
        assertFalse("bar_countdown" in restoredCanvas)
        assertFalse("scale_chart_only" in restoredCanvas)
        assertFalse("events" in restoredCanvas)
    }

    @Test fun drawingTemplateAppliesStyleAndTextWithoutMovingAnchors() {
        val anchorA = DrawingAnchor(1_700_000_000_000L, 150.0)
        val anchorB = DrawingAnchor(1_700_000_300_000L, 165.0)
        val sourceNote = WorkspaceDrawing.create(
            PhoneDrawingTool.NOTE, "YAHOO:SPY", layoutId = null, z = 10L,
            anchors = listOf(anchorA, anchorB), text = "Breakout alert", id = 5000000100L
        )
        val tpl = WorkspaceTemplate.createDrawingTemplate("Alert Note", sourceNote, id = 5000000200L, now = 50L)
        assertEquals("drawing_template.5000000200", tpl.name)
        assertEquals("Note", tpl.toolName)
        assertEquals(PhoneDrawingTool.NOTE, tpl.phoneTool)
        assertEquals("Breakout alert", tpl.fields["text"])

        val targetA = DrawingAnchor(1_700_001_000_000L, 210.0)
        val targetB = DrawingAnchor(1_700_001_300_000L, 225.0)
        val targetNote = WorkspaceDrawing.create(
            PhoneDrawingTool.NOTE, "YAHOO:MSFT", layoutId = "55", z = 30L,
            anchors = listOf(targetA, targetB), text = "Old", id = 5000000101L
        ).withLocked(true)
        val restyled = tpl.applyToDrawing(targetNote)
        assertEquals(listOf(targetA, targetB), restyled.anchors())
        assertEquals("55", restyled.layout)
        assertTrue(restyled.locked)
        assertEquals("Breakout alert", restyled.text)
        assertEquals(tpl.fields["style"], restyled.shape["style"])
    }

    @Test fun outdoorThemeStaysLocalWhileSharedThemesMapCleanly() {
        assertNull(WorkspaceSetting.desktopThemeName(ThemeMode.OUTDOOR))
        assertEquals("Dark", WorkspaceSetting.desktopThemeName(ThemeMode.DARK))
        assertEquals("Light", WorkspaceSetting.desktopThemeName(ThemeMode.LIGHT))
        assertEquals("System", WorkspaceSetting.desktopThemeName(ThemeMode.SYSTEM))
        assertEquals(ThemeMode.LIGHT, WorkspaceSetting.themeModeOf(WorkspaceSetting("appTheme", "Light", null, null)))
        assertEquals(ThemeMode.DARK, WorkspaceSetting.themeModeOf(WorkspaceSetting("appTheme", "Dark", null, null)))
        assertEquals(ThemeMode.SYSTEM, WorkspaceSetting.themeModeOf(WorkspaceSetting("appTheme", "System", null, null)))
    }

    @Test fun drawingPrefsGlobalAndLayoutScopeValidateCleanly() {
        val globalDoc = mapOf("value" to mapOf("magnet" to "Weak", "keep_tool" to false, "sync" to "global"))
        val globalVal = WorkspaceSetting.validate("drawing.prefs", globalDoc)
        val globalPrefs = SyncedPreferences(
            appTheme = null,
            defaultTemplate = null,
            drawingPrefs = WorkspaceSetting("drawing.prefs", globalVal, null, null),
            sharingTemplates = true,
            sharingPreferences = true
        )
        assertTrue(globalPrefs.defaultDrawingScopeGlobal)

        val layoutDoc = mapOf("value" to mapOf("magnet" to "Weak", "keep_tool" to false, "sync" to "layout"))
        val layoutVal = WorkspaceSetting.validate("drawing.prefs", layoutDoc)
        val layoutPrefs = globalPrefs.copy(
            drawingPrefs = WorkspaceSetting("drawing.prefs", layoutVal, null, null)
        )
        assertFalse(layoutPrefs.defaultDrawingScopeGlobal)
    }
}
