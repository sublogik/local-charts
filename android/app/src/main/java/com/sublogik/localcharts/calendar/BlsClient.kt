package com.sublogik.localcharts.calendar

import okhttp3.MediaType.Companion.toMediaType
import okhttp3.OkHttpClient
import okhttp3.Request
import okhttp3.RequestBody.Companion.toRequestBody
import java.io.IOException
import java.time.Instant
import java.time.ZoneOffset

/**
 * Official keyless U.S. Bureau of Labor Statistics Public Data API v1 client.
 * Posts a single batched JSON request per report family (<= 11 series, well within BLS v1's
 * 25-series limit) with bounded response size and zero hardcoded keys.
 */
class BlsClient(
    private val http: OkHttpClient
) {
    /** Fetches [report] covering the 3 calendar years ending at the UTC year of [nowMs]. */
    fun fetch(report: BlsReport, nowMs: Long = System.currentTimeMillis()): BlsResult {
        val endYear = Instant.ofEpochMilli(nowMs).atZone(ZoneOffset.UTC).year
        return fetchForYear(report, endYear)
    }

    internal fun fetchForYear(report: BlsReport, endYear: Int): BlsResult {
        val payload = report.requestBody(endYear)
        val request = Request.Builder()
            .url(BLS_API_V1_URL)
            .header("Accept", "application/json")
            .header("User-Agent", USER_AGENT)
            .post(payload.toRequestBody(JSON_MEDIA_TYPE))
            .build()
        return try {
            http.newCall(request).execute().use { response ->
                when {
                    response.code == 429 -> BlsResult.Err(BlsError.RateLimited)
                    response.code >= 400 -> BlsResult.Err(BlsError.Fetch("HTTP ${response.code}"))
                    else -> {
                        val body = readBoundedUtf8(response, MAX_BODY_BYTES)
                        BlsParser.parseResponse(report, body)
                    }
                }
            }
        } catch (e: IOException) {
            BlsResult.Err(BlsError.Fetch(e.message ?: "Network error"))
        } catch (e: RuntimeException) {
            BlsResult.Err(BlsError.Fetch(e.message ?: "Request failed"))
        }
    }

    companion object {
        /** At most 11 monthly series over 3 years is < 100 KB; cap strictly at 2 MB. */
        const val MAX_BODY_BYTES: Int = 2 * 1024 * 1024
        private const val USER_AGENT = "LocalCharts-Android"
        private val JSON_MEDIA_TYPE = "application/json; charset=utf-8".toMediaType()
    }
}
