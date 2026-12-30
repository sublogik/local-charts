package com.sublogik.localcharts.ui

import com.sublogik.localcharts.ui.ScreenClass.*
import org.junit.Assert.assertEquals
import org.junit.Test

class ScreenClassTest {
    @Test fun resizingSwitchesNavigationAndHeaderTogether() {
        assertEquals(COMPACT, ScreenClass.resolve(359, 659))
        assertEquals(COMPACT, ScreenClass.resolve(599, 539))
        assertEquals(COVER, ScreenClass.resolve(359, 660))
        assertEquals(PORTRAIT, ScreenClass.resolve(360, 660))
        assertEquals(PORTRAIT, ScreenClass.resolve(599, 900))
        assertEquals(LANDSCAPE, ScreenClass.resolve(600, 539))
        assertEquals(LANDSCAPE, ScreenClass.resolve(840, 390))
        assertEquals(UNFOLDED, ScreenClass.resolve(600, 540))
        assertEquals(UNFOLDED, ScreenClass.resolve(839, 840))
        assertEquals(TABLET, ScreenClass.resolve(840, 540))
        assertEquals(TABLETOP, ScreenClass.resolve(840, 540, horizontalHalfOpen = true))
    }
}
