package com.sublogik.localcharts.benchmarks

import android.content.Context
import androidx.core.content.edit
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/**
 * Per-item, per-category, and per-industry hide/show preferences for Benchmarks & Commodities.
 * Stored strictly locally in app-private storage (never synced).
 */
internal data class BenchmarkPrefs(
    val hiddenSeries: Set<String> = emptySet(),
    val hiddenCategories: Set<String> = emptySet(),
    val hiddenIndustries: Set<Industry> = emptySet(),
    val visibleHorizons: List<Horizon> = Horizon.entries
) {
    fun isSeriesHidden(series: BenchmarkSeries): Boolean =
        series.industry in hiddenIndustries ||
            BenchmarkCatalog.categoryKey(series.industry, series.category) in hiddenCategories ||
            series.id in hiddenSeries

    fun isIndustryHidden(industry: Industry): Boolean = industry in hiddenIndustries

    fun isCategoryHidden(industry: Industry, category: String): Boolean =
        BenchmarkCatalog.categoryKey(industry, category) in hiddenCategories

    fun hideSeries(id: String): BenchmarkPrefs = copy(hiddenSeries = hiddenSeries + id)
    fun showSeries(id: String): BenchmarkPrefs = copy(hiddenSeries = hiddenSeries - id)

    fun hideCategory(industry: Industry, category: String): BenchmarkPrefs =
        copy(hiddenCategories = hiddenCategories + BenchmarkCatalog.categoryKey(industry, category))

    fun showCategory(industry: Industry, category: String): BenchmarkPrefs =
        copy(hiddenCategories = hiddenCategories - BenchmarkCatalog.categoryKey(industry, category))

    fun hideIndustry(industry: Industry): BenchmarkPrefs =
        copy(hiddenIndustries = hiddenIndustries + industry)

    fun showIndustry(industry: Industry): BenchmarkPrefs =
        copy(hiddenIndustries = hiddenIndustries - industry)

    fun hiddenSeriesCount(catalog: List<BenchmarkSeries> = BenchmarkCatalog.CATALOG): Int =
        catalog.count(::isSeriesHidden)

    fun hiddenCommoditiesCount(catalog: List<BenchmarkSeries> = BenchmarkCatalog.CATALOG): Int =
        catalog.count { it.isCommodity && isSeriesHidden(it) }

    fun restoreAll(): BenchmarkPrefs = copy(
        hiddenSeries = emptySet(),
        hiddenCategories = emptySet(),
        hiddenIndustries = emptySet()
    )

    fun hasAnyHidden(): Boolean =
        hiddenSeries.isNotEmpty() || hiddenCategories.isNotEmpty() || hiddenIndustries.isNotEmpty()

    fun toJson(): String {
        val obj = JSONObject()
        obj.put("v", VERSION)
        obj.put("hidden_series", JSONArray(hiddenSeries.sorted()))
        obj.put("hidden_categories", JSONArray(hiddenCategories.sorted()))
        obj.put("hidden_industries", JSONArray(hiddenIndustries.map { it.key }.sorted()))
        obj.put("visible_horizons", JSONArray(visibleHorizons.map { it.key }))
        return obj.toString()
    }

    companion object {
        const val PREFS_KEY = "benchmarks.prefs.v1"
        private const val VERSION = 1

        fun fromJson(raw: String?): BenchmarkPrefs {
            if (raw.isNullOrBlank()) return BenchmarkPrefs()
            return try {
                val obj = JSONObject(raw)
                val series = readStringSet(obj.optJSONArray("hidden_series"))
                val categories = readStringSet(obj.optJSONArray("hidden_categories"))
                val industries = readStringSet(obj.optJSONArray("hidden_industries"))
                    .mapNotNull(Industry::fromKey).toSet()
                val horizons = readStringList(obj.optJSONArray("visible_horizons"))
                    .mapNotNull(Horizon::fromKey)
                    .distinct()
                    .takeIf { it.isNotEmpty() } ?: Horizon.entries
                BenchmarkPrefs(series, categories, industries, horizons)
            } catch (_: JSONException) {
                BenchmarkPrefs()
            }
        }

        private fun readStringSet(arr: JSONArray?): Set<String> {
            if (arr == null) return emptySet()
            val out = LinkedHashSet<String>(arr.length())
            for (i in 0 until arr.length()) {
                val s = arr.optString(i, "")
                if (s.isNotEmpty()) out.add(s)
            }
            return out
        }

        private fun readStringList(arr: JSONArray?): List<String> {
            if (arr == null) return emptyList()
            val out = ArrayList<String>(arr.length())
            for (i in 0 until arr.length()) {
                val s = arr.optString(i, "")
                if (s.isNotEmpty()) out.add(s)
            }
            return out
        }
    }
}

/** Local persistence backend for [BenchmarkPrefs] (abstracted for JVM unit tests). */
internal interface PrefsStorage {
    fun read(): String?
    fun write(raw: String)
}

internal class BenchmarkPrefsStore(private val storage: PrefsStorage) {
    constructor(context: Context, name: String = "benchmarks_prefs") : this(object : PrefsStorage {
        private val sp = context.getSharedPreferences(name, Context.MODE_PRIVATE)
        override fun read(): String? = sp.getString(BenchmarkPrefs.PREFS_KEY, null)
        override fun write(raw: String) = sp.edit { putString(BenchmarkPrefs.PREFS_KEY, raw) }
    })

    fun load(): BenchmarkPrefs = BenchmarkPrefs.fromJson(storage.read())

    fun save(prefs: BenchmarkPrefs) = storage.write(prefs.toJson())
}
