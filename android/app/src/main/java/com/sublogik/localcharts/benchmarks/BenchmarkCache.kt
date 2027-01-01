package com.sublogik.localcharts.benchmarks

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.concurrent.atomic.AtomicLong

/**
 * Bounded on-disk JSON cache of downloaded benchmark histories keyed by `BenchmarkSeries.id`.
 *
 * Supports cadence-aware TTL freshness, atomic write-and-rename merging concurrent writers,
 * and explicit deletion sets (so removing an optional Tier B API key immediately purges that
 * provider's cached histories from disk).
 */
internal class BenchmarkCache(private val file: File) {
    private val lock = Any()

    fun load(): Map<String, SeriesHistory> = synchronized(lock) { loadUnlocked() }

    /**
     * Atomically merges [updates] into the on-disk cache while removing any IDs in [deleted].
     * Enforces bounded entry count and per-series point cap.
     */
    fun saveMerging(updates: Map<String, SeriesHistory>, deleted: Set<String> = emptySet()) {
        synchronized(lock) {
            val merged = loadUnlocked().toMutableMap()
            for (id in deleted) merged.remove(id)
            for ((id, hist) in updates) {
                if (id in deleted || hist.points.isEmpty()) continue
                val existing = merged[id]
                if (existing == null || hist.fetchedAtMs >= existing.fetchedAtMs) {
                    merged[id] = clampPoints(hist)
                }
            }
            // Enforce bounded entry count (keep most recently fetched).
            val bounded = if (merged.size > MAX_ENTRIES) {
                merged.entries
                    .sortedByDescending { it.value.fetchedAtMs }
                    .take(MAX_ENTRIES)
                    .associate { it.key to it.value }
            } else {
                merged
            }
            writeAtomicUnlocked(bounded)
        }
    }

    /** Immediately purges the specified series IDs from the on-disk cache. */
    fun purgeIds(ids: Set<String>) {
        if (ids.isEmpty()) return
        saveMerging(emptyMap(), ids)
    }

    private fun clampPoints(hist: SeriesHistory): SeriesHistory {
        if (hist.points.size <= MAX_POINTS_PER_SERIES) return hist
        val kept = hist.points.subList(hist.points.size - MAX_POINTS_PER_SERIES, hist.points.size)
        return SeriesHistory(kept, hist.updatedDay ?: kept.lastOrNull()?.day, hist.fetchedAtMs)
    }

    private fun loadUnlocked(): Map<String, SeriesHistory> {
        if (!file.isFile || file.length() > MAX_FILE_BYTES) return emptyMap()
        val raw = try {
            file.readText(Charsets.UTF_8)
        } catch (_: IOException) {
            return emptyMap()
        }
        return try {
            val root = JSONObject(raw)
            if (root.optInt("version", -1) != CURRENT_VERSION) return emptyMap()
            val seriesObj = root.optJSONObject("series") ?: return emptyMap()
            val out = LinkedHashMap<String, SeriesHistory>(seriesObj.length())
            val keys = seriesObj.keys()
            while (keys.hasNext()) {
                val id = keys.next()
                val item = seriesObj.optJSONObject(id) ?: continue
                val fetchedAt = item.optLong("fetched_at_ms", 0L)
                val updatedDay = if (item.has("updated_day") && !item.isNull("updated_day")) {
                    item.optLong("updated_day")
                } else null
                val ptsArr = item.optJSONArray("points") ?: continue
                val pts = ArrayList<DataPoint>(ptsArr.length())
                for (i in 0 until ptsArr.length()) {
                    val pair = ptsArr.optJSONArray(i) ?: continue
                    if (pair.length() < 2) continue
                    val day = pair.optLong(0, Long.MIN_VALUE)
                    val value = pair.optDouble(1, Double.NaN)
                    if (day != Long.MIN_VALUE && value.isFinite()) {
                        pts.add(DataPoint(day, value))
                    }
                }
                if (pts.isNotEmpty()) {
                    out[id] = SeriesHistory(pts, updatedDay ?: pts.last().day, fetchedAt)
                }
            }
            out
        } catch (_: JSONException) {
            emptyMap()
        }
    }

    private fun writeAtomicUnlocked(entries: Map<String, SeriesHistory>) {
        try {
            val root = JSONObject()
            root.put("version", CURRENT_VERSION)
            val seriesObj = JSONObject()
            for ((id, hist) in entries) {
                val item = JSONObject()
                item.put("fetched_at_ms", hist.fetchedAtMs)
                if (hist.updatedDay != null) item.put("updated_day", hist.updatedDay)
                val ptsArr = JSONArray()
                for (pt in hist.points) {
                    if (!pt.value.isFinite()) continue
                    val pair = JSONArray()
                    pair.put(pt.day)
                    pair.put(pt.value)
                    ptsArr.put(pair)
                }
                item.put("points", ptsArr)
                seriesObj.put(id, item)
            }
            root.put("series", seriesObj)
            val bytes = root.toString().toByteArray(Charsets.UTF_8)
            if (bytes.size > MAX_FILE_BYTES) return
            file.parentFile?.mkdirs()
            val seq = tmpCounter.incrementAndGet()
            val tmp = File(file.parentFile, "${file.name}.$seq.tmp")
            tmp.writeBytes(bytes)
            if (!tmp.renameTo(file)) {
                file.delete()
                if (!tmp.renameTo(file)) {
                    tmp.delete()
                }
            }
        } catch (_: IOException) {
            // Cache write failures are non-fatal; live data still renders in memory.
        } catch (_: JSONException) {
            // Non-fatal.
        }
    }

    companion object {
        const val CURRENT_VERSION = 1
        private const val MAX_ENTRIES = 128
        private const val MAX_POINTS_PER_SERIES = 12_000
        private const val MAX_FILE_BYTES = 16L * 1024L * 1024L
        private val tmpCounter = AtomicLong(0L)

        fun isFresh(history: SeriesHistory, cadence: Cadence, nowMs: Long): Boolean {
            if (history.points.isEmpty() || history.fetchedAtMs <= 0L) return false
            val age = (nowMs - history.fetchedAtMs).coerceAtLeast(0L)
            return age < cadence.cacheTtlMs
        }
    }
}
