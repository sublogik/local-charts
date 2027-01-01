package com.sublogik.localcharts.link

import com.sublogik.localcharts.model.Candle
import org.json.JSONArray
import org.json.JSONException
import org.json.JSONObject

/** Why the PC could not do something. The PC sends codes and never IBKR's own words. */
internal enum class Code {
    UNSUPPORTED_FEED, UNKNOWN_SYMBOL, UNSUPPORTED_INTERVAL, NOT_SUBSCRIBED, OVERNIGHT_UNAVAILABLE, NO_DATA,
    GATEWAY_CLOSED, GATEWAY_SIGNED_OUT, DATA_TAKEN, RATE_LIMITED, BUSY, TOO_MANY, SUPERSEDED, TIMEOUT,
    BAD_REQUEST, UNKNOWN_TYPE, FAILED;

    companion object {
        private val names = entries.associateBy { it.name.lowercase(java.util.Locale.ROOT) }
        fun of(name: String) = names[name] ?: FAILED
        fun knows(name: String) = name in names
    }
}

internal enum class Gateway { UNKNOWN, CONNECTED, CLOSED, SIGNED_OUT }

/** A search hit. [symbol] is what a chart is asked for with, and is never shown. */
internal data class Found(
    val symbol: String, val ticker: String, val name: String, val kind: String,
    val exchange: String?, val currency: String?, val expiry: String?
)

/** What the PC says a market is, with its candles. Null for what it does not know, or not yet. */
internal data class About(
    val ticker: String? = null, val name: String? = null, val exchange: String? = null, val currency: String? = null,
    val decimals: Int? = null
)

internal class Have(val epoch: String, val rev: Long)

/** The messages of docs/phone-link-protocol.md, version 1. Times on the wire are milliseconds; a
 * [Candle] holds seconds. */
internal sealed interface FromPc {
    class Welcome(val version: Int, val now: Long, val subs: Int, val port: Int, val routes: List<Address>) : FromPc
    class Routes(val port: Int, val routes: List<Address>) : FromPc
    class Status(val gateway: Gateway, val since: Long?, val now: Long) : FromPc
    /** [flawed] when a candle was left out that no chart can draw. */
    class Snapshot(
        val sub: Int, val epoch: String, val rev: Long, val reset: Boolean, val session: String, val zone: String,
        val older: Boolean, val last: Long?, val candles: List<Candle>, val flawed: Boolean, val about: About = About(),
        /** When the trading day of the newest candle opened, in seconds. Null from an older PC, and where it does not
         * know. */
        val day: Long? = null
    ) : FromPc
    class Update(
        val sub: Int, val epoch: String, val from: Long, val rev: Long, val last: Long?,
        val candles: List<Candle>, val flawed: Boolean, val day: Long? = null
    ) : FromPc
    class Feed(
        val sub: Int, val state: State, val last: Long?, val open: Boolean?, val delay: Long?,
        val code: Code?, val retry: Long?
    ) : FromPc {
        enum class State { LOADING, LIVE, DELAYED, QUIET, TAKEN, GATEWAY, ERROR }
    }
    class Page(val id: Int, val sub: Int, val candles: List<Candle>, val end: Boolean) : FromPc
    class Results(val id: Int, val done: Boolean, val items: List<Found>) : FromPc
    class Pong(val id: Int, val now: Long) : FromPc
    class Error(val id: Int?, val sub: Int?, val code: Code, val retry: Long?) : FromPc

    companion object {
        /** What the contract allows, and what a row can show. */
        const val HITS = 30
        private const val SYMBOL = 128
        private const val NAME = 200
        private const val FIELD = 40
        private const val PLACES = 8

        /** Null for a type this version does not know. Throws [JSONException] for what is not the protocol. */
        fun read(text: String): FromPc? {
            val o = JSONObject(text)
            return when (o.getString("type")) {
                "welcome" -> Welcome(o.getInt("v"), o.getLong("now"), o.getJSONObject("limits").getInt("subs"),
                    o.getInt("port"), routes(o))
                "routes" -> Routes(o.getInt("port"), routes(o))
                "status" -> Status(when (o.getString("gateway")) {
                    "connected" -> Gateway.CONNECTED
                    "closed" -> Gateway.CLOSED
                    "signed_out" -> Gateway.SIGNED_OUT
                    else -> Gateway.UNKNOWN
                }, o.long("since"), o.getLong("now"))
                "snapshot" -> {
                    val (candles, flawed) = candles(o)
                    Snapshot(o.getInt("sub"), o.getString("epoch"), o.getLong("rev"), o.getBoolean("reset"),
                        o.getString("session"), o.getString("zone"), o.getBoolean("older"), o.long("last"), candles, flawed,
                        About(o.text("ticker", SYMBOL), o.text("name", NAME), o.text("exchange"), o.text("currency"),
                            o.long("decimals")?.toInt()?.takeIf { it in 0..PLACES }), o.day())
                }
                "update" -> {
                    val (candles, flawed) = candles(o)
                    Update(o.getInt("sub"), o.getString("epoch"), o.getLong("from"), o.getLong("rev"), o.long("last"),
                        candles, flawed, o.day())
                }
                "feed" -> Feed(o.getInt("sub"), when (o.getString("state")) {
                    "loading" -> Feed.State.LOADING
                    "live" -> Feed.State.LIVE
                    "delayed" -> Feed.State.DELAYED
                    "taken" -> Feed.State.TAKEN
                    "gateway" -> Feed.State.GATEWAY
                    "error" -> Feed.State.ERROR
                    // A state of a later version is not live.
                    else -> Feed.State.QUIET
                }, o.long("last"), if (o.isNull("open")) null else o.getBoolean("open"), o.long("delay_s"),
                    if (o.isNull("code")) null else Code.of(o.getString("code")), o.long("retry_ms"))
                "page" -> Page(o.getInt("id"), o.getInt("sub"), candles(o).first, o.getBoolean("end"))
                "results" -> {
                    val items = o.getJSONArray("items")
                    Results(o.getInt("id"), o.getBoolean("done"), (0 until minOf(items.length(), HITS)).mapNotNull { i ->
                        val item = items.getJSONObject(i)
                        val symbol = item.getString("symbol")
                        // Shortened it would be another market.
                        if (symbol.length > SYMBOL || symbol != Words.plain(symbol, SYMBOL)) return@mapNotNull null
                        val exchange = item.text("exchange")
                        val currency = item.text("currency")
                        // The PC's own list says the place in the name of a listing. Here it has fields of its own.
                        val name = Words.plain(item.getString("name"), NAME).removeSuffix(" · $exchange · $currency")
                        Found(symbol, Words.plain(item.getString("ticker"), SYMBOL), name, item.getString("kind").take(FIELD),
                            exchange, currency, item.text("expiry"))
                    })
                }
                "pong" -> Pong(o.getInt("id"), o.getLong("now"))
                "error" -> Error(o.long("id")?.toInt(), o.long("sub")?.toInt(), Code.of(o.getString("code")), o.long("retry_ms"))
                else -> null
            }
        }

        private fun JSONObject.long(name: String): Long? = if (isNull(name)) null else getLong(name)
        private fun JSONObject.day() = long("day")?.let { Math.floorDiv(it, 1000L) }
        private fun JSONObject.text(name: String, most: Int = FIELD): String? =
            if (isNull(name)) null else Words.plain(getString(name), most).ifEmpty { null }

        /** Addresses that may not be dialled are left out, whoever sent them. */
        private fun routes(o: JSONObject): List<Address> {
            val rows = o.getJSONArray("routes")
            return (0 until rows.length()).mapNotNull { Address.read(rows.getJSONObject(it).getString("address")) }
        }

        private fun candles(o: JSONObject): Pair<List<Candle>, Boolean> {
            val rows = o.getJSONArray("candles")
            val candles = ArrayList<Candle>(rows.length())
            for (i in 0 until rows.length()) {
                val row = rows.getJSONArray(i)
                val candle = Candle(Math.floorDiv(row.getLong(0), 1000L), row.getDouble(1), row.getDouble(2),
                    row.getDouble(3), row.getDouble(4), if (row.isNull(5)) null else row.getDouble(5))
                val last = candles.lastOrNull()
                if (candle.valid() && (last == null || last.time < candle.time)) candles.add(candle)
            }
            return candles to (candles.size < rows.length())
        }
    }
}

internal object ToPc {
    fun hello(app: String, workspace: Boolean = false) = JSONObject().put("type", "hello")
        .put("v", JSONArray().apply { if (workspace) put(2) }.put(1)).put("app", app.take(32))
        .toString()

    fun subscribe(sub: Int, symbol: String, interval: String, session: String, have: Have?): String =
        JSONObject().put("type", "subscribe").put("sub", sub).put("feed", "IBKR").put("symbol", symbol)
            .put("interval", interval).put("session", session)
            .apply { if (have != null) put("have", JSONObject().put("epoch", have.epoch).put("rev", have.rev)) }
            .toString()

    fun unsubscribe(sub: Int) = JSONObject().put("type", "unsubscribe").put("sub", sub).toString()

    /** [before] in seconds, as a candle's time. */
    fun history(id: Int, sub: Int, before: Long) =
        JSONObject().put("type", "history").put("id", id).put("sub", sub).put("before", before * 1000).toString()

    fun search(id: Int, query: String) =
        JSONObject().put("type", "search").put("id", id).put("feed", "IBKR").put("query", query).toString()

    fun ping(id: Int) = JSONObject().put("type", "ping").put("id", id).toString()
}

/** Text that another device wrote or shows. */
internal object Words {
    /** The characters that the PC leaves out of a phone's name: they draw nothing, or turn the direction of what is
     * around them. See `is_unseen` in src/link/pairing.rs. */
    private val unseen = listOf(0xad..0xad, 0x34f..0x34f, 0x61c..0x61c, 0x115f..0x1160, 0x17b4..0x17b5, 0x180b..0x180f,
        0x200b..0x200f, 0x2028..0x202e, 0x2060..0x206f, 0x3164..0x3164, 0xfe00..0xfe0f, 0xfeff..0xfeff, 0xffa0..0xffa0,
        0xfff0..0xfffb, 0xe0000..0xe0fff)

    private fun seen(text: String): List<Int> = text.codePoints().toArray().filter { point ->
        !Character.isISOControl(point) && point !in 0xd800..0xdfff && unseen.none { point in it }
    }

    private fun join(points: List<Int>) = buildString { points.forEach(::appendCodePoint) }.trim()

    /** One line of at most [most] characters. */
    fun plain(text: String, most: Int): String = join(seen(text.take(most * 2)).take(most))

    /** What the PC lists this phone as: the first of [names] that shows something, in the [NAME] bytes it takes. */
    fun phone(vararg names: String?): String {
        for (name in names) {
            var room = NAME
            val text = join(seen(name.orEmpty().trim()).dropWhile(Character::isWhitespace).takeWhile { point ->
                room -= String(Character.toChars(point)).toByteArray().size
                room >= 0
            })
            if (text.isNotEmpty()) return text
        }
        return "Android"
    }

    private const val NAME = 64
}
