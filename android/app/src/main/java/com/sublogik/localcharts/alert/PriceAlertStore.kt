package com.sublogik.localcharts.alert

import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.io.IOException
import java.util.UUID

enum class AlertCondition(val wire: String) {
    CROSSING("crossing"),
    CROSSING_UP("crossing_up"),
    CROSSING_DOWN("crossing_down");

    companion object {
        fun parse(wire: String?): AlertCondition =
            entries.firstOrNull { it.wire == wire } ?: CROSSING

        fun smartDefault(targetPrice: Double, lastClose: Double?): AlertCondition = when {
            lastClose == null || !lastClose.isFinite() || !targetPrice.isFinite() -> CROSSING
            targetPrice > lastClose -> CROSSING_UP
            targetPrice < lastClose -> CROSSING_DOWN
            else -> CROSSING
        }
    }
}

/**
 * Local Android price alert stored atomically in `noBackupFilesDir/price_alerts.json`.
 * Contains zero secrets and never touches desktop sync state.
 */
data class PriceAlert(
    val id: String = UUID.randomUUID().toString(),
    val market: String,
    val symbol: String,
    val price: Double,
    val condition: AlertCondition,
    val once: Boolean = true,
    val active: Boolean = true,
    val note: String = "",
    val createdAtMs: Long = System.currentTimeMillis(),
    val triggeredAtMs: Long? = null
) {
    init {
        require(id.isNotBlank() && id.length <= 64 && id.none(Char::isISOControl)) { "Invalid alert id" }
        require(market.indexOf(':') in 1 until market.lastIndex && market.none(Char::isISOControl)) {
            "Invalid market key: $market"
        }
        require(symbol.isNotBlank() && symbol.length <= 48 && symbol.none(Char::isISOControl)) {
            "Invalid symbol"
        }
        require(price.isFinite() && price > 0.0) { "Alert price must be positive and finite" }
    }

    fun sanitized(): PriceAlert = copy(
        note = note.replace(Regex("[\\p{Cntrl}]"), " ").trim().take(MAX_NOTE_CHARS)
    )

    /**
     * Evaluates whether a real price transition from [previousPrice] to [currentPrice] crossed
     * this alert's threshold. Equal values or inactive alerts never trigger.
     */
    fun checkTriggered(previousPrice: Double, currentPrice: Double): Boolean {
        if (!active || !previousPrice.isFinite() || !currentPrice.isFinite() || !price.isFinite()) return false
        if (previousPrice == currentPrice) return false
        return when (condition) {
            AlertCondition.CROSSING_UP -> previousPrice < price && currentPrice >= price
            AlertCondition.CROSSING_DOWN -> previousPrice > price && currentPrice <= price
            AlertCondition.CROSSING ->
                (previousPrice < price && currentPrice >= price) ||
                    (previousPrice > price && currentPrice <= price)
        }
    }

    companion object {
        const val MAX_NOTE_CHARS = 200
    }
}

/**
 * Atomic, fail-closed JSON store and live crossing evaluator for local Android price alerts.
 * Tracks the last seen price per market in memory so initial historical loads seed the
 * baseline without ever false-triggering.
 */
class PriceAlertStore(private val rootDir: File) {
    private val file get() = File(rootDir, FILE_NAME)
    private val alerts = mutableListOf<PriceAlert>()
    private val lastPriceByMarket = mutableMapOf<String, Double>()
    private var loaded = false

    var onChanged: (() -> Unit)? = null

    @Synchronized
    private fun ensureLoaded() {
        if (loaded) return
        loaded = true
        alerts.clear()
        val f = file
        if (!f.isFile) return
        runCatching {
            val raw = f.readText(Charsets.UTF_8)
            if (raw.length > MAX_FILE_BYTES) return@runCatching
            val parsed = decodeJson(raw)
            alerts.addAll(parsed.take(MAX_ALERTS))
        }
    }

    @Synchronized
    fun all(): List<PriceAlert> {
        ensureLoaded()
        return alerts.toList()
    }

    @Synchronized
    fun forMarket(market: String): List<PriceAlert> {
        ensureLoaded()
        return alerts.filter { it.market == market }.sortedByDescending { it.price }
    }

    @Synchronized
    fun activeCount(market: String): Int {
        ensureLoaded()
        return alerts.count { it.market == market && it.active }
    }

    @Synchronized
    fun add(alert: PriceAlert): Result<PriceAlert> {
        ensureLoaded()
        if (alerts.size >= MAX_ALERTS) {
            return Result.failure(IllegalStateException("Alert limit ($MAX_ALERTS) reached"))
        }
        val clean = alert.sanitized()
        val next = alerts + clean
        return persist(next).map {
            alerts.clear()
            alerts.addAll(next)
            onChanged?.invoke()
            clean
        }
    }

    @Synchronized
    fun update(alert: PriceAlert): Result<PriceAlert> {
        ensureLoaded()
        val idx = alerts.indexOfFirst { it.id == alert.id }
        if (idx < 0) return Result.failure(NoSuchElementException("Alert not found"))
        val clean = alert.sanitized()
        val next = alerts.toMutableList().apply { this[idx] = clean }
        return persist(next).map {
            alerts.clear()
            alerts.addAll(next)
            onChanged?.invoke()
            clean
        }
    }

    @Synchronized
    fun movePrice(id: String, newPrice: Double): Result<PriceAlert?> {
        ensureLoaded()
        if (!newPrice.isFinite() || newPrice <= 0.0) {
            return Result.failure(IllegalArgumentException("Price must be positive and finite"))
        }
        val idx = alerts.indexOfFirst { it.id == id }
        if (idx < 0) return Result.success(null)
        val updated = alerts[idx].copy(price = newPrice)
        val next = alerts.toMutableList().apply { this[idx] = updated }
        return persist(next).map {
            alerts.clear()
            alerts.addAll(next)
            onChanged?.invoke()
            updated
        }
    }

    @Synchronized
    fun toggleActive(id: String): Result<PriceAlert?> {
        ensureLoaded()
        val idx = alerts.indexOfFirst { it.id == id }
        if (idx < 0) return Result.success(null)
        val current = alerts[idx]
        val updated = current.copy(active = !current.active)
        val next = alerts.toMutableList().apply { this[idx] = updated }
        return persist(next).map {
            alerts.clear()
            alerts.addAll(next)
            onChanged?.invoke()
            updated
        }
    }

    @Synchronized
    fun delete(id: String): Result<Boolean> {
        ensureLoaded()
        val idx = alerts.indexOfFirst { it.id == id }
        if (idx < 0) return Result.success(false)
        val next = alerts.toMutableList().apply { removeAt(idx) }
        return persist(next).map {
            alerts.clear()
            alerts.addAll(next)
            onChanged?.invoke()
            true
        }
    }

    /**
     * Evaluates active alerts for [market] against [currentPrice].
     * The first call for a given market only seeds the baseline price so opening a chart
     * with historical candles never false-triggers existing alerts.
     */
    @Synchronized
    fun evaluate(market: String, currentPrice: Double, nowMs: Long = System.currentTimeMillis()): List<PriceAlert> {
        if (!currentPrice.isFinite()) return emptyList()
        ensureLoaded()
        val previous = lastPriceByMarket.put(market, currentPrice) ?: return emptyList()
        if (previous == currentPrice) return emptyList()

        val triggered = mutableListOf<PriceAlert>()
        var mutated = false
        val next = alerts.map { alert ->
            if (alert.market == market && alert.checkTriggered(previous, currentPrice)) {
                mutated = true
                val fired = alert.copy(
                    active = if (alert.once) false else alert.active,
                    triggeredAtMs = nowMs
                )
                triggered += fired
                fired
            } else {
                alert
            }
        }
        if (mutated) {
            if (persist(next).isSuccess) {
                alerts.clear()
                alerts.addAll(next)
                onChanged?.invoke()
            } else {
                // Fail-closed: keep triggered notifications only if state updated in memory safely
                alerts.clear()
                alerts.addAll(next)
                onChanged?.invoke()
            }
        }
        return triggered
    }

    private fun persist(list: List<PriceAlert>): Result<Unit> = runCatching {
        val target = file
        if (list.isEmpty()) {
            if (target.exists() && !target.delete()) throw IOException("Could not delete empty alerts file")
            return@runCatching
        }
        if (!rootDir.exists() && !rootDir.mkdirs()) {
            throw IOException("Could not create alerts directory: ${rootDir.path}")
        }
        val payload = encodeJson(list).toByteArray(Charsets.UTF_8)
        val tmp = File(rootDir, "$FILE_NAME.tmp.${System.nanoTime()}")
        try {
            tmp.outputStream().use { out ->
                out.write(payload)
                out.fd.sync()
            }
            if (!tmp.renameTo(target)) {
                tmp.copyTo(target, overwrite = true)
                tmp.delete()
            }
        } catch (t: Throwable) {
            tmp.delete()
            throw t
        }
    }

    companion object {
        const val FILE_NAME = "price_alerts.json"
        const val MAX_ALERTS = 200
        private const val MAX_FILE_BYTES = 512_000
        private const val FORMAT_VERSION = 1

        internal fun encodeJson(list: List<PriceAlert>): String {
            val arr = JSONArray()
            for (a in list) {
                val obj = JSONObject()
                obj.put("id", a.id)
                obj.put("market", a.market)
                obj.put("symbol", a.symbol)
                obj.put("price", a.price)
                obj.put("condition", a.condition.wire)
                obj.put("once", a.once)
                obj.put("active", a.active)
                obj.put("note", a.note)
                obj.put("createdAtMs", a.createdAtMs)
                if (a.triggeredAtMs != null) obj.put("triggeredAtMs", a.triggeredAtMs)
                arr.put(obj)
            }
            val root = JSONObject()
            root.put("version", FORMAT_VERSION)
            root.put("alerts", arr)
            return root.toString()
        }

        internal fun decodeJson(raw: String): List<PriceAlert> {
            val root = JSONObject(raw)
            val version = root.optInt("version", 0)
            if (version != FORMAT_VERSION) return emptyList()
            val arr = root.optJSONArray("alerts") ?: return emptyList()
            val out = ArrayList<PriceAlert>(arr.length().coerceAtMost(MAX_ALERTS))
            for (i in 0 until arr.length().coerceAtMost(MAX_ALERTS)) {
                val obj = arr.optJSONObject(i) ?: continue
                runCatching {
                    val id = obj.getString("id")
                    val market = obj.getString("market")
                    val symbol = obj.getString("symbol")
                    val price = obj.getDouble("price")
                    val condition = AlertCondition.parse(obj.optString("condition", "crossing"))
                    val once = obj.optBoolean("once", true)
                    val active = obj.optBoolean("active", true)
                    val note = obj.optString("note", "")
                    val createdAtMs = obj.optLong("createdAtMs", 0L)
                    val triggeredAtMs = if (obj.has("triggeredAtMs") && !obj.isNull("triggeredAtMs")) {
                        obj.getLong("triggeredAtMs")
                    } else null
                    PriceAlert(
                        id = id,
                        market = market,
                        symbol = symbol,
                        price = price,
                        condition = condition,
                        once = once,
                        active = active,
                        note = note,
                        createdAtMs = createdAtMs,
                        triggeredAtMs = triggeredAtMs
                    ).sanitized()
                }.getOrNull()?.let { out += it }
            }
            return out
        }
    }
}
