package com.sublogik.localcharts.link

import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Series

/** The candles of one chart as the PC last said them. It changes only through the PC's own messages and
 * is never edited in place: a [History] that was handed out stays as it was. */
internal data class Book(
    val epoch: String, val rev: Long, val history: History, val older: Boolean, val hours: Hours,
) {
    val have get() = Have(epoch, rev)

    /** The book after [update], or null when it does not follow on this one and the chart starts over. */
    fun apply(update: FromPc.Update, now: Long): Book? {
        if (update.epoch != epoch || update.from > rev) return null
        // The answer to `have` when nothing changed. It says that this is the newest there is.
        if (update.rev <= rev) {
            // Candles kept from before the PC said when the day opened.
            return if (update.rev < rev || update.day == null || update.day == history.dayStart) this
                else copy(history = history.copy(dayStart = update.day))
        }
        val next = merged(update.candles, now)
        return copy(rev = update.rev, history = if (next.dayStart == update.day) next else next.copy(dayStart = update.day))
    }

    private fun merged(changed: List<Candle>, now: Long): History {
        val bars = history.bars
        val only = changed.singleOrNull()
        if (only != null && only.time >= bars.last().time) return history.tick(only, now)
        if (changed.isEmpty()) return history
        val result = ArrayList<Candle>(bars.size + changed.size)
        var next = 0
        for (bar in bars) {
            while (next < changed.size && changed[next].time < bar.time) result.add(changed[next++])
            if (next < changed.size && changed[next].time == bar.time) result.add(changed[next++]) else result.add(bar)
        }
        while (next < changed.size) result.add(changed[next++])
        return history.copy(bars = result.takeLast(History.MAX_BARS), asOf = now)
    }

    /** Adds [page], which is before the first candle. */
    fun extend(page: FromPc.Page): Book {
        val first = history.bars.first().time
        val before = page.candles.filter { it.time < first }
        // A page with nothing new would be asked for again and again.
        if (before.isEmpty()) return copy(older = false)
        val room = History.MAX_BARS - history.bars.size
        return copy(older = !page.end && before.size < room,
            history = history.copy(bars = before.takeLast(room) + history.bars))
    }

    companion object {
        /** What the chart holds once [snapshot] arrived. Older candles stay only if they join on with the
         * same prices: anything else may have a hole in it, or a split. */
        fun of(series: Series, snapshot: FromPc.Snapshot, held: Book?, now: Long): Book? {
            val first = snapshot.candles.firstOrNull() ?: return null
            val old = held?.history?.bars
            val at = if (snapshot.reset || old == null) -1 else old.binarySearchBy(first.time) { it.time }
            val joins = at > 0 && old!![at].let {
                it.open == first.open && it.high == first.high && it.low == first.low && it.close == first.close
            }
            val kept = if (joins) old!!.subList(0, at) else emptyList()
            val bars = (kept + snapshot.candles).takeLast(History.MAX_BARS)
            val contract = series.instrument.contract
            val history = History(series, bars, now, currency = snapshot.about.currency ?: series.instrument.currency,
                venue = snapshot.about.exchange ?: contract?.exchange.orEmpty(), zone = if (series.interval.intraday) snapshot.zone else "UTC",
                decimals = snapshot.about.decimals ?: contract?.decimals ?: places(bars), dayStart = snapshot.day)
            return Book(snapshot.epoch, snapshot.rev, history,
                if (joins) held!!.older else snapshot.older, Hours.wire(snapshot.session) ?: Hours.REGULAR)
        }

        /** The fewest places, from two to five, that write the latest prices as they are. */
        internal fun places(bars: List<Candle>): Int {
            val recent = bars.takeLast(40)
            return (2..4).firstOrNull { digits ->
                val scale = Math.pow(10.0, digits.toDouble())
                recent.all { bar ->
                    doubleArrayOf(bar.open, bar.high, bar.low, bar.close).all {
                        Math.abs(it * scale - Math.rint(it * scale)) < 1e-4
                    }
                }
            } ?: 5
        }
    }
}
