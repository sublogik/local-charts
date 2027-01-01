package com.sublogik.localcharts.drawing

import java.util.Locale

/** Top-level drawing tool families presented in the phone toolbox. */
enum class DrawingFamily(val key: String, val defaultTitle: String) {
    LINES_CHANNELS("lines_channels", "Lines & channels"),
    PITCHFORKS("pitchforks", "Pitchforks"),
    FIBONACCI("fibonacci", "Fibonacci"),
    GANN("gann", "Gann"),
    PATTERNS_WAVES("patterns_waves", "Patterns, waves & cycles"),
    FORECAST_VOLUME("forecast_volume", "Forecast, position & volume"),
    SHAPES_BRUSHES("shapes_brushes", "Shapes, arrows & brushes"),
    ANNOTATIONS_CONTENT("annotations_content", "Text, notes & content"),
    MEASURE("measure", "Measure");

    companion object {
        /** The 8 persisted drawing families in display order (excludes temporary Ruler). */
        val CATALOG: List<DrawingFamily> = listOf(
            LINES_CHANNELS,
            PITCHFORKS,
            FIBONACCI,
            GANN,
            PATTERNS_WAVES,
            FORECAST_VOLUME,
            SHAPES_BRUSHES,
            ANNOTATIONS_CONTENT
        )
    }
}

/** Exact desktop `ToolGroup` subgroups matching `src/model/drawings/tool.rs`. */
enum class DrawingGroup(val family: DrawingFamily, val defaultTitle: String) {
    TREND_LINES(DrawingFamily.LINES_CHANNELS, "Lines"),
    CHANNELS(DrawingFamily.LINES_CHANNELS, "Channels"),
    PITCHFORKS(DrawingFamily.PITCHFORKS, "Pitchforks"),
    FIBONACCI(DrawingFamily.FIBONACCI, "Fibonacci"),
    GANN(DrawingFamily.GANN, "Gann"),
    CHART_PATTERNS(DrawingFamily.PATTERNS_WAVES, "Chart patterns"),
    ELLIOTT_WAVES(DrawingFamily.PATTERNS_WAVES, "Elliott waves"),
    CYCLES(DrawingFamily.PATTERNS_WAVES, "Cycles"),
    FORECASTING(DrawingFamily.FORECAST_VOLUME, "Forecasting"),
    VOLUME_BASED(DrawingFamily.FORECAST_VOLUME, "Volume-based"),
    MEASURERS(DrawingFamily.FORECAST_VOLUME, "Measurers"),
    BRUSHES(DrawingFamily.SHAPES_BRUSHES, "Brushes"),
    ARROWS(DrawingFamily.SHAPES_BRUSHES, "Arrows"),
    SHAPES(DrawingFamily.SHAPES_BRUSHES, "Shapes"),
    TEXT_NOTES(DrawingFamily.ANNOTATIONS_CONTENT, "Text and notes"),
    CONTENT(DrawingFamily.ANNOTATIONS_CONTENT, "Content"),
    MEASURE(DrawingFamily.MEASURE, "Measure")
}

/** How a tool's anchors are placed on the chart (1-for-1 with desktop `Placement`). */
sealed class PlacementMode {
    data object Single : PlacementMode()
    data class FixedPoints(val count: Int) : PlacementMode() {
        init { require(count in 2..7) }
    }
    data object Freehand : PlacementMode()
    data class Open(val closable: Boolean) : PlacementMode()

    val requiredPoints: Int?
        get() = when (this) {
            Single -> 1
            is FixedPoints -> count
            Freehand, is Open -> null
        }

    val minPoints: Int
        get() = when (this) {
            Single, Freehand -> 1
            is FixedPoints -> count
            is Open -> 2
        }
}

/** How drawing anchors snap to candle OHLC values (1-for-1 with desktop `MagnetMode`). */
enum class MagnetMode(val wire: String) {
    OFF("off"),
    WEAK("weak"),
    STRONG("strong");

    fun next(): MagnetMode = when (this) {
        OFF -> WEAK
        WEAK -> STRONG
        STRONG -> OFF
    }

    companion object {
        fun parse(value: String?): MagnetMode =
            entries.firstOrNull { it.wire == value || it.name == value } ?: WEAK
    }
}

private const val COLOR_BLUE = 0xFF2962FF.toInt()
private const val COLOR_TREND = 0xFF0A84FF.toInt()
private const val COLOR_FIB = 0xFF787B86.toInt()
private const val COLOR_BRUSH = 0xFFFF9F0A.toInt()
private const val COLOR_HIGHLIGHTER = 0x80FFEB3B.toInt()
private const val COLOR_GREEN = 0xFF089981.toInt()
private const val COLOR_RED = 0xFFF23645.toInt()
private const val COLOR_PURPLE = 0xFF9C27B0.toInt()
private const val COLOR_TEAL = 0xFF00BCD4.toInt()
private const val COLOR_AMBER = 0xFFFF9800.toInt()

/**
 * Complete catalog of all 86 desktop drawing tools (matching `Tool::GROUPED` in
 * `src/model/drawings/tool.rs` 1-for-1) plus the temporary [RULER].
 */
enum class DrawingTool(
    val desktopId: String,
    val defaultLabel: String,
    val group: DrawingGroup,
    val placement: PlacementMode,
    val defaultColor: Int = COLOR_BLUE,
    val defaultWidth: Float = 2f,
    val defaultFill: Boolean = false,
    val supportsFill: Boolean = false,
    val supportsExtend: Boolean = false,
    val supportsText: Boolean = false,
    val supportsLevels: Boolean = false,
    val isTemporary: Boolean = false,
    val keywords: String = "",
    val stepLabels: List<String> = emptyList()
) {
    // ── Lines & Channels (13) ───────────────────────────────────────────────────────────────
    TREND_LINE(
        "TrendLine", "Trend line", DrawingGroup.TREND_LINES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsExtend = true, supportsText = true,
        keywords = "line trend support resistance diagonal",
        stepLabels = listOf("Start point", "End point")
    ),
    RAY(
        "Ray", "Ray", DrawingGroup.TREND_LINES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsExtend = true, supportsText = true,
        keywords = "line ray half infinite",
        stepLabels = listOf("Origin point", "Direction point")
    ),
    INFO_LINE(
        "InfoLine", "Info line", DrawingGroup.TREND_LINES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsExtend = true, supportsText = true,
        keywords = "line info stats measure bars angle",
        stepLabels = listOf("Start point", "End point")
    ),
    EXTENDED_LINE(
        "ExtendedLine", "Extended line", DrawingGroup.TREND_LINES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsExtend = true, supportsText = true,
        keywords = "line infinite both extended",
        stepLabels = listOf("First point", "Second point")
    ),
    TREND_ANGLE(
        "TrendAngle", "Trend angle", DrawingGroup.TREND_LINES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsExtend = true, supportsText = true,
        keywords = "line angle degrees slope",
        stepLabels = listOf("Origin point", "Angle point")
    ),
    HORIZONTAL_LINE(
        "HorizontalLine", "Horizontal line", DrawingGroup.TREND_LINES, PlacementMode.Single,
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsText = true,
        keywords = "hline level support resistance price",
        stepLabels = listOf("Price level")
    ),
    HORIZONTAL_RAY(
        "HorizontalRay", "Horizontal ray", DrawingGroup.TREND_LINES, PlacementMode.Single,
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsText = true,
        keywords = "hray level right support resistance",
        stepLabels = listOf("Ray origin")
    ),
    VERTICAL_LINE(
        "VerticalLine", "Vertical line", DrawingGroup.TREND_LINES, PlacementMode.Single,
        defaultColor = COLOR_TREND, defaultWidth = 1.5f, supportsText = true,
        keywords = "vline time date event marker",
        stepLabels = listOf("Time position")
    ),
    CROSSLINE(
        "Crossline", "Crossline", DrawingGroup.TREND_LINES, PlacementMode.Single,
        defaultColor = COLOR_TREND, defaultWidth = 1.5f,
        keywords = "cross crosshair intersection time price",
        stepLabels = listOf("Intersection point")
    ),
    PARALLEL_CHANNEL(
        "ParallelChannel", "Parallel channel", DrawingGroup.CHANNELS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsText = true, supportsLevels = true,
        keywords = "channel parallel trend corridor",
        stepLabels = listOf("First edge start", "First edge end", "Channel width")
    ),
    REGRESSION_TREND(
        "RegressionTrend", "Regression trend", DrawingGroup.CHANNELS, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsExtend = true,
        keywords = "channel linear regression pearson std dev",
        stepLabels = listOf("Range start", "Range end")
    ),
    FLAT_CHANNEL(
        "FlatChannel", "Flat top/bottom", DrawingGroup.CHANNELS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsText = true,
        keywords = "channel flat top bottom wedge triangle",
        stepLabels = listOf("Sloped edge start", "Sloped edge end", "Flat level")
    ),
    DISJOINT_CHANNEL(
        "DisjointChannel", "Disjoint channel", DrawingGroup.CHANNELS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsText = true,
        keywords = "channel disjoint offset parallel",
        stepLabels = listOf("First edge start", "First edge end", "Second edge start")
    ),

    // ── Pitchforks (4) ──────────────────────────────────────────────────────────────────────
    PITCHFORK(
        "Pitchfork", "Pitchfork", DrawingGroup.PITCHFORKS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "andrews median fork tines",
        stepLabels = listOf("Origin (P1)", "First pivot (P2)", "Second pivot (P3)")
    ),
    SCHIFF_PITCHFORK(
        "SchiffPitchfork", "Schiff pitchfork", DrawingGroup.PITCHFORKS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "schiff median fork",
        stepLabels = listOf("Origin (P1)", "First pivot (P2)", "Second pivot (P3)")
    ),
    MODIFIED_SCHIFF_PITCHFORK(
        "ModifiedSchiffPitchfork", "Modified Schiff pitchfork", DrawingGroup.PITCHFORKS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "modified schiff median fork",
        stepLabels = listOf("Origin (P1)", "First pivot (P2)", "Second pivot (P3)")
    ),
    INSIDE_PITCHFORK(
        "InsidePitchfork", "Inside pitchfork", DrawingGroup.PITCHFORKS, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "inside median fork",
        stepLabels = listOf("Origin (P1)", "First pivot (P2)", "Second pivot (P3)")
    ),

    // ── Fibonacci (11) ──────────────────────────────────────────────────────────────────────
    FIB_RETRACEMENT(
        "FibRetracement", "Fib retracement", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "fib fibonacci retrace golden ratio 618 382",
        stepLabels = listOf("Swing start (1)", "Swing end (0)")
    ),
    FIB_EXTENSION(
        "FibExtension", "Trend-based fib extension", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(3),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "fib fibonacci extension projection 1618",
        stepLabels = listOf("Move start", "Move end", "Retracement end")
    ),
    FIB_CHANNEL(
        "FibChannel", "Fib channel", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(3),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsExtend = true, supportsLevels = true,
        keywords = "fib fibonacci parallel channel levels",
        stepLabels = listOf("Base start", "Base end", "Channel reference")
    ),
    FIB_TIME_ZONE(
        "FibTimeZone", "Fib time zone", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib fibonacci time vertical sequence",
        stepLabels = listOf("Origin bar", "Unit interval bar")
    ),
    FIB_SPEED_FAN(
        "FibSpeedFan", "Fib speed resistance fan", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib fibonacci speed resistance fan grid",
        stepLabels = listOf("Origin corner", "Opposite corner")
    ),
    FIB_TREND_TIME(
        "FibTrendTime", "Trend-based fib time", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(3),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib fibonacci trend time projection",
        stepLabels = listOf("Move start", "Move end", "Projection origin")
    ),
    FIB_CIRCLES(
        "FibCircles", "Fib circles", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib fibonacci circles ellipses rings",
        stepLabels = listOf("First anchor", "Second anchor")
    ),
    FIB_SPIRAL(
        "FibSpiral", "Fib spiral", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, supportsLevels = true,
        keywords = "fib fibonacci golden spiral logarithmic",
        stepLabels = listOf("Spiral center", "Reference radius")
    ),
    FIB_SPEED_ARCS(
        "FibSpeedArcs", "Fib speed resistance arcs", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib fibonacci speed resistance arcs",
        stepLabels = listOf("Start anchor", "Arc center")
    ),
    FIB_WEDGE(
        "FibWedge", "Fib wedge", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(3),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib fibonacci wedge sector arcs",
        stepLabels = listOf("Apex", "First arm", "Second arm")
    ),
    PITCHFAN(
        "Pitchfan", "Pitchfan", DrawingGroup.FIBONACCI, PlacementMode.FixedPoints(3),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "fib pitchfan rays fan median",
        stepLabels = listOf("Origin", "First edge", "Second edge")
    ),

    // ── Gann (4) ────────────────────────────────────────────────────────────────────────────
    GANN_BOX(
        "GannBox", "Gann box", DrawingGroup.GANN, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "gann box price time grid",
        stepLabels = listOf("First corner", "Opposite corner")
    ),
    GANN_SQUARE_FIXED(
        "GannSquareFixed", "Gann square fixed", DrawingGroup.GANN, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "gann square fixed arcs fan",
        stepLabels = listOf("Start corner", "Opposite corner")
    ),
    GANN_SQUARE(
        "GannSquare", "Gann square", DrawingGroup.GANN, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "gann square scale arcs fan",
        stepLabels = listOf("Start corner", "Opposite corner")
    ),
    GANN_FAN(
        "GannFan", "Gann fan", DrawingGroup.GANN, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_FIB, defaultFill = true, supportsFill = true, supportsLevels = true,
        keywords = "gann fan angles 1x1 2x1 1x2",
        stepLabels = listOf("Fan origin", "1×1 angle point")
    ),

    // ── Patterns, Elliott Waves & Cycles (14) ───────────────────────────────────────────────
    XABCD_PATTERN(
        "XabcdPattern", "XABCD pattern", DrawingGroup.CHART_PATTERNS, PlacementMode.FixedPoints(5),
        defaultColor = COLOR_PURPLE, defaultFill = true, supportsFill = true,
        keywords = "harmonic gartley butterfly bat crab xabcd",
        stepLabels = listOf("Pivot X", "Pivot A", "Pivot B", "Pivot C", "Pivot D")
    ),
    CYPHER_PATTERN(
        "CypherPattern", "Cypher pattern", DrawingGroup.CHART_PATTERNS, PlacementMode.FixedPoints(5),
        defaultColor = COLOR_PURPLE, defaultFill = true, supportsFill = true,
        keywords = "harmonic cypher xabcd",
        stepLabels = listOf("Pivot X", "Pivot A", "Pivot B", "Pivot C", "Pivot D")
    ),
    HEAD_AND_SHOULDERS(
        "HeadAndShoulders", "Head and shoulders", DrawingGroup.CHART_PATTERNS, PlacementMode.FixedPoints(7),
        defaultColor = COLOR_TEAL, defaultFill = true, supportsFill = true,
        keywords = "pattern hs neckline reversal shoulder",
        stepLabels = listOf("Start", "Left shoulder", "Left neck", "Head", "Right neck", "Right shoulder", "End")
    ),
    ABCD_PATTERN(
        "AbcdPattern", "ABCD pattern", DrawingGroup.CHART_PATTERNS, PlacementMode.FixedPoints(4),
        defaultColor = COLOR_PURPLE,
        keywords = "harmonic abcd symmetry",
        stepLabels = listOf("Pivot A", "Pivot B", "Pivot C", "Pivot D")
    ),
    TRIANGLE_PATTERN(
        "TrianglePattern", "Triangle pattern", DrawingGroup.CHART_PATTERNS, PlacementMode.FixedPoints(4),
        defaultColor = COLOR_TEAL, defaultFill = true, supportsFill = true,
        keywords = "pattern triangle consolidation abcd",
        stepLabels = listOf("Pivot A", "Pivot B", "Pivot C", "Pivot D")
    ),
    THREE_DRIVES_PATTERN(
        "ThreeDrivesPattern", "Three drives pattern", DrawingGroup.CHART_PATTERNS, PlacementMode.FixedPoints(6),
        defaultColor = COLOR_PURPLE, defaultFill = true, supportsFill = true,
        keywords = "harmonic three drives 123",
        stepLabels = listOf("Start", "Drive 1", "Retrace A", "Drive 2", "Retrace C", "Drive 3")
    ),
    ELLIOTT_IMPULSE(
        "ElliottImpulse", "Elliott impulse wave (1·2·3·4·5)", DrawingGroup.ELLIOTT_WAVES, PlacementMode.FixedPoints(6),
        defaultColor = COLOR_BLUE,
        keywords = "elliott wave impulse 12345 motive",
        stepLabels = listOf("Start (0)", "Wave 1", "Wave 2", "Wave 3", "Wave 4", "Wave 5")
    ),
    ELLIOTT_CORRECTION(
        "ElliottCorrection", "Elliott correction wave (A·B·C)", DrawingGroup.ELLIOTT_WAVES, PlacementMode.FixedPoints(4),
        defaultColor = COLOR_BLUE,
        keywords = "elliott wave correction abc zigzag flat",
        stepLabels = listOf("Start", "Wave A", "Wave B", "Wave C")
    ),
    ELLIOTT_TRIANGLE(
        "ElliottTriangle", "Elliott triangle wave (A·B·C·D·E)", DrawingGroup.ELLIOTT_WAVES, PlacementMode.FixedPoints(6),
        defaultColor = COLOR_BLUE,
        keywords = "elliott wave triangle abcde",
        stepLabels = listOf("Start", "Wave A", "Wave B", "Wave C", "Wave D", "Wave E")
    ),
    ELLIOTT_DOUBLE_COMBO(
        "ElliottDoubleCombo", "Elliott double combo wave (W·X·Y)", DrawingGroup.ELLIOTT_WAVES, PlacementMode.FixedPoints(4),
        defaultColor = COLOR_BLUE,
        keywords = "elliott wave double combo wxy",
        stepLabels = listOf("Start", "Wave W", "Wave X", "Wave Y")
    ),
    ELLIOTT_TRIPLE_COMBO(
        "ElliottTripleCombo", "Elliott triple combo wave (W·X·Y·X·Z)", DrawingGroup.ELLIOTT_WAVES, PlacementMode.FixedPoints(6),
        defaultColor = COLOR_BLUE,
        keywords = "elliott wave triple combo wxyxz",
        stepLabels = listOf("Start", "Wave W", "Wave X", "Wave Y", "Wave X₂", "Wave Z")
    ),
    CYCLIC_LINES(
        "CyclicLines", "Cyclic lines", DrawingGroup.CYCLES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TEAL,
        keywords = "cycle vertical repeating period",
        stepLabels = listOf("Cycle start", "Next cycle")
    ),
    TIME_CYCLES(
        "TimeCycles", "Time cycles", DrawingGroup.CYCLES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TEAL, defaultFill = true, supportsFill = true,
        keywords = "cycle arcs repeating period time",
        stepLabels = listOf("Cycle start", "Cycle period end")
    ),
    SINE_LINE(
        "SineLine", "Sine line", DrawingGroup.CYCLES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_TEAL,
        keywords = "cycle sine wave harmonic period",
        stepLabels = listOf("First extreme", "Opposite extreme")
    ),

    // ── Forecasting, Position, Volume & Measurers (12) ──────────────────────────────────────
    LONG_POSITION(
        "LongPosition", "Long position", DrawingGroup.FORECASTING, PlacementMode.Single,
        defaultColor = COLOR_GREEN, defaultFill = true, supportsFill = true,
        keywords = "trade long buy rr risk reward stop target",
        stepLabels = listOf("Entry price")
    ),
    SHORT_POSITION(
        "ShortPosition", "Short position", DrawingGroup.FORECASTING, PlacementMode.Single,
        defaultColor = COLOR_RED, defaultFill = true, supportsFill = true,
        keywords = "trade short sell rr risk reward stop target",
        stepLabels = listOf("Entry price")
    ),
    POSITION_FORECAST(
        "PositionForecast", "Forecast", DrawingGroup.FORECASTING, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE,
        keywords = "forecast prediction target exit",
        stepLabels = listOf("Start point", "Target point")
    ),
    BARS_PATTERN(
        "BarsPattern", "Bars pattern", DrawingGroup.FORECASTING, PlacementMode.FixedPoints(3),
        defaultColor = COLOR_BLUE,
        keywords = "bars pattern copy candles replay ghost",
        stepLabels = listOf("Copy start", "Copy end", "Drop position")
    ),
    GHOST_FEED(
        "GhostFeed", "Ghost feed", DrawingGroup.FORECASTING, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_GREEN,
        keywords = "ghost feed synthetic candles projection",
        stepLabels = listOf("Start point", "End point")
    ),
    SECTOR(
        "Sector", "Sector", DrawingGroup.FORECASTING, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true,
        keywords = "sector pie wedge circle angle",
        stepLabels = listOf("Center", "Radius start", "Arc end")
    ),
    ANCHORED_VWAP(
        "AnchoredVwap", "Anchored VWAP", DrawingGroup.VOLUME_BASED, PlacementMode.Single,
        defaultColor = COLOR_BLUE,
        keywords = "vwap volume weighted average price anchor",
        stepLabels = listOf("Anchor bar")
    ),
    FIXED_RANGE_VOLUME_PROFILE(
        "FixedRangeVolumeProfile", "Fixed range volume profile", DrawingGroup.VOLUME_BASED, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE,
        keywords = "frvp volume profile poc value area histogram",
        stepLabels = listOf("Range start", "Range end")
    ),
    ANCHORED_VOLUME_PROFILE(
        "AnchoredVolumeProfile", "Anchored volume profile", DrawingGroup.VOLUME_BASED, PlacementMode.Single,
        defaultColor = COLOR_BLUE,
        keywords = "avp volume profile poc anchored histogram",
        stepLabels = listOf("Anchor bar")
    ),
    PRICE_RANGE(
        "PriceRange", "Price range", DrawingGroup.MEASURERS, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsText = true,
        keywords = "measure price range delta percent",
        stepLabels = listOf("Start price", "End price")
    ),
    DATE_RANGE(
        "DateRange", "Date range", DrawingGroup.MEASURERS, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "measure date time range bars duration",
        stepLabels = listOf("Start bar", "End bar")
    ),
    DATE_AND_PRICE_RANGE(
        "DateAndPriceRange", "Date and price range", DrawingGroup.MEASURERS, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "measure date price range bars volume",
        stepLabels = listOf("Start corner", "End corner")
    ),

    // ── Brushes, Arrows & Shapes (16) ───────────────────────────────────────────────────────
    BRUSH(
        "Brush", "Brush", DrawingGroup.BRUSHES, PlacementMode.Freehand,
        defaultColor = COLOR_BRUSH, defaultWidth = 2.5f,
        keywords = "draw freehand sketch pen stroke",
        stepLabels = listOf("Drag to draw")
    ),
    HIGHLIGHTER(
        "Highlighter", "Highlighter", DrawingGroup.BRUSHES, PlacementMode.Freehand,
        defaultColor = COLOR_HIGHLIGHTER, defaultWidth = 14f,
        keywords = "highlight marker freehand glow",
        stepLabels = listOf("Drag to highlight")
    ),
    ARROW_MARKER(
        "ArrowMarker", "Arrow marker", DrawingGroup.ARROWS, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE, defaultWidth = 4f, supportsText = true,
        keywords = "arrow thick pointer marker",
        stepLabels = listOf("Tail", "Head")
    ),
    ARROW(
        "Arrow", "Arrow", DrawingGroup.ARROWS, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE, supportsText = true,
        keywords = "arrow line pointer direction",
        stepLabels = listOf("Tail", "Head")
    ),
    ARROW_MARK_UP(
        "ArrowMarkUp", "Arrow mark up", DrawingGroup.ARROWS, PlacementMode.Single,
        defaultColor = COLOR_GREEN, supportsText = true,
        keywords = "arrow up bullish buy mark",
        stepLabels = listOf("Mark position")
    ),
    ARROW_MARK_DOWN(
        "ArrowMarkDown", "Arrow mark down", DrawingGroup.ARROWS, PlacementMode.Single,
        defaultColor = COLOR_RED, supportsText = true,
        keywords = "arrow down bearish sell mark",
        stepLabels = listOf("Mark position")
    ),
    RECTANGLE(
        "Rectangle", "Rectangle", DrawingGroup.SHAPES, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsExtend = true, supportsText = true,
        keywords = "box rect zone supply demand orderblock",
        stepLabels = listOf("First corner", "Opposite corner")
    ),
    ROTATED_RECTANGLE(
        "RotatedRectangle", "Rotated rectangle", DrawingGroup.SHAPES, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true,
        keywords = "rotated box angled zone rect",
        stepLabels = listOf("Edge start", "Edge end", "Box width")
    ),
    PATH(
        "Path", "Path", DrawingGroup.SHAPES, PlacementMode.Open(closable = false),
        defaultColor = COLOR_BLUE,
        keywords = "path arrows multi segment route",
        stepLabels = listOf("Tap vertices · Finish when done")
    ),
    CIRCLE(
        "Circle", "Circle", DrawingGroup.SHAPES, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "circle round ring",
        stepLabels = listOf("Center", "Edge point")
    ),
    ELLIPSE(
        "Ellipse", "Ellipse", DrawingGroup.SHAPES, PlacementMode.FixedPoints(2),
        defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "ellipse oval shape",
        stepLabels = listOf("First corner", "Opposite corner")
    ),
    POLYLINE(
        "Polyline", "Polyline", DrawingGroup.SHAPES, PlacementMode.Open(closable = true),
        defaultFill = true, supportsFill = true,
        keywords = "polygon polyline multi point shape",
        stepLabels = listOf("Tap vertices · Finish when done")
    ),
    TRIANGLE(
        "Triangle", "Triangle", DrawingGroup.SHAPES, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true,
        keywords = "triangle wedge three corners",
        stepLabels = listOf("Corner 1", "Corner 2", "Corner 3")
    ),
    ARC(
        "Arc", "Arc", DrawingGroup.SHAPES, PlacementMode.FixedPoints(3),
        defaultFill = true, supportsFill = true,
        keywords = "arc bowl cup curve",
        stepLabels = listOf("Start", "End", "Curve height")
    ),
    CURVE(
        "Curve", "Curve", DrawingGroup.SHAPES, PlacementMode.FixedPoints(3),
        defaultFill = false, supportsFill = true, supportsExtend = true,
        keywords = "bezier curve quadratic arc",
        stepLabels = listOf("Start", "End", "Control point")
    ),
    DOUBLE_CURVE(
        "DoubleCurve", "Double curve", DrawingGroup.SHAPES, PlacementMode.FixedPoints(4),
        defaultFill = false, supportsFill = true, supportsExtend = true,
        keywords = "bezier cubic s-curve wave",
        stepLabels = listOf("Start", "End", "Control 1", "Control 2")
    ),

    // ── Annotations, Text, Notes & Content (12) ─────────────────────────────────────────────
    TEXT(
        "Text", "Text", DrawingGroup.TEXT_NOTES, PlacementMode.Single,
        defaultColor = COLOR_BLUE, defaultFill = false, supportsFill = true, supportsText = true,
        keywords = "text label note memo write",
        stepLabels = listOf("Text position")
    ),
    NOTE(
        "Note", "Note", DrawingGroup.TEXT_NOTES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "note leader annotation card",
        stepLabels = listOf("Anchor point", "Note box position")
    ),
    PRICE_NOTE(
        "PriceNote", "Price note", DrawingGroup.TEXT_NOTES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "price note leader tag level",
        stepLabels = listOf("Price anchor", "Label position")
    ),
    PIN(
        "Pin", "Pin", DrawingGroup.TEXT_NOTES, PlacementMode.Single,
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "pin marker collapsible note",
        stepLabels = listOf("Pin position")
    ),
    TABLE(
        "Table", "Table", DrawingGroup.TEXT_NOTES, PlacementMode.Single,
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true,
        keywords = "table grid spreadsheet cells",
        stepLabels = listOf("Table top-left")
    ),
    CALLOUT(
        "Callout", "Callout", DrawingGroup.TEXT_NOTES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "callout speech bubble arrow text",
        stepLabels = listOf("Target point", "Callout bubble")
    ),
    COMMENT(
        "Comment", "Comment", DrawingGroup.TEXT_NOTES, PlacementMode.Single,
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "comment bubble memo text",
        stepLabels = listOf("Comment position")
    ),
    PRICE_LABEL(
        "PriceLabel", "Price label", DrawingGroup.TEXT_NOTES, PlacementMode.Single,
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true,
        keywords = "price tag label callout level",
        stepLabels = listOf("Price point")
    ),
    SIGNPOST(
        "Signpost", "Signpost", DrawingGroup.TEXT_NOTES, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_BLUE, defaultFill = true, supportsFill = true, supportsText = true,
        keywords = "signpost event marker emoji flag",
        stepLabels = listOf("Bar anchor", "Sign height")
    ),
    FLAG_MARK(
        "FlagMark", "Flag mark", DrawingGroup.TEXT_NOTES, PlacementMode.Single,
        defaultColor = COLOR_RED,
        keywords = "flag mark pin event",
        stepLabels = listOf("Flag position")
    ),
    IMAGE(
        "Image", "Image", DrawingGroup.CONTENT, PlacementMode.Single,
        defaultColor = COLOR_BLUE,
        keywords = "image picture photo paste png jpeg",
        stepLabels = listOf("Image top-left")
    ),
    POST(
        "Post", "Post", DrawingGroup.CONTENT, PlacementMode.Single,
        defaultColor = COLOR_BLUE,
        keywords = "post link x tweet card",
        stepLabels = listOf("Card position")
    ),

    // ── Temporary Measure Tool (NEVER persisted / synced) ───────────────────────────────────
    RULER(
        "Ruler", "Ruler", DrawingGroup.MEASURE, PlacementMode.FixedPoints(2),
        defaultColor = COLOR_AMBER, isTemporary = true,
        keywords = "ruler measure distance temporary bars percent",
        stepLabels = listOf("Measure start", "Measure end")
    );

    val family: DrawingFamily get() = group.family

    val isContentTool: Boolean get() = this == IMAGE || this == POST

    val maxTextChars: Int
        get() = when (this) {
            TEXT, PIN, NOTE, CALLOUT -> ChartDrawing.LONG_TEXT_CHARS
            else -> ChartDrawing.MAX_TEXT_CHARS
        }

    fun stepPrompt(placedCount: Int): String = when (val mode = placement) {
        PlacementMode.Single -> stepLabels.firstOrNull() ?: "Tap chart to place"
        PlacementMode.Freehand -> stepLabels.firstOrNull() ?: "Drag to draw"
        is PlacementMode.Open -> if (placedCount == 0) "Tap first vertex"
            else "Tap next vertex ($placedCount placed) · Finish when done"
        is PlacementMode.FixedPoints -> {
            val idx = placedCount.coerceIn(0, mode.count - 1)
            val label = stepLabels.getOrNull(idx) ?: "Point ${idx + 1}"
            "Step ${idx + 1}/${mode.count}: $label"
        }
    }

    fun defaultStyle(): DrawingStyle {
        val fillAlpha = when (this) {
            NOTE, PRICE_NOTE, CALLOUT, COMMENT, PRICE_LABEL, SIGNPOST -> 230
            else -> 51
        }
        val fillColor = (defaultColor and 0x00FFFFFF) or (fillAlpha shl 24)
        val strokeColor = if (this == HIGHLIGHTER) defaultColor else (defaultColor or (0xFF shl 24))
        return DrawingStyle(
            strokeColor = strokeColor,
            strokeWidth = defaultWidth,
            dash = LineDash.SOLID,
            fillEnabled = defaultFill,
            fillColor = fillColor,
            textColor = if (fillAlpha > 200) 0xFFFFFFFF.toInt() else strokeColor,
            extendLeft = this == EXTENDED_LINE,
            extendRight = this == RAY || this == EXTENDED_LINE || this == HORIZONTAL_RAY,
            headEnd = if (this == ARROW || this == ARROW_MARKER) LineEnd.ARROW else LineEnd.PLAIN,
            fibRatios = defaultRatiosFor(this)
        )
    }

    companion object {
        /** All 86 persisted desktop drawing tools (excludes temporary [RULER]). */
        val ALL_86: List<DrawingTool> = entries.filter { !it.isTemporary }

        /** All 86 persisted tools plus temporary [RULER]. */
        val ALL_WITH_RULER: List<DrawingTool> = entries.toList()

        val DEFAULT_FAVORITES: List<DrawingTool> = listOf(
            TREND_LINE, HORIZONTAL_LINE, RAY, RECTANGLE, FIB_RETRACEMENT,
            PARALLEL_CHANNEL, LONG_POSITION, SHORT_POSITION, TEXT, BRUSH
        )

        private val byDesktopId: Map<String, DrawingTool> = entries.associateBy { it.desktopId }
        private val byName: Map<String, DrawingTool> = entries.associateBy { it.name }

        fun fromDesktopId(id: String): DrawingTool? = byDesktopId[id] ?: byName[id]

        fun inFamily(family: DrawingFamily): List<DrawingTool> =
            entries.filter { it.family == family }

        fun inGroup(group: DrawingGroup): List<DrawingTool> =
            entries.filter { it.group == group }

        /** Instant search across English names, localized names, family names, desktop IDs and keywords. */
        fun search(
            query: String,
            includeRuler: Boolean = true,
            titleOf: (DrawingTool) -> String = { it.defaultLabel },
            familyTitleOf: (DrawingFamily) -> String = { it.defaultTitle }
        ): List<DrawingTool> {
            val pool = if (includeRuler) ALL_WITH_RULER else ALL_86
            val tokens = query.trim().lowercase(Locale.ROOT).split(Regex("\\s+")).filter { it.isNotEmpty() }
            if (tokens.isEmpty()) return pool
            return pool.mapNotNull { tool ->
                val title = titleOf(tool).lowercase(Locale.ROOT)
                val defaultTitle = tool.defaultLabel.lowercase(Locale.ROOT)
                val familyTitle = familyTitleOf(tool.family).lowercase(Locale.ROOT)
                val groupTitle = tool.group.defaultTitle.lowercase(Locale.ROOT)
                val id = tool.desktopId.lowercase(Locale.ROOT)
                val kw = tool.keywords.lowercase(Locale.ROOT)
                val haystack = "$title $defaultTitle $familyTitle $groupTitle $id $kw"
                if (!tokens.all { haystack.contains(it) }) return@mapNotNull null
                val score = when {
                    title == tokens.joinToString(" ") -> 0
                    title.startsWith(tokens.first()) -> 1
                    defaultTitle.startsWith(tokens.first()) -> 2
                    title.contains(tokens.first()) -> 3
                    familyTitle.contains(tokens.first()) || groupTitle.contains(tokens.first()) -> 4
                    else -> 5
                }
                score to tool
            }.sortedWith(compareBy({ it.first }, { it.second.ordinal })).map { it.second }
        }

        private fun defaultRatiosFor(tool: DrawingTool): List<Double> = when (tool) {
            FIB_RETRACEMENT -> listOf(0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0, 1.618)
            FIB_EXTENSION -> listOf(0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0, 1.618, 2.618)
            FIB_CHANNEL -> listOf(0.0, 0.236, 0.382, 0.5, 0.618, 0.786, 1.0, 1.618)
            FIB_TIME_ZONE -> listOf(0.0, 1.0, 2.0, 3.0, 5.0, 8.0, 13.0, 21.0, 34.0)
            FIB_TREND_TIME -> listOf(0.0, 0.382, 0.5, 0.618, 1.0, 1.618, 2.618)
            FIB_SPEED_FAN -> listOf(0.0, 0.25, 0.382, 0.5, 0.618, 0.75, 1.0)
            FIB_CIRCLES, FIB_SPEED_ARCS, FIB_WEDGE -> listOf(0.236, 0.382, 0.5, 0.618, 0.786, 1.0, 1.618)
            PITCHFAN -> listOf(0.25, 0.382, 0.5, 0.618, 0.75, 1.0)
            GANN_BOX, GANN_SQUARE, GANN_SQUARE_FIXED -> listOf(0.0, 0.25, 0.382, 0.5, 0.618, 0.75, 1.0)
            GANN_FAN -> listOf(0.125, 0.25, 0.333, 0.5, 1.0, 2.0, 3.0, 4.0, 8.0)
            PITCHFORK, SCHIFF_PITCHFORK, MODIFIED_SCHIFF_PITCHFORK, INSIDE_PITCHFORK -> listOf(0.5, 1.0)
            PARALLEL_CHANNEL -> listOf(0.5)
            else -> emptyList()
        }
    }
}
