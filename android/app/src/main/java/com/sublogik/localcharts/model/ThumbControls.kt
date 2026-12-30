package com.sublogik.localcharts.model

import kotlin.math.abs

internal enum class HandPreference { RIGHT, LEFT }
internal enum class Control { SYMBOL, INTERVAL, MORE }

internal fun controlOrder(hand: HandPreference) =
    if (hand == HandPreference.LEFT) Control.entries else Control.entries.reversed()

internal object SymbolCarousel {
    fun next(symbols: List<Instrument>, current: Instrument, dx: Float): Instrument? {
        if (abs(dx) <= 36f) return null
        return adjacent(symbols, current, dx < 0)
    }

    fun adjacent(symbols: List<Instrument>, current: Instrument, forward: Boolean): Instrument? {
        if (symbols.size < 2) return null
        val index = symbols.indexOf(current)
        val target = when {
            forward -> (index + 1) % symbols.size
            index <= 0 -> symbols.lastIndex
            else -> index - 1
        }
        return symbols[target].takeUnless { it == current }
    }
}

internal object IntervalScrub {
    val defaults = listOf(Interval.MINUTE, Interval.FIVE, Interval.FIFTEEN, Interval.HOUR, Interval.DAY, Interval.WEEK)

    fun preview(favorites: List<Interval>, current: Interval, dx: Float, dy: Float): Interval? {
        if (favorites.isEmpty()) return null
        val distance = if (-dy > abs(dx)) -dy else -dx
        if (abs(distance) <= 28f) return null
        return step(favorites, current, (distance / 28f).toInt())
    }

    fun step(favorites: List<Interval>, current: Interval, steps: Int): Interval? {
        if (favorites.isEmpty()) return null
        val index = favorites.indexOf(current)
        // From a nonfavorite interval, start at the next longer/shorter favorite.
        val start = if (index >= 0) index else favorites.count { it < current } - if (steps > 0) 1 else 0
        return favorites[Math.floorMod(start + steps, favorites.size)]
    }
}
