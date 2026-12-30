package com.sublogik.localcharts.data

import android.content.Context
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.LayoutSlot
import org.junit.After
import org.junit.Assert.*
import org.junit.Test
import java.util.UUID

class LayoutLibraryTest {
    private val name = "qa-layout-" + UUID.randomUUID()
    private val context = InstrumentationRegistry.getInstrumentation().targetContext
    private val desktop = ChartLayout("layout.318", "Day", List(64) {
        when (it) {
            0 -> LayoutSlot(Instrument("DXFEED", "SPY"), "1D")
            1 -> LayoutSlot(Instrument("BINANCE", "ETHUSDT"), "1h")
            else -> LayoutSlot(Instrument("YAHOO", "S$it"), "5m")
        }
    })
    private fun create() = LayoutLibrary(context, name)

    @After fun remove() {
        context.deleteSharedPreferences(name)
    }

    @Test fun editingOneSomeAndAllKeepsTheDesktopCopySeparateAndSurvivesRestart() {
        val library = create()
        library.open(desktop)
        assertNull(desktop.slots[0].series)
        library.choose(6)
        library.showPage(7)
        library.choose(63)
        assertEquals(56..63, library.indices())
        library.change(desktop.replacing(library.selected) { it.copy(period = "15m") })
        val edited = requireNotNull(library.current)
        assertEquals(listOf(6, 63), edited.slots.indices.filter { edited.slots[it].interval == Interval.FIFTEEN })
        assertEquals(Interval.FIVE, desktop.slots[63].interval)
        assertTrue(library.dirty)
        assertTrue(create().local.isEmpty())
        assertTrue(library.saveCopy("Swing"))
        assertFalse(library.dirty)
        library.selectAll()
        val slots = requireNotNull(library.current).slots
        val eligible = library.selected.filterTo(mutableSetOf()) { slots[it].supportsSession }
        library.change(library.current!!.replacing(eligible) { it.copy(session = LayoutSlot.EXTENDED) })
        val saved = create().local.single()
        assertEquals(62, saved.slots.count { it.series?.prePost == true })
        assertEquals(desktop.slots.take(2), saved.slots.take(2))
        assertEquals("Swing", saved.title)
        library.choose(0)
        library.change(saved.excluding(library.selected))
        assertEquals(saved.slots.drop(1), create().local.single().slots)
        library.selectAll()
        library.change(library.current!!.excluding(library.selected))
        assertNull(library.current)
        assertTrue(create().local.isEmpty())
        assertEquals(64, desktop.slots.size)
    }

    @Test fun unreadableSavedListIsNeverOverwrittenByACopy() {
        val prefs = context.getSharedPreferences(name, Context.MODE_PRIVATE)
        prefs.edit().putString("saved", "broken").apply()
        val library = create()
        library.open(desktop)
        assertFalse(library.saveCopy("Backup"))
        assertTrue(library.unreadable)
        assertEquals("broken", prefs.getString("saved", null))
    }
}
