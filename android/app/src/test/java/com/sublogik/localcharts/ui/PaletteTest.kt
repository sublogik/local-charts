package com.sublogik.localcharts.ui

import kotlin.math.pow
import org.junit.Assert.*
import org.junit.Test

class PaletteTest {
    private fun contrast(a: Int, b: Int): Double {
        fun luminance(rgb: Int): Double {
            fun channel(shift: Int): Double {
                val c = (rgb ushr shift and 255) / 255.0
                return if (c <= .04045) c / 12.92 else ((c + .055) / 1.055).pow(2.4)
            }
            return .2126 * channel(16) + .7152 * channel(8) + .0722 * channel(0) + .05
        }
        val ratio = luminance(a) / luminance(b)
        return maxOf(ratio, 1 / ratio)
    }

    @Test fun textTagsAndGraphicalMarksStayLegible() {
        for (mode in ThemeMode.entries) for (night in listOf(true, false)) for (safe in listOf(true, false)) {
            with(Palette(mode, night, safe)) {
                assertEquals(mode == ThemeMode.DARK || mode == ThemeMode.SYSTEM && night, dark)
                val data = listOf(positive, negative, amber, orchid)
                for (bg in listOf(base, panel, fill, floating)) {
                    for (ink in data + listOf(text, muted)) {
                        assertTrue("$mode $safe ${ink.toUInt().toString(16)}", contrast(bg, ink) >= 4.5)
                    }
                    for (mark in data) assertTrue(contrast(bg, mark) >= 3)
                }
                for (tag in data + text) assertTrue(contrast(tag, inverseText) >= 4.5)
            }
        }
    }

    @Test fun chromeStaysNeutralEvenWithTheAlternativeDataPair() {
        for (mode in ThemeMode.entries) with(Palette(mode, night = false, colorBlindSafe = true)) {
            for (color in listOf(base, panel, floating, fill, line, grid, text, muted, inverseText)) {
                val channels = listOf(color and 255, color shr 8 and 255, color shr 16 and 255)
                assertTrue(channels.max() - channels.min() <= 28)
            }
            assertNotEquals(positive, Palette(mode, false, false).positive)
        }
    }
}
