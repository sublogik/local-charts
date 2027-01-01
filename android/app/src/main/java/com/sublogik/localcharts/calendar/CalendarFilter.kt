package com.sublogik.localcharts.calendar

import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject
import java.util.Locale

/** G20 economies ("Top 20 economies"). */
val TOP_ECONOMIES: Set<String> = setOf(
    "ar", "au", "br", "ca", "cn", "de", "eu", "fr", "gb", "id",
    "in", "it", "jp", "kr", "mx", "ru", "sa", "tr", "us", "za"
)

/**
 * Persisted Economic Calendar filter configuration.
 * - Empty [impacts] means all impact levels (including unrated holidays).
 * - Empty [reports] means all events; non-empty ORs selected report families.
 * - Empty [countries] with `!topEconomies` means all countries.
 * - Empty [sectors] means all categories.
 */
data class CalendarFilter(
    val impacts: Set<Importance> = emptySet(),
    val reports: Set<ReportFamily> = emptySet(),
    val topEconomies: Boolean = false,
    val countries: Set<String> = setOf("us"),
    val sectors: Set<Sector> = emptySet()
) {
    fun matches(event: EconomicEvent): Boolean {
        val code = event.country.lowercase(Locale.ROOT)
        val everyCountry = !topEconomies && countries.isEmpty()
        val ofCountry = everyCountry ||
            (topEconomies && code in TOP_ECONOMIES) ||
            code in countries
        if (!ofCountry) return false

        val ofSector = sectors.isEmpty() || (event.sector != null && event.sector in sectors)
        if (!ofSector) return false

        val ofImpact = impacts.isEmpty() || event.importance in impacts
        if (!ofImpact) return false

        if (reports.isNotEmpty()) {
            val report = ReportFamily.of(event.name) ?: return false
            if (report !in reports) return false
        }
        return true
    }

    fun isUsHighlights(): Boolean =
        !topEconomies &&
            countries == setOf("us") &&
            impacts.isEmpty() &&
            sectors.isEmpty() &&
            reports == US_HIGHLIGHTS_REPORTS

    fun toggleImpact(level: Importance): CalendarFilter {
        val next = impacts.toMutableSet()
        if (!next.remove(level)) next.add(level)
        return copy(impacts = next)
    }

    fun toggleCountry(code: String): CalendarFilter {
        val normalized = code.lowercase(Locale.ROOT)
        return if (topEconomies && normalized in TOP_ECONOMIES) {
            val expanded = (TOP_ECONOMIES + countries).toMutableSet()
            expanded.remove(normalized)
            copy(topEconomies = false, countries = expanded)
        } else {
            val next = countries.toMutableSet()
            if (!next.remove(normalized)) next.add(normalized)
            copy(countries = next)
        }
    }

    fun toggleSector(sector: Sector): CalendarFilter {
        val next = sectors.toMutableSet()
        if (!next.remove(sector)) next.add(sector)
        return copy(sectors = next)
    }

    fun toggleReport(report: ReportFamily): CalendarFilter {
        val next = reports.toMutableSet()
        if (!next.remove(report)) next.add(report)
        return copy(reports = next)
    }

    fun toJson(): String {
        val obj = JSONObject()
        obj.put("version", JSON_VERSION)
        obj.put("topEconomies", topEconomies)
        obj.put("impacts", JSONArray(impacts.map { it.wire }.sorted()))
        obj.put("reports", JSONArray(reports.map { it.wire }.sorted()))
        obj.put("countries", JSONArray(countries.map { it.lowercase(Locale.ROOT) }.sorted()))
        obj.put("sectors", JSONArray(sectors.map { it.wire }.sorted()))
        return obj.toString()
    }

    companion object {
        private const val JSON_VERSION = 1

        val US_HIGHLIGHTS_REPORTS: Set<ReportFamily> = setOf(
            ReportFamily.CPI,
            ReportFamily.PPI,
            ReportFamily.FOMC,
            ReportFamily.CLAIMS,
            ReportFamily.PAYROLLS
        )

        fun unitedStates(): CalendarFilter = CalendarFilter(
            impacts = emptySet(),
            reports = emptySet(),
            topEconomies = false,
            countries = setOf("us"),
            sectors = emptySet()
        )

        fun usHighlights(): CalendarFilter = unitedStates().copy(reports = US_HIGHLIGHTS_REPORTS)

        fun top20(): CalendarFilter = CalendarFilter(
            impacts = emptySet(),
            reports = emptySet(),
            topEconomies = true,
            countries = emptySet(),
            sectors = emptySet()
        )

        fun allCountries(): CalendarFilter = CalendarFilter(
            impacts = emptySet(),
            reports = emptySet(),
            topEconomies = false,
            countries = emptySet(),
            sectors = emptySet()
        )

        fun fromJson(raw: String?): CalendarFilter {
            if (raw.isNullOrBlank()) return unitedStates()
            return try {
                val obj = JSONObject(raw)
                val impacts = parseStringSet(obj.optJSONArray("impacts"))
                    .mapNotNull { wire ->
                        Importance.entries.firstOrNull { it.wire == wire }
                    }
                    .toSet()
                val reports = parseStringSet(obj.optJSONArray("reports"))
                    .mapNotNull(ReportFamily::fromWire)
                    .toSet()
                val countries = parseStringSet(obj.optJSONArray("countries"))
                    .map { it.lowercase(Locale.ROOT) }
                    .filter { it.length == 2 && it.all { ch -> ch in 'a'..'z' } }
                    .toSet()
                val sectors = parseStringSet(obj.optJSONArray("sectors"))
                    .mapNotNull(Sector::fromWire)
                    .toSet()
                val topEconomies = obj.optBoolean("topEconomies", false)
                CalendarFilter(
                    impacts = impacts,
                    reports = reports,
                    topEconomies = topEconomies,
                    countries = countries,
                    sectors = sectors
                )
            } catch (_: JSONException) {
                unitedStates()
            }
        }

        private fun parseStringSet(array: JSONArray?): List<String> {
            if (array == null) return emptyList()
            val out = ArrayList<String>(array.length())
            for (i in 0 until array.length()) {
                if (array.isNull(i)) continue
                val item = (array.opt(i) as? String).orEmpty()
                if (item.isNotBlank()) out.add(item.trim().lowercase(Locale.ROOT))
            }
            return out
        }
    }
}
