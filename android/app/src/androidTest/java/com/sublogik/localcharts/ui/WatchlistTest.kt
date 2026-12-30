package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.Application
import android.content.Context
import android.view.View
import android.view.ViewGroup
import android.widget.EditText
import android.widget.ListView
import android.widget.TextView
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.R
import com.sublogik.localcharts.sync.NamedList
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.WatchAppearance
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import org.junit.Assert.*
import org.junit.Test
import java.util.UUID

class WatchlistTest {
    private class Fixture(context: Context) : Activity() {
        override fun getSystemService(name: String) = baseContext.getSystemService(name)

        init {
            attachBaseContext(context)
        }
    }

    private fun descendants(view: View): Sequence<View> = sequence {
        yield(view)
        if (view is ViewGroup) for (i in 0 until view.childCount) yieldAll(descendants(view.getChildAt(i)))
    }

    @Test fun watchlistColumnsAreRememberedIndependentlyWhenReopened() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val file = "watch-columns-" + UUID.randomUUID()
        try {
            val all = WatchAppearance()
            assertEquals(all, MobileState(context, file).watchAppearance)
            for (choice in listOf(all.copy(logos = false), all.copy(names = false), all.copy(sparks = false),
                all.copy(last = false), all.copy(change = false), all)) {
                MobileState(context, file).watchAppearance = choice
                assertEquals(choice, MobileState(context, file).watchAppearance)
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun scanKeepsDatedMatchesAndOnlyResumesUnansweredRowsAfterAChart() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val name = "qa-scan-" + UUID.randomUUID()
        try {
            val store = MobileState(context, name)
            val first = Instrument(Instrument.YAHOO, "FIRST")
            val next = Instrument(Instrument.YAHOO, "NEXT")
            store.favorites = listOf(first, next)
            runner.runOnMainSync {
                val session = ScanSession()
                val requests = mutableListOf<Boolean>()
                var opened: Instrument? = null
                fun view() = ScreenerView(Fixture(context), session, store, { opened = it }, {}, { requests.add(it) })
                val screen = view()
                screen.show(emptyList(), emptyMap())
                assertTrue(screen.sources().isEmpty())
                assertTrue(requests.isEmpty())
                descendants(screen.root).filterIsInstance<TextView>()
                    .single { it.text == context.getString(R.string.screener_run) }.performClick()
                assertEquals(listOf(true), requests)
                assertEquals(listOf(first.intraday(), next.intraday()), screen.sources())
                val bar = Candle(300L, 2.0, 2.0, 2.0, 2.0, null)
                val state = QuoteState(first.intraday(), History(first.intraday(), listOf(bar), 305),
                    QuoteState.Status.STREAMING)
                screen.data(state)
                screen.pause()
                val resumed = view()
                resumed.show(emptyList(), emptyMap(), restore = true)
                val list = descendants(resumed.root).filterIsInstance<ListView>().single()
                assertEquals(listOf(next.intraday()), resumed.sources())
                val index = list.headerViewsCount
                val row = list.adapter.getView(index, null, list) as MarketRow
                assertTrue(row.contentDescription.contains(moment(300_000L)))
                assertFalse(row.contentDescription.contains(context.getString(R.string.streaming)))
                list.performItemClick(row, index, list.getItemIdAtPosition(index))
                assertEquals(first, opened)
                store.favorites = listOf(next)
                resumed.show(emptyList(), emptyMap())
                assertTrue(resumed.sources().isEmpty())
                assertEquals(list.headerViewsCount, list.count)
                assertEquals(listOf(true, false), requests)
                resumed.pause()
            }
        } finally {
            context.deleteSharedPreferences(name)
        }
    }

    @Test fun aSymbolThisPhoneCannotPriceStaysListedAndSaysSo() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val name = "qa-list-" + UUID.randomUUID()
        val context = runner.targetContext
        try {
            val store = MobileState(context, name)
            assertTrue(store.addFavorites(listOf(Instrument("DXFEED", "SPY"), Instrument("YAHOO", "AMD"), Instrument("IBKR", "SPY"))))
            runner.runOnMainSync {
                val pc = PcCharts(context.applicationContext as Application)
                val watch = WatchlistView(Fixture(context), store, pc, {}) {}
                val list = descendants(watch.root).filterIsInstance<ListView>().single()
                assertEquals(3, list.count)
                // Each row reuses the view of the one before.
                var row: View? = null
                val marked = (0 until list.count).map { i ->
                    row = list.adapter.getView(i, row, list)
                    requireNotNull(row).contentDescription.contains(context.getString(R.string.symbol_unavailable))
                }
                // Nor is the second marked for being from another feed, or the third, which the PC would send.
                assertEquals(listOf(true, false, false), marked)
                fun shown(text: String) = (0 until list.count).any { i ->
                    list.adapter.getView(i, null, list).contentDescription.contains(text)
                }
                assertFalse(shown("Advanced Micro Devices"))
                watch.showLists(emptyList(), mapOf("YAHOO:AMD" to "Advanced Micro Devices"))
                assertTrue(shown("Advanced Micro Devices"))
                descendants(watch.root).filterIsInstance<EditText>().single().setText("micro dev")
                assertEquals(1, list.count)
                pc.close()
            }
        } finally {
            context.deleteSharedPreferences(name)
        }
    }

    @Test fun filteringReplacesDemandAndRejectsLatePricesEvenWhenTheIndexIsUnchanged() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val name = "qa-filter-" + UUID.randomUUID()
        val context = runner.targetContext
        val first = Instrument("YAHOO", "FIRST")
        val second = Instrument("YAHOO", "SECOND")
        val price = 123.45
        val history = History(first.intraday(), listOf(Candle(100, price, price, price, price, null)), 100)
        val state = QuoteState(history.series, history, QuoteState.Status.DELAYED)
        try {
            val store = MobileState(context, name)
            store.favorites = listOf(first, second)
            runner.runOnMainSync {
                val pc = PcCharts(context.applicationContext as Application)
                try {
                    var opened: Instrument? = null
                    val watch = WatchlistView(Fixture(context), store, pc, {}) { opened = it }
                    val list = watch.root.findViewById<ListView>(R.id.watchlist_scroll)
                    fun filter(text: String) {
                        descendants(watch.root).filterIsInstance<EditText>().single().setText(text)
                        fun exact(n: Int) = View.MeasureSpec.makeMeasureSpec(n, View.MeasureSpec.EXACTLY)
                        watch.root.measure(exact(context.d(390)), exact(context.d(740)))
                        watch.root.layout(0, 0, context.d(390), context.d(740))
                    }
                    fun description() = list.getChildAt(0).contentDescription.toString()
                    val number = QuoteText().price(price)
                    filter(first.symbol)
                    assertEquals(listOf(first.intraday()), watch.sources())
                    watch.data(state)
                    assertTrue(description().contains(number))
                    watch.data(state.copy(history = null, status = QuoteState.Status.OFFLINE, problem = Quotes.Failure.NETWORK))
                    assertFalse(description().contains(number))
                    watch.data(state)
                    val oldRow = list.adapter.getView(0, null, list)
                    filter(second.symbol)
                    assertEquals(listOf(second.intraday()), watch.sources())
                    list.performItemClick(oldRow, 0, 0)
                    assertNull(opened)
                    list.performItemClick(list.getChildAt(0), 0, 0)
                    assertEquals(second, opened)
                    watch.data(state)
                    assertTrue(description().contains(second.symbol))
                    assertFalse(description().contains(number))
                    filter(first.symbol)
                    assertEquals(listOf(first.intraday()), watch.sources())
                    assertFalse(description().contains(number))
                    watch.pause()
                    watch.data(state)
                    assertFalse(description().contains(number))
                } finally {
                    pc.close()
                }
            }
        } finally {
            context.deleteSharedPreferences(name)
        }
    }

    @Test fun selectionSurvivesFilteringAndDoesNotEagerlyInflateThousandsOfRows() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val name = "qa-list-" + UUID.randomUUID()
        val context = runner.targetContext
        try {
            val store = MobileState(context, name)
            store.favorites = List(5000) { Instrument("YAHOO", "S$it") }
            runner.runOnMainSync {
                val fixture = Fixture(context)
                val pc = PcCharts(context.applicationContext as Application)
                val watch = WatchlistView(fixture, store, pc, {}) { error("Selection must not navigate") }
                val views = descendants(watch.root).toList()
                val list = views.filterIsInstance<ListView>().single()
                val filter = views.filterIsInstance<EditText>().single()
                val labels = views.filterIsInstance<TextView>()
                fun action(id: Int) = labels.first { it.text.toString() == context.getString(id) }.performClick()
                fun chosen(count: Int) = labels.any { it.text.toString() == context.getString(R.string.edit_counts, count) }
                assertEquals(5000, list.count)
                assertTrue(views.size < 100)
                views.first { it.contentDescription == context.getString(R.string.select) }.performClick()
                filter.setText("S101")
                assertEquals(11, list.count)
                action(R.string.select_all)
                assertTrue(chosen(11))
                filter.setText("S3499")
                assertEquals(1, list.count)
                list.performItemClick(list.adapter.getView(0, null, list), 0, 0)
                filter.text.clear()
                assertEquals(5000, list.count)
                assertTrue(chosen(12))
                val saved = android.os.Bundle()
                watch.save(saved)
                val next = WatchlistView(fixture, store, pc, {}) { error("Selection must not navigate") }
                next.restore(saved, emptyList(), emptyMap(), watch.selection)
                assertEquals(watch.selection!!.symbols, next.selection!!.symbols)
                assertEquals(12, next.selection!!.symbols.size)
                assertTrue(watch.cancelSelection())
                assertFalse(watch.cancelSelection())
                assertEquals(5000, store.favorites.size)
                store.point("test-workspace")
                val synced = NamedList("example", "Desk", listOf(Instrument("YAHOO", "EXAMPLE")))
                val pending = android.os.Bundle().apply {
                    putString("list", synced.id)
                    putString("filter", "EXAMPLE")
                    putBoolean("filterOpen", true)
                }
                watch.restore(pending, emptyList(), emptyMap())
                assertEquals(5000, list.count)
                watch.showLists(listOf(synced))
                assertEquals(listOf(synced.symbols.single()), watch.carousel(listOf(synced)))
                assertEquals(1, list.count)
                assertEquals("EXAMPLE", filter.text.toString())
            }
        } finally {
            context.deleteSharedPreferences(name)
        }
    }
}
