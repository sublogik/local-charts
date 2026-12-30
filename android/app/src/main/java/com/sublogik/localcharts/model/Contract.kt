package com.sublogik.localcharts.model

import java.time.DateTimeException
import java.time.LocalDate

/** An IBKR contract as the PC writes it: `TICKER@EXCHANGE.CCY.ID` for a share outside the US,
 * `TICKER@EXCHANGE.CCY.KIND.ID` for the rest. The same rules as `ibkr_listing::parse` on the desktop. */
data class Contract(val kind: Kind, val ticker: String, val exchange: String, val currency: String) {
    enum class Kind(val tag: String) {
        STOCK("STK"), FUTURE("FUT"), CONTINUOUS_FUTURE("CONTFUT"), INDEX("IND"), FOREX("CASH"),
        COMMODITY("CMDTY"), CRYPTO("CRYPTO"), CFD("CFD"), FUND("FUND"), BOND("BOND")
    }

    /** Decimal places the desktop writes its prices with, where the kind alone says it. */
    val decimals: Int? get() = when (kind) {
        Kind.INDEX -> 2
        Kind.FOREX -> when {
            currency == "JPY" || currency == "HUF" -> 3
            ticker.startsWith("JPY.") -> 7
            else -> 5
        }
        else -> null
    }

    companion object {
        private val part = Regex("[A-Za-z0-9_-]+(?:[.][A-Za-z0-9_-]+)*")
        private val money = Regex("[A-Z]{3}")
        private val option = Regex("([A-Za-z][A-Za-z0-9]{0,5})([0-9]{2})([0-9]{2})([0-9]{2})[CPcp]([0-9]{8})")
        private val tags = Kind.entries.filter { it != Kind.STOCK }.associateBy { it.tag }

        fun parse(symbol: String): Contract? {
            val at = symbol.indexOf('@')
            if (at < 0) return null
            val ticker = symbol.substring(0, at)
            val details = symbol.substring(at + 1)
            val id = details.substringAfterLast('.', "")
            var rest = details.substringBeforeLast('.', "")
            val tagged = rest.substringAfterLast('.', "").let(tags::get)
            if (tagged != null) rest = rest.substringBeforeLast('.')
            val exchange = rest.substringBeforeLast('.', "")
            val currency = rest.substringAfterLast('.', "")
            val fits = ticker.isNotEmpty() && ticker.length <= 72 && '@' !in details && ticker.trim() == ticker &&
                ticker.none(Char::isISOControl) && exchange.length <= 32 && part.matches(exchange) &&
                money.matches(currency) && id.all { it in '0'..'9' } && (id.toIntOrNull() ?: 0) > 0
            return if (fits) Contract(tagged ?: Kind.STOCK, ticker, exchange, currency) else null
        }

        /** An option's own symbol, `AAPL261218C00250000`. */
        fun isOption(symbol: String): Boolean {
            val (_, year, month, day, strike) = option.matchEntire(symbol)?.destructured ?: return false
            return strike.toInt() > 0 && try {
                LocalDate.of(2000 + year.toInt(), month.toInt(), day.toInt())
                true
            } catch (_: DateTimeException) { false }
        }
    }
}
