package com.sublogik.localcharts.ui

internal enum class ThemeMode { SYSTEM, DARK, LIGHT, OUTDOOR }

/** One immutable palette per activity. Keep chrome neutral, including selection and focus. */
internal class Palette(mode: ThemeMode, night: Boolean, val colorBlindSafe: Boolean) {
    val dark = mode == ThemeMode.DARK || (mode == ThemeMode.SYSTEM && night)
    val outdoor = mode == ThemeMode.OUTDOOR
    private fun tone(night: Int, day: Int, sun: Int = day) =
        (if (dark) night else if (outdoor) sun else day) or (0xff shl 24)

    val base = tone(0x0a0b0b, 0xf3f4f1, 0xffffff)
    val plot = tone(0x070808, 0xffffff)
    val panel = tone(0x151716, 0xffffff, 0xf7f8f5)
    val floating = tone(0x171918, 0xfafbfa, 0xffffff)
    val fill = tone(0x222523, 0xe8ebe7, 0xdee3dd)
    val line = tone(0x2b2e2c, 0xd4d8d2, 0x969c95)
    val edge = tone(0x414542, 0xc2c7c1, 0x626961)
    val grid = tone(0x1a1d1b, 0xe9ede8, 0xd3d8d2)
    val text = tone(0xf4f5f3, 0x141715, 0x000000)
    val muted = tone(0xa6aba7, 0x515951, 0x29312b)
    val inverseText = tone(0x0b0d0c, 0xffffff)
    val tray = tone(0x1b1d1c, 0xffffff, 0xf7f8f5)
    val dockEdge = tone(0x343735, 0xd8dcd6, 0x626961)
    // Source marks from assets/source_logos, with contrast for the current surface.
    val yahoo = tone(0xb18aff, 0x6001d2)
    val binance = tone(0xf3ba2f, 0x946400)
    val ibkr = tone(0xff5963, 0xd81223)
    val finder = tone(0x2b2d2c, 0xffffff)
    val pill = tone(0xf0f1ed, 0x191c1a, 0x000000)
    val success = tone(0x37d2aa, 0x00634c, 0x004234)
    val positive = if (colorBlindSafe) tone(0x91e3b0, 0x075733, 0x003e23) else success
    val negative = if (colorBlindSafe) tone(0xffa25b, 0x913800, 0x762500)
        else tone(0xff6973, 0xac182b, 0x8b0013)
    val amber = tone(0xedba66, 0x794700, 0x693c00)
    val orchid = tone(0xd6aaf2, 0x712c85, 0x551062)
    val wick = if (dark) .85f else if (outdoor) 1.4f else 1.1f
    val ripple = (text and 0xffffff) or 0x28000000
    val marks = intArrayOf(0xffcd74, 0xf49f86, 0x8ddfc3, 0xe7e6df, 0xd4df82, 0xffb889, 0xfa969d, 0xaed7c8, 0xded7c6)
    val markInk = 0xff161813.toInt()

    fun movement(value: Double?) = when {
        value == null || value == 0.0 -> muted
        value > 0 -> positive
        else -> negative
    }
}
