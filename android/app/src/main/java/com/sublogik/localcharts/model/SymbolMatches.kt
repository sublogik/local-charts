package com.sublogik.localcharts.model

/** Completing a ticker on the phone must not send a search prefix to either provider.
 * Enter still opens exactly the listing the user typed, including an explicit feed. */
internal data class SymbolMatches(
    val typed: Instrument?, val preview: Instrument?, val other: List<Instrument>
) {
    companion object {
        fun forQuery(
            text: String, primary: String, auto: Boolean, known: Set<Instrument>, confirmed: Instrument? = null
        ): SymbolMatches {
            val exact = Instrument.resolve(text, primary, auto, known::contains)
            val prefix = ':' in text
            val query = text.substringAfter(':').trim()
            val matches = known.asSequence().filter { item ->
                item.direct && (if (prefix) item.feed == exact?.feed else auto || item.feed == primary) &&
                    item.ticker.contains(if (item.feed == Instrument.BINANCE) query.replace("/", "") else query, true)
            }
            val best = when {
                exact != null && (exact in known || exact == confirmed) -> exact
                else -> matches.firstOrNull { it.ticker.startsWith(query, true) } ?: matches.firstOrNull()
            }
            return SymbolMatches(exact, best, matches.filter { it != best }.take(15).toList())
        }
    }
}
