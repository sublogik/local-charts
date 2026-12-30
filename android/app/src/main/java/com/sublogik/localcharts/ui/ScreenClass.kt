package com.sublogik.localcharts.ui

internal enum class ScreenClass(val rail: Int, val glance: Int) {
    COMPACT(0, 36), PORTRAIT(0, 44), LANDSCAPE(56, 36), COVER(0, 40),
    UNFOLDED(64, 40), TABLETOP(56, 32), TABLET(72, 44);

    val combined get() = this == LANDSCAPE || this == TABLET

    companion object {
        fun resolve(width: Int, height: Int, horizontalHalfOpen: Boolean = false) = when {
            horizontalHalfOpen -> TABLETOP
            width >= 600 && height < 540 -> LANDSCAPE
            width >= 840 -> TABLET
            width >= 600 -> UNFOLDED
            height < 660 -> COMPACT
            width < 360 -> COVER
            else -> PORTRAIT
        }
    }
}
