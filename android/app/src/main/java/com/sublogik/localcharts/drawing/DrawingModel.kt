package com.sublogik.localcharts.drawing

import java.security.SecureRandom
import kotlin.math.abs

/** A chart coordinate pinned to UTC milliseconds and real price (never pixels). */
data class Anchor(val timeMs: Long, val price: Double) {
    fun isFinite(): Boolean = price.isFinite()
}

enum class LineDash(val wire: String) {
    SOLID("solid"),
    DASHED("dashed"),
    DOTTED("dotted");

    fun next(): LineDash = when (this) {
        SOLID -> DASHED
        DASHED -> DOTTED
        DOTTED -> SOLID
    }

    companion object {
        fun parse(wire: String?): LineDash = entries.firstOrNull { it.wire == wire } ?: SOLID
    }
}

enum class LineEnd(val wire: String) {
    PLAIN("plain"),
    ARROW("arrow");

    companion object {
        fun parse(wire: String?): LineEnd = entries.firstOrNull { it.wire == wire } ?: PLAIN
    }
}

/** Visual style of a drawing, separate from its coordinates. */
data class DrawingStyle(
    val strokeColor: Int = 0xFF2962FF.toInt(),
    val strokeWidth: Float = 2f,
    val dash: LineDash = LineDash.SOLID,
    val fillEnabled: Boolean = false,
    val fillColor: Int = 0x332962FF,
    val textColor: Int = 0xFF2962FF.toInt(),
    val textSize: Float = 14f,
    val textBold: Boolean = false,
    val textItalic: Boolean = false,
    val extendLeft: Boolean = false,
    val extendRight: Boolean = false,
    val middleLine: Boolean = false,
    val headStart: LineEnd = LineEnd.PLAIN,
    val headEnd: LineEnd = LineEnd.PLAIN,
    val showPrices: Boolean = true,
    val showLabels: Boolean = true,
    val showRatios: Boolean = true,
    val reverse: Boolean = false,
    val logLevels: Boolean = false,
    val waveDegree: String = "intermediate",
    val fibRatios: List<Double> = emptyList(),
    /** Preserves desktop-only style fields (including nested text/middle_line/fib/position/etc.) across round-trips. */
    val rawExtras: Map<String, Any?> = emptyMap()
) {
    fun sanitized(): DrawingStyle = copy(
        strokeWidth = if (strokeWidth.isFinite()) strokeWidth.coerceIn(0.5f, 60f) else 2f,
        textSize = if (textSize.isFinite()) textSize.coerceIn(8f, 72f) else 14f
    )

    companion object {
        fun rgbaArray(argb: Int): List<Int> = listOf(
            (argb ushr 16) and 0xFF,
            (argb ushr 8) and 0xFF,
            argb and 0xFF,
            (argb ushr 24) and 0xFF
        )

        fun fromRgba(list: List<*>?, fallback: Int): Int {
            if (list == null || list.size != 4) return fallback
            val r = (list[0] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
            val g = (list[1] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
            val b = (list[2] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
            val a = (list[3] as? Number)?.toInt()?.coerceIn(0, 255) ?: return fallback
            return (a shl 24) or (r shl 16) or (g shl 8) or b
        }
    }
}

/** Table annotation grid matching desktop `TableData`. */
data class TableContent(
    val columns: List<Float> = listOf(96f, 96f, 96f),
    val rows: List<Float> = listOf(30f, 30f, 30f),
    val cells: List<String> = List(9) { "" },
    val spreadsheet: Boolean = false,
    val screenX: Float? = null,
    val screenY: Float? = null
) {
    val columnCount: Int get() = columns.size
    val rowCount: Int get() = rows.size

    fun cellAt(row: Int, col: Int): String =
        cells.getOrNull(row * columnCount + col).orEmpty()

    fun withCell(row: Int, col: Int, value: String): TableContent {
        if (row !in 0 until rowCount || col !in 0 until columnCount) return this
        val next = cells.toMutableList()
        next[row * columnCount + col] = value.take(MAX_CELL_CHARS)
        return copy(cells = next)
    }

    fun isValid(): Boolean =
        columns.size in 1..MAX_COLUMNS && rows.size in 1..MAX_ROWS &&
            cells.size == columns.size * rows.size

    companion object {
        const val MAX_ROWS = 30
        const val MAX_COLUMNS = 12
        const val MAX_CELL_CHARS = 500
    }
}

/** Stored image reference matching desktop `ImageData` (content-addressed by SHA-256). */
data class ImageRef(
    val asset: String,
    val name: String,
    val widthPx: Int,
    val heightPx: Int,
    val displayWidth: Float,
    val displayHeight: Float,
    val opacity: Float = 1f,
    val keepAspect: Boolean = true
) {
    fun isValid(): Boolean =
        ASSET_REGEX.matches(asset) &&
            name.length <= 200 &&
            widthPx in 1..4096 && heightPx in 1..4096 &&
            displayWidth.isFinite() && displayWidth in 8f..8192f &&
            displayHeight.isFinite() && displayHeight in 8f..8192f &&
            opacity.isFinite() && opacity in 0.05f..1f

    companion object {
        private val ASSET_REGEX = Regex("[0-9a-f]{64}")

        fun defaultFor(asset: String, name: String, widthPx: Int, heightPx: Int): ImageRef {
            val w = widthPx.coerceAtLeast(1).toFloat()
            val h = heightPx.coerceAtLeast(1).toFloat()
            val scale = minOf(320f / w, 240f / h, 1f)
            return ImageRef(
                asset = asset,
                name = name.take(200),
                widthPx = widthPx.coerceIn(1, 4096),
                heightPx = heightPx.coerceIn(1, 4096),
                displayWidth = (w * scale).coerceIn(8f, 8192f),
                displayHeight = (h * scale).coerceIn(8f, 8192f)
            )
        }
    }
}

/** Link card reference matching desktop `LinkCard` (X post). */
data class PostRef(
    val postId: Long,
    val handle: String? = null,
    val sizeWidth: Float = DEFAULT_WIDTH,
    val sizeHeight: Float = DEFAULT_HEIGHT,
    val title: String = "",
    val author: String = "",
    val excerpt: String = "",
    val fetchedAtMs: Long = 0L,
    val avatar: String? = null,
    val collapsed: Boolean = false,
    val localText: String? = null
) {
    val url: String
        get() = if (handle != null) "https://x.com/$handle/status/$postId"
        else "https://x.com/i/status/$postId"

    val headline: String
        get() = when {
            title.isNotBlank() -> title
            handle != null -> "@$handle"
            else -> "X Post #$postId"
        }

    companion object {
        const val DEFAULT_WIDTH = 338f
        const val DEFAULT_HEIGHT = 180f

        private val X_URL = Regex(
            """^https?://(?:(?:www|mobile)\.)?(?:x\.com|twitter\.com)/(?:(i)|([A-Za-z0-9_]{1,15}))/status/([0-9]{1,19})(?:[/?#].*)?$""",
            RegexOption.IGNORE_CASE
        )

        fun parse(raw: String): PostRef? {
            val trimmed = raw.trim()
            if (trimmed.isEmpty() || trimmed.length > 2048) return null
            val match = X_URL.matchEntire(trimmed) ?: return null
            val handle = match.groupValues[2].takeIf { it.isNotEmpty() }
            val id = match.groupValues[3].toLongOrNull()?.takeIf { it > 0 } ?: return null
            return PostRef(postId = id, handle = handle)
        }
    }
}

/** Captured bars copy matching desktop `BarsPattern`. */
data class BarsCopy(
    val fromMs: Long,
    val toMs: Long,
    /** Each entry is [open, high, low, close] offset from the first bar's close. */
    val bars: List<DoubleArray>,
    val mode: String = "bars",
    val mirrored: Boolean = false,
    val flipped: Boolean = false
) {
    fun isValid(): Boolean = bars.isNotEmpty() && bars.size <= MAX_BARS &&
        bars.all { it.size == 4 && it.all(Double::isFinite) }

    override fun equals(other: Any?): Boolean {
        if (this === other) return true
        if (other !is BarsCopy) return false
        return fromMs == other.fromMs && toMs == other.toMs && mode == other.mode &&
            mirrored == other.mirrored && flipped == other.flipped &&
            bars.size == other.bars.size &&
            bars.indices.all { bars[it].contentEquals(other.bars[it]) }
    }

    override fun hashCode(): Int {
        var result = fromMs.hashCode()
        result = 31 * result + toMs.hashCode()
        result = 31 * result + mode.hashCode()
        result = 31 * result + mirrored.hashCode()
        result = 31 * result + flipped.hashCode()
        result = 31 * result + bars.size
        return result
    }

    companion object {
        const val MAX_BARS = 500
    }
}

/** Per-timeframe visibility filter (preserves desktop `Visibility.mask` + phone interval exclusions). */
data class DrawingVisibility(
    val hiddenIntervals: Set<String> = emptySet(),
    val mask: Int? = null,
    val rawExtras: Map<String, Any?> = emptyMap()
) {
    fun shows(intervalLabel: String?): Boolean {
        if (intervalLabel == null) return true
        if (intervalLabel in hiddenIntervals) return false
        val m = mask ?: return true
        val effective = (m and 0x7F).let { rows ->
            val withMinutes = if ((m and 0x80) == 0 && (rows and 1) != 0) rows or 0x40 else rows
            if (withMinutes == 0) 0x7F else withMinutes
        }
        val bit = when {
            intervalLabel.endsWith("m") -> 1 shl 6
            intervalLabel.endsWith("h") -> 1 shl 0
            intervalLabel.endsWith("D") -> 1 shl 1
            intervalLabel.endsWith("W") -> 1 shl 2
            intervalLabel.endsWith("M") -> 1 shl 3
            else -> return true
        }
        return (effective and bit) != 0
    }
}

/**
 * One persistent chart drawing keyed by feed + contract (`market = Instrument.key`),
 * carrying a stable ID in desktop's `SyncedDrawing` range `[FIRST_ID, END_ID)`,
 * millisecond time + price anchors, stacking order `z`, lock/visibility, style, and optional
 * structured payloads (table, image asset hash, post card, bars pattern).
 */
data class ChartDrawing(
    val id: Long,
    val market: String,
    val tool: DrawingTool,
    val anchors: List<Anchor>,
    val style: DrawingStyle = tool.defaultStyle(),
    val text: String = "",
    val z: Long = 0L,
    val locked: Boolean = false,
    val hidden: Boolean = false,
    val closed: Boolean = false,
    val smooth: Boolean = false,
    val visibility: DrawingVisibility = DrawingVisibility(),
    val table: TableContent? = null,
    val image: ImageRef? = null,
    val post: PostRef? = null,
    val barsCopy: BarsCopy? = null,
    val ghostSeed: Long = 0L,
    val scopeLayout: String? = null,
    val rawExtras: Map<String, Any?> = emptyMap()
) {
    init {
        require(!tool.isTemporary) { "Temporary ruler must never be stored as a ChartDrawing" }
        require(id in FIRST_ID until END_ID) { "Drawing id $id out of SyncedDrawing range" }
        require(market.indexOf(':') in 1 until market.lastIndex && market.none(Char::isISOControl)) {
            "Invalid market key: $market"
        }
        require(anchors.size <= MAX_POINTS && anchors.all(Anchor::isFinite)) {
            "Invalid anchors for $tool"
        }
    }

    val syncName: String get() = "syncdrawing.$id"

    fun isVisibleOn(intervalLabel: String?): Boolean = !hidden && visibility.shows(intervalLabel)

    companion object {
        /** Exact desktop `SyncedDrawing::FIRST_ID` (`1 << 32`). */
        const val FIRST_ID: Long = 1L shl 32
        /** Exact desktop `SyncedDrawing::END_ID` (`1 << 53`). */
        const val END_ID: Long = 1L shl 53
        const val MAX_POINTS: Int = 5_000
        const val MAX_TEXT_CHARS: Int = 500
        const val LONG_TEXT_CHARS: Int = 2_000
        const val Z_STEP: Long = 1024L
        const val FORMAT_VERSION: Long = 5L

        private val rng = SecureRandom()

        fun newId(existing: Set<Long> = emptySet()): Long {
            val span = END_ID - FIRST_ID
            repeat(64) {
                val raw = abs(rng.nextLong()) % span
                val candidate = FIRST_ID + raw
                if (candidate !in existing) return candidate
            }
            return FIRST_ID + ((System.nanoTime() and 0x001F_FFFF_FFFF_FFFFL) % span)
        }

        fun ghostSeedFor(start: Anchor): Long {
            val mul = start.timeMs * -7046029254386353131L // 0x9E3779B97F4A7C15
            val rot = (mul shl 17) or (mul ushr 47)
            return rot xor java.lang.Double.doubleToRawLongBits(start.price)
        }
    }
}

/**
 * Transient measurement created by [DrawingTool.RULER].
 * Never persisted, never synced, and never pushed onto the undo/redo stack.
 */
data class RulerMeasurement(
    val a: Anchor,
    val b: Anchor,
    val priceDelta: Double,
    val percentDelta: Double?,
    val barCount: Int,
    val durationMs: Long,
    val volumeSum: Double?
) {
    companion object {
        fun compute(a: Anchor, b: Anchor, barIndexA: Double, barIndexB: Double, volumeSum: Double?): RulerMeasurement {
            val delta = b.price - a.price
            val pct = if (a.price != 0.0 && a.price.isFinite() && b.price.isFinite()) {
                (delta / abs(a.price)) * 100.0
            } else null
            val bars = abs(Math.round(barIndexB - barIndexA)).toInt()
            return RulerMeasurement(
                a = a,
                b = b,
                priceDelta = delta,
                percentDelta = pct?.takeIf(Double::isFinite),
                barCount = bars,
                durationMs = abs(b.timeMs - a.timeMs),
                volumeSum = volumeSum?.takeIf { it.isFinite() && it > 0.0 }
            )
        }
    }
}
