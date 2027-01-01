package com.sublogik.localcharts.calendar

import android.app.Application
import android.content.Context
import android.os.Handler
import android.os.Looper
import android.util.AtomicFile
import androidx.core.content.edit
import okhttp3.OkHttpClient
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.nio.charset.StandardCharsets
import java.time.Instant
import java.time.ZoneId
import java.util.EnumMap
import java.util.concurrent.Executors

/** Pure TTL & exponential backoff state for one cached BLS report family (100% JVM-testable). */
class BlsCacheEntry {
    var data: BlsBreakdown? = null
        private set
    var error: BlsError? = null
        private set
    var answered: Boolean = false
        private set
    var diskLoaded: Boolean = false
        internal set
    var fetchedAtMs: Long? = null
        private set
    var lastAttemptMs: Long? = null
        private set
    var nextTryMs: Long = 0L
        private set
    var failures: Int = 0
        private set

    fun seed(breakdown: BlsBreakdown, fetchedAt: Long) {
        if (data == null) {
            data = breakdown
            fetchedAtMs = fetchedAt
            answered = true
        }
    }

    fun isDue(nowMs: Long, postRelease: Boolean): Boolean {
        if (nowMs < nextTryMs) return false
        val at = fetchedAtMs ?: return true
        val ttl = if (postRelease) POST_RELEASE_TTL_MS else NORMAL_TTL_MS
        return (nowMs - at) >= ttl
    }

    fun canManualRefresh(nowMs: Long): Boolean {
        val last = lastAttemptMs ?: return true
        return (nowMs - last) >= MIN_MANUAL_REFRESH_GAP_MS
    }

    fun record(result: BlsResult, nowMs: Long) {
        answered = true
        lastAttemptMs = nowMs
        when (result) {
            is BlsResult.Ok -> {
                data = result.breakdown
                error = null
                fetchedAtMs = nowMs
                nextTryMs = 0L
                failures = 0
            }
            is BlsResult.Err -> {
                failures += 1
                val shift = (failures - 1).coerceAtMost(4)
                val mult = 1L shl shift
                val backoff = when (result.error) {
                    is BlsError.RateLimited ->
                        minOf(BASE_RATE_LIMIT_BACKOFF_MS * mult, MAX_RATE_LIMIT_BACKOFF_MS)
                    is BlsError.Fetch, is BlsError.Unreadable ->
                        minOf(BASE_ERROR_BACKOFF_MS * mult, MAX_ERROR_BACKOFF_MS)
                }
                nextTryMs = nowMs + backoff
                error = result.error
            }
        }
    }

    fun waitMs(nowMs: Long, postRelease: Boolean): Long? {
        var due = nextTryMs
        val at = fetchedAtMs
        if (at != null) {
            val ttl = if (postRelease) POST_RELEASE_TTL_MS else NORMAL_TTL_MS
            due = maxOf(due, at + ttl)
        }
        return (due - nowMs).takeIf { it > 0L }
    }

    companion object {
        /** Normal cache TTL between monthly BLS releases (60 minutes). */
        const val NORMAL_TTL_MS: Long = 60 * 60_000L
        /** Fast 1-minute refresh TTL during the post-release window after a U.S. BLS release. */
        const val POST_RELEASE_TTL_MS: Long = 60_000L
        /** Post-release window length (45 minutes). */
        const val POST_RELEASE_WINDOW_MS: Long = 45 * 60_000L
        /** Transient error backoff: 2 minutes doubling up to 30 minutes. */
        const val BASE_ERROR_BACKOFF_MS: Long = 2 * 60_000L
        const val MAX_ERROR_BACKOFF_MS: Long = 30 * 60_000L
        /** BLS v1 daily IP rate-limit backoff: 30 minutes doubling up to 2 hours. */
        const val BASE_RATE_LIMIT_BACKOFF_MS: Long = 30 * 60_000L
        const val MAX_RATE_LIMIT_BACKOFF_MS: Long = 120 * 60_000L
        /** Minimum interval between manual Refresh clicks for the same report. */
        const val MIN_MANUAL_REFRESH_GAP_MS: Long = 10_000L
    }
}

/** Pure cache/refresh state for one calendar week (100% JVM-testable). */
class WeekCacheEntry {
    var events: List<EconomicEvent> = emptyList()
        private set
    var error: CalendarError? = null
        private set
    var answered: Boolean = false
        private set
    var diskLoaded: Boolean = false
        internal set
    var dueMs: Long = 0L
        private set

    fun seed(saved: List<EconomicEvent>, savedAtMs: Long) {
        if (!answered && saved.isNotEmpty()) {
            events = saved
            answered = true
            dueMs = CalendarClock.nextDueMs(saved, savedAtMs)
        }
    }

    fun isDue(nowMs: Long): Boolean = !answered || nowMs >= dueMs

    fun take(result: CalendarFetchResult, nowMs: Long) {
        answered = true
        when (result) {
            is CalendarFetchResult.Ok -> {
                events = result.events
                error = null
                dueMs = CalendarClock.nextDueMs(result.events, nowMs)
            }
            is CalendarFetchResult.Err -> {
                error = result.error
                dueMs = nowMs + CalendarClock.RETRY_MS
            }
        }
    }
}

/** SharedPreferences persistence for [CalendarFilter]. */
internal class CalendarFilterStore(context: Context, name: String = "calendar_prefs") {
    private val prefs = context.getSharedPreferences(name, Context.MODE_PRIVATE)

    var filter: CalendarFilter
        get() = CalendarFilter.fromJson(prefs.getString(KEY_FILTER, null))
        set(value) = prefs.edit { putString(KEY_FILTER, value.toJson()) }

    companion object {
        private const val KEY_FILTER = "calendar.filters.v1"
    }
}

/** Disposable local JSON cache for weekly calendar events and BLS breakdowns under `cacheDir`. */
internal class CalendarDiskCache(private val root: File) {
    private val lock = Any()

    fun readWeek(monday: Long): Pair<Long, List<EconomicEvent>>? = synchronized(lock) {
        val file = File(root, "week_$monday.json")
        if (!file.isFile) return null
        try {
            val raw = AtomicFile(file).openRead().bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
            val obj = JSONObject(raw)
            if (obj.optInt("v", 0) != VERSION) return null
            val savedAt = obj.optLong("savedAt", 0L)
            val arr = obj.optJSONArray("events") ?: return null
            val events = ArrayList<EconomicEvent>(arr.length())
            for (i in 0 until arr.length()) {
                val e = arr.optJSONObject(i) ?: continue
                events.add(
                    EconomicEvent(
                        atMs = e.getLong("atMs"),
                        country = e.getString("country"),
                        name = e.getString("name"),
                        actual = if (e.isNull("actual")) null else e.optDouble("actual").takeIf(Double::isFinite),
                        forecast = if (e.isNull("forecast")) null else e.optDouble("forecast").takeIf(Double::isFinite),
                        prior = if (e.isNull("prior")) null else e.optDouble("prior").takeIf(Double::isFinite),
                        unit = CalendarUnit(
                            percent = e.optBoolean("percent", false),
                            scale = (if (e.isNull("scale")) null else e.opt("scale") as? String)?.firstOrNull()
                        ),
                        digits = e.optInt("digits", 2).coerceIn(0, 6),
                        exactTime = e.optBoolean("exactTime", true),
                        importance = Importance.fromWire(if (e.isNull("importance")) null else e.opt("importance") as? String),
                        sector = Sector.fromWire(if (e.isNull("sector")) null else e.opt("sector") as? String)
                    )
                )
            }
            savedAt to events
        } catch (_: Exception) {
            null
        }
    }

    fun writeWeek(monday: Long, savedAtMs: Long, events: List<EconomicEvent>) = synchronized(lock) {
        root.mkdirs()
        val arr = JSONArray()
        for (e in events) {
            val item = JSONObject()
                .put("atMs", e.atMs)
                .put("country", e.country)
                .put("name", e.name)
                .put("actual", e.actual ?: JSONObject.NULL)
                .put("forecast", e.forecast ?: JSONObject.NULL)
                .put("prior", e.prior ?: JSONObject.NULL)
                .put("percent", e.unit.percent)
                .put("scale", e.unit.scale?.toString() ?: "")
                .put("digits", e.digits)
                .put("exactTime", e.exactTime)
                .put("importance", e.importance.wire)
                .put("sector", e.sector?.wire ?: "")
            arr.put(item)
        }
        val payload = JSONObject()
            .put("v", VERSION)
            .put("savedAt", savedAtMs)
            .put("events", arr)
            .toString()
        writeAtomic(File(root, "week_$monday.json"), payload)
        trimPrefix("week_", MAX_WEEK_FILES)
    }

    fun readBls(report: BlsReport): Pair<Long, BlsBreakdown>? = synchronized(lock) {
        val file = File(root, "bls_${report.name.lowercase()}.json")
        if (!file.isFile) return null
        try {
            val raw = AtomicFile(file).openRead().bufferedReader(StandardCharsets.UTF_8).use { it.readText() }
            val obj = JSONObject(raw)
            if (obj.optInt("v", 0) != VERSION) return null
            val savedAt = obj.optLong("savedAt", 0L)
            val byId = HashMap<String, List<MonthPoint>>()
            val seriesObj = obj.optJSONObject("series") ?: return null
            for (spec in report.specs()) {
                val pts = seriesObj.optJSONArray(spec.seriesId) ?: continue
                val list = ArrayList<MonthPoint>(pts.length())
                for (i in 0 until pts.length()) {
                    val row = pts.optJSONArray(i) ?: continue
                    if (row.length() < 3) continue
                    val y = row.optInt(0, -1)
                    val m = row.optInt(1, -1)
                    val v = row.optDouble(2, Double.NaN)
                    if (y in BLS_MIN_YEAR..BLS_MAX_YEAR && m in 1..12 && v.isFinite()) {
                        list.add(MonthPoint(y, m, v))
                    }
                }
                list.sort()
                byId[spec.seriesId] = list
            }
            val ordered = report.specs().map { BlsSeries(it, byId[it.seriesId].orEmpty()) }
            if (ordered.none { it.points.isNotEmpty() }) return null
            savedAt to BlsBreakdown(report, ordered)
        } catch (_: Exception) {
            null
        }
    }

    fun writeBls(report: BlsReport, savedAtMs: Long, breakdown: BlsBreakdown) = synchronized(lock) {
        root.mkdirs()
        val seriesObj = JSONObject()
        for (series in breakdown.series) {
            val arr = JSONArray()
            for (pt in series.points) {
                arr.put(JSONArray().put(pt.year).put(pt.month).put(pt.value))
            }
            seriesObj.put(series.spec.seriesId, arr)
        }
        val payload = JSONObject()
            .put("v", VERSION)
            .put("savedAt", savedAtMs)
            .put("series", seriesObj)
            .toString()
        writeAtomic(File(root, "bls_${report.name.lowercase()}.json"), payload)
    }

    private fun writeAtomic(file: File, content: String) {
        val atomic = AtomicFile(file)
        try {
            val stream = atomic.startWrite()
            try {
                stream.write(content.toByteArray(StandardCharsets.UTF_8))
                stream.flush()
                atomic.finishWrite(stream)
            } catch (_: IOException) {
                atomic.failWrite(stream)
            }
        } catch (_: IOException) {
            // Disposable cache write failures must never crash the app.
        }
    }

    private fun trimPrefix(prefix: String, keep: Int) {
        root.listFiles { f -> f.isFile && f.name.startsWith(prefix) && f.name.endsWith(".json") }
            ?.sortedByDescending(File::lastModified)
            ?.drop(keep)
            ?.forEach { it.delete() }
    }

    companion object {
        private const val VERSION = 1
        private const val MAX_WEEK_FILES = 12
    }
}

/** Snapshot of one calendar week delivered to the UI. */
internal data class WeekSnapshot(
    val monday: Long,
    val events: List<EconomicEvent>,
    val loading: Boolean,
    val answered: Boolean,
    val error: CalendarError?,
    val dueMs: Long
)

/** Snapshot of one BLS report breakdown delivered to the UI. */
internal data class BlsSnapshot(
    val report: BlsReport,
    val breakdown: BlsBreakdown?,
    val loading: Boolean,
    val answered: Boolean,
    val error: BlsError?,
    val nextRefreshWaitMs: Long?
)

/**
 * Retained across configuration changes inside `MainActivity.Workspace`.
 * Holds no Activity, View, or Window references.
 */
internal class CalendarSession(
    app: Application,
    http: OkHttpClient
) {
    private val filterStore = CalendarFilterStore(app)
    private val disk = CalendarDiskCache(File(app.cacheDir, "calendar"))
    private val calendarClient = CalendarClient(http)
    private val blsClient = BlsClient(http)
    private val worker = Executors.newSingleThreadExecutor { r ->
        Thread(r, "localcharts-calendar").apply { isDaemon = true }
    }
    private val main = Handler(Looper.getMainLooper())

    private val lock = Any()
    private val weeks = HashMap<Long, WeekCacheEntry>()
    private val weeksInFlight = HashSet<Long>()
    private val blsCache = EnumMap<BlsReport, BlsCacheEntry>(BlsReport::class.java).apply {
        for (report in BlsReport.entries) put(report, BlsCacheEntry())
    }
    private val blsInFlight = HashSet<BlsReport>()

    @Volatile var filter: CalendarFilter = filterStore.filter
        private set

    var selectedMonday: Long = currentWeekMonday()
    var selectedReport: BlsReport? = null

    private var listener: (() -> Unit)? = null
    @Volatile private var closed = false

    fun currentWeekMonday(nowMs: Long = System.currentTimeMillis()): Long {
        val zone = ZoneId.systemDefault()
        val localEpochDay = CalendarClock.localDay(nowMs) { at ->
            zone.rules.getOffset(Instant.ofEpochMilli(at)).totalSeconds.toLong()
        }
        return CalendarClock.mondayOf(localEpochDay)
    }

    fun updateFilter(next: CalendarFilter) {
        if (next == filter) return
        filter = next
        filterStore.filter = next
        notifyUi()
    }

    fun attach(onChanged: () -> Unit) {
        listener = onChanged
    }

    fun detach(onChanged: () -> Unit) {
        if (listener === onChanged) listener = null
    }

    fun weekSnapshot(monday: Long): WeekSnapshot = synchronized(lock) {
        val entry = weeks.getOrPut(monday) { WeekCacheEntry() }
        WeekSnapshot(
            monday = monday,
            events = entry.events,
            loading = monday in weeksInFlight,
            answered = entry.answered,
            error = entry.error,
            dueMs = entry.dueMs
        )
    }

    fun blsSnapshot(report: BlsReport, nowMs: Long = System.currentTimeMillis()): BlsSnapshot = synchronized(lock) {
        val entry = blsCache.getValue(report)
        val postRelease = isReportInPostRelease(report, nowMs)
        BlsSnapshot(
            report = report,
            breakdown = entry.data,
            loading = report in blsInFlight,
            answered = entry.answered,
            error = entry.error,
            nextRefreshWaitMs = entry.waitMs(nowMs, postRelease)
        )
    }

    fun requestWeek(
        monday: Long,
        force: Boolean = false,
        online: Boolean = true,
        nowMs: Long = System.currentTimeMillis()
    ) {
        if (closed) return
        val shouldRun = synchronized(lock) {
            val entry = weeks.getOrPut(monday) { WeekCacheEntry() }
            if (monday in weeksInFlight) return@synchronized false
            val needsDisk = !entry.diskLoaded
            val needsNetwork = online && (force || entry.isDue(nowMs))
            if (!needsDisk && !needsNetwork) return@synchronized false
            weeksInFlight.add(monday)
            true
        }
        if (!shouldRun) return
        notifyUi()
        worker.execute {
            if (closed) return@execute
            // Seed from disk cache once before deciding whether network is needed.
            val shouldReadDisk = synchronized(lock) { !weeks.getOrPut(monday) { WeekCacheEntry() }.diskLoaded }
            if (shouldReadDisk) {
                val saved = disk.readWeek(monday)
                val seeded = synchronized(lock) {
                    val entry = weeks.getOrPut(monday) { WeekCacheEntry() }
                    entry.diskLoaded = true
                    if (saved != null) {
                        val before = entry.answered
                        entry.seed(saved.second, saved.first)
                        !before && entry.answered
                    } else {
                        false
                    }
                }
                if (seeded) notifyUi()
            }
            val fetchNow = System.currentTimeMillis()
            val skipNetwork = synchronized(lock) {
                val entry = weeks.getOrPut(monday) { WeekCacheEntry() }
                val freshFromDisk = !force && !entry.isDue(fetchNow)
                if (!online || freshFromDisk) {
                    weeksInFlight.remove(monday)
                    true
                } else {
                    false
                }
            }
            if (skipNetwork) {
                notifyUi()
                return@execute
            }
            val result = calendarClient.fetchWeek(monday, fetchNow)
            if (result is CalendarFetchResult.Ok) {
                disk.writeWeek(monday, fetchNow, result.events)
            }
            synchronized(lock) {
                weeksInFlight.remove(monday)
                weeks.getOrPut(monday) { WeekCacheEntry() }.take(result, System.currentTimeMillis())
            }
            notifyUi()
        }
    }

    fun requestBls(
        report: BlsReport,
        force: Boolean = false,
        online: Boolean = true,
        nowMs: Long = System.currentTimeMillis()
    ) {
        if (closed) return
        val shouldRun = synchronized(lock) {
            val entry = blsCache.getValue(report)
            if (report in blsInFlight) return@synchronized false
            val postRelease = isReportInPostRelease(report, nowMs)
            val needsDisk = !entry.diskLoaded
            val needsNetwork = online && if (force) entry.canManualRefresh(nowMs) else entry.isDue(nowMs, postRelease)
            if (!needsDisk && !needsNetwork) return@synchronized false
            blsInFlight.add(report)
            true
        }
        if (!shouldRun) return
        notifyUi()
        worker.execute {
            if (closed) return@execute
            // Seed from disk cache once and honor its TTL so relaunches never waste BLS v1 daily quota.
            val shouldReadDisk = synchronized(lock) { !blsCache.getValue(report).diskLoaded }
            if (shouldReadDisk) {
                val saved = disk.readBls(report)
                val seeded = synchronized(lock) {
                    val entry = blsCache.getValue(report)
                    entry.diskLoaded = true
                    if (saved != null) {
                        val had = entry.data != null
                        entry.seed(saved.second, saved.first)
                        !had && entry.data != null
                    } else {
                        false
                    }
                }
                if (seeded) notifyUi()
            }
            val fetchNow = System.currentTimeMillis()
            val skipNetwork = synchronized(lock) {
                val entry = blsCache.getValue(report)
                val postRelease = isReportInPostRelease(report, fetchNow)
                val freshFromDisk = !force && !entry.isDue(fetchNow, postRelease)
                if (!online || freshFromDisk) {
                    blsInFlight.remove(report)
                    true
                } else {
                    false
                }
            }
            if (skipNetwork) {
                notifyUi()
                return@execute
            }
            val result = blsClient.fetch(report, fetchNow)
            if (result is BlsResult.Ok) {
                disk.writeBls(report, fetchNow, result.breakdown)
            }
            synchronized(lock) {
                blsInFlight.remove(report)
                blsCache.getValue(report).record(result, System.currentTimeMillis())
            }
            notifyUi()
        }
    }

    private fun isReportInPostRelease(report: BlsReport, nowMs: Long): Boolean {
        val currentMonday = currentWeekMonday(nowMs)
        val events = weeks[currentMonday]?.events ?: weeks[selectedMonday]?.events ?: return false
        return inBlsPostReleaseWindow(events, report, nowMs, BlsCacheEntry.POST_RELEASE_WINDOW_MS)
    }

    private fun notifyUi() {
        if (closed) return
        main.post {
            if (!closed) listener?.invoke()
        }
    }

    fun close() {
        closed = true
        listener = null
        worker.shutdownNow()
    }
}
