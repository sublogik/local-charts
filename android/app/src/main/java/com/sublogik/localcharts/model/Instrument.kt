package com.sublogik.localcharts.model

import java.util.Locale

/** Provider and raw contract form the key, independently of the label on a chart. */
data class Instrument(val feed: String, val symbol: String) {
    init {
        require(feed.matches(provider) && symbol.isNotBlank() && symbol.length <= 512)
        require(symbol.none(Char::isISOControl))
    }

    val direct: Boolean = when (feed) {
        BINANCE -> binancePair.matches(symbol)
        YAHOO -> yahooSymbol.matches(symbol)
        else -> false
    }

    /** Comes from the user's own PC. The phone never asks IBKR itself. */
    val linked: Boolean = feed == IBKR && symbol.length <= 128 && symbol.all { it.code in 33..126 || it == ' ' } &&
        symbol.trim() == symbol

    /** There is a chart of it on this phone, from its provider or from the PC. */
    val charted: Boolean get() = direct || linked

    /** What the PC's symbol says of the market. Null for a US share, whose symbol is its ticker. */
    val contract: Contract? by lazy(LazyThreadSafetyMode.PUBLICATION) { if (linked) Contract.parse(symbol) else null }

    // Exclude names where a stock-style pre/post session would be
    // misleading, even before the first quote arrives.
    val stockHours: Boolean = feed == YAHOO && direct &&
        !symbol.startsWith('^') && '=' !in symbol && !noStockSession.matches(symbol)

    /** A future or a currency pair. Its trading day opens the evening before its date, so midnight on the
     * exchange's clock is in the middle of it. */
    val overnight: Boolean by lazy(LazyThreadSafetyMode.PUBLICATION) {
        if (linked) contract?.kind in overnightKinds
        else feed == YAHOO && (symbol.endsWith("=F") || symbol.endsWith("=X") || futures.matches(symbol))
    }

    val ticker: String get() = when {
        feed != IBKR -> symbol
        linked -> contract?.ticker ?: symbol
        else -> symbol.substringBefore('|').substringBefore('@')
    }

    /** Known without a request. Yahoo and Binance say it with their candles. */
    val currency: String get() = if (linked) contract?.currency ?: "USD" else ""

    /** A US share or fund on IBKR, the only market there with hours to choose from. */
    val usShare: Boolean get() = linked && '@' !in symbol && !Contract.isOption(symbol)

    val key: String = "$feed:$symbol"

    companion object {
        const val BINANCE = "BINANCE"
        const val YAHOO = "YAHOO"
        const val IBKR = "IBKR"
        private val provider = Regex("[A-Z0-9_.-]{1,48}")
        private val noStockSession = Regex(
            """.*(?:[.](?:CME|CBT|CMX|NYB|NYM)|-(?:USD|CAD|EUR|GBP|JPY|AUD|BTC|ETH)|[0-9]{6}[CP][0-9]{8})"""
        )
        private val overnightKinds = setOf(Contract.Kind.FUTURE, Contract.Kind.CONTINUOUS_FUTURE,
            Contract.Kind.FOREX, Contract.Kind.COMMODITY)
        private val futures = Regex(".+[.](?:CME|CBT|CMX|NYB|NYM)")
        private val binancePair = Regex("[A-Z0-9]{4,30}")
        private val yahooSymbol = Regex("[A-Z0-9^][A-Z0-9.^_=\\-]{0,47}")

        /** Whether the PC's [symbol] can be opened and kept here. */
        fun valid(feed: String, symbol: String) = symbol.length in 1..128 && symbol.isNotBlank() &&
            symbol.none(Char::isISOControl) && Instrument(feed, symbol).charted

        /** The highlighted row is also the Enter target. A prefix or an
         * explicit tap always wins. Never send partial input to a provider. */
        fun resolve(query: String, primary: String, useOther: Boolean, known: (Instrument) -> Boolean): Instrument? {
            val first = typed(query, primary)
            if (!useOther || ':' in query || (first != null && known(first))) return first
            val other = if (primary == BINANCE) YAHOO else BINANCE
            return typed(query, other)?.takeIf(known) ?: first
        }

        fun typed(query: String, preferred: String): Instrument? {
            val text = query.trim().uppercase(Locale.ROOT)
            val body = text.substringAfter(':').trim()
            val feed = when (text.substringBefore(':', preferred)) {
                "YF", YAHOO -> YAHOO
                BINANCE -> BINANCE
                else -> return null
            }
            val symbol = when (feed) {
                BINANCE -> body.replace("/", "")
                else -> body
            }
            return if (symbol.length in 1..48 && symbol.none(Char::isISOControl)) {
                Instrument(feed, symbol).takeIf { it.direct }
            } else null
        }
    }
}

/** Yahoo and Binance keep the intervals the phone always had. The PC has all of these for its charts. */
enum class Interval(
    val label: String, val wire: String, val seconds: Long,
    val binance: String = "", val yahoo: String = "", val yahooDays: Long = 0
) {
    MINUTE("1m", "1m", 60, "1m", "1m", 7),
    TWO("2m", "2m", 120),
    THREE("3m", "3m", 180),
    FIVE("5m", "5m", 300, "5m", "5m", 59),
    TEN("10m", "10m", 600),
    FIFTEEN("15m", "15m", 900, "15m", "15m", 59),
    THIRTY("30m", "30m", 1800, "30m", "30m", 59),
    HOUR("1h", "1h", 3600, "1h", "60m", 729),
    TWO_HOURS("2h", "2h", 7200),
    THREE_HOURS("3h", "3h", 10800),
    FOUR_HOURS("4h", "4h", 14400),
    DAY("1D", "1d", 86400, "1d", "1d", 1826),
    WEEK("1W", "1w", 604800, "1w", "1wk", 7305),
    MONTH("1M", "1M", 2678400, "1M", "1mo", 18263);

    val intraday: Boolean get() = ordinal < DAY.ordinal
    private val everywhere: Boolean get() = yahooDays > 0

    fun offered(instrument: Instrument) = everywhere || instrument.linked

    /** This one, or the next shorter one that the market has. */
    fun nearest(instrument: Instrument): Interval =
        entries.last { it.ordinal <= ordinal && it.offered(instrument) }

    companion object {
        fun parse(label: String?) = entries.firstOrNull { it.label == label }
        fun of(instrument: Instrument) = entries.filter { it.offered(instrument) }
    }
}

/** The hours a chart shows. The names on the wire are the PC's; the digit is the one in cache keys. */
enum class Hours(val wire: String, val digit: Int) {
    /** [ALL] is the 24-hour day with every venue's night, [EXCHANGES] the 23 hours the exchanges trade themselves. */
    REGULAR("regular", 0), EXTENDED("extended", 1), ALL("all", 2), EXCHANGES("23h", 4), EXTENDED_DAYS("extended_days", 3);

    companion object {
        fun wire(name: String) = entries.firstOrNull { it.wire == name }
    }
}

/** [hours] is what the user chose. It is kept over a change of interval or symbol that cannot show it. */
data class Series(val instrument: Instrument, val interval: Interval, val hours: Hours = Hours.REGULAR) {
    /** None where the market has one session only. */
    val choices: List<Hours> get() = when {
        instrument.stockHours && interval.intraday -> SHARES
        instrument.usShare -> if (interval.intraday) US_SHARES else US_DAYS
        else -> emptyList()
    }
    val supportsSession: Boolean get() = choices.isNotEmpty()

    /** The closest the market has, as on the desktop. */
    val shown: Hours get() {
        val had = choices
        val near = if (interval.intraday && hours == Hours.EXTENDED_DAYS) Hours.ALL else hours
        return when {
            near in had -> near
            (near == Hours.ALL || near == Hours.EXCHANGES) && Hours.EXTENDED in had -> Hours.EXTENDED
            else -> Hours.REGULAR
        }
    }
    val prePost: Boolean get() = shown == Hours.EXTENDED
    val key: String = "${instrument.key}/${interval.label}/${shown.digit}"

    private companion object {
        val SHARES = listOf(Hours.REGULAR, Hours.EXTENDED)
        val US_SHARES = listOf(Hours.REGULAR, Hours.EXTENDED, Hours.ALL, Hours.EXCHANGES)
        val US_DAYS = listOf(Hours.REGULAR, Hours.EXTENDED_DAYS)
    }
}
