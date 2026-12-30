package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Context
import android.os.Bundle
import android.view.View
import android.widget.TextView
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.data.Quotes
import com.sublogik.localcharts.model.Candle
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Instrument
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.NamedList
import org.junit.Assert.*
import org.junit.Test

class HomeScreenTest {
    private class Fixture(context: Context) : Activity() {
        override fun getSystemService(name: String) = baseContext.getSystemService(name)
        init { attachBaseContext(context) }
    }

    @Test fun moversUseTheLatestSessionEvenWhenOnlyTwoPricesAreAvailable() {
        val runner = InstrumentationRegistry.getInstrumentation()
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            lateinit var home: HomeScreen
            fun frame() {
                val drawn = java.util.concurrent.CountDownLatch(1)
                scenario.onActivity {
                    home.root.postOnAnimation { home.root.postOnAnimation { drawn.countDown() } }
                }
                assertTrue(drawn.await(5, java.util.concurrent.TimeUnit.SECONDS))
            }
            fun movers() = home.root.descendants.filterIsInstance<MarketRow>().filter { it.isShown }
                .mapNotNull { it.item?.symbol }.toList()
            fun quote(item: Series, day: Long, price: Double) {
                fun candle(at: Long, p: Double) = Candle(at, p, p, p, p, null)
                val bars = listOf(candle(day - 300, 100.0), candle(day, price))
                home.data(QuoteState(item, History(item, bars, day), QuoteState.Status.DELAYED))
            }
            scenario.onActivity { host ->
                home = HomeScreen(host, {}, {}, {}, { View(host) }) {}
                host.addContentView(home.root, android.view.ViewGroup.LayoutParams(-1, -1))
            }
            frame()
            lateinit var symbols: List<Series>
            scenario.onActivity {
                home.root.scrollTo(0, home.root.getChildAt(0).height)
                symbols = home.sources().filter { it.instrument.symbol in setOf("AAPL", "AMD", "AMZN", "GOOGL", "META", "MSFT") }
                assertEquals(6, symbols.size)
                symbols.forEachIndexed { i, item -> quote(item, 86400, 110.0 - i) }
            }
            frame()
            scenario.onActivity {
                assertEquals(symbols.take(4).map { it.instrument.symbol }, movers())
                symbols.take(4).forEach { item -> home.data(QuoteState(item, problem = Quotes.Failure.NETWORK)) }
                quote(symbols[4], 172800, 101.0)
                quote(symbols[5], 172800, 95.0)
            }
            frame()
            scenario.onActivity {
                assertEquals(listOf(symbols[5], symbols[4]).map { it.instrument.symbol }, movers())
                home.pause()
            }
        }
    }

    @Test fun offlineHomeCanReachDeviceSetupByScrolling() {
        ActivityScenario.launch(MainActivity::class.java).use { scenario ->
            // Allow a layout for the main content and another for the lazy setup card.
            repeat(3) {
                val drawn = java.util.concurrent.CountDownLatch(1)
                scenario.onActivity { host ->
                    val home = host.findViewById<android.widget.ScrollView>(R.id.home_scroll)
                    home.scrollTo(0, home.getChildAt(0).height)
                    home.postOnAnimation { home.postOnAnimation { drawn.countDown() } }
                }
                assertTrue(drawn.await(5, java.util.concurrent.TimeUnit.SECONDS))
            }
            scenario.onActivity { host ->
                val home = host.findViewById<android.widget.ScrollView>(R.id.home_scroll)
                val title = home.descendants.filterIsInstance<TextView>().first {
                    it.text == host.getString(R.string.sync_devices)
                }
                val row = generateSequence(title as View) { it.parent as? View }.first { it.isClickable }
                assertTrue("Device setup is unreachable after scrolling. Size ${row.width} x ${row.height}",
                    row.getGlobalVisibleRect(android.graphics.Rect()))
            }
        }
    }

    @Test fun homeShowsOnlyItsOwnMarketsAndOpensTheSelectedIndexOrList() {
        val runner = InstrumentationRegistry.getInstrumentation()
        runner.runOnMainSync {
            val host = Fixture(runner.targetContext)
            val linked = Instrument(Instrument.IBKR, "TEST")
            val other = NamedList("shared", "Demo", listOf(linked))
            var opened: Series? = null
            var listed: String? = null
            var settings = false
            var setup = 0
            val home = HomeScreen(host, { opened = it }, { settings = true }, { listed = it },
                { setup++; View(host) }) {}
            home.lists(listOf(Instrument("YAHOO", "PRIVATE")), listOf(other))
            val indices = home.sources()
            assertEquals(listOf("^GSPC", "^IXIC", "^RUT"), indices.map { it.instrument.symbol })
            assertTrue(indices.all { it.instrument.feed == Instrument.YAHOO })
            assertEquals(0, setup)
            val plot = home.root.descendants.filterIsInstance<Overview>().single()
            fun shows(price: Double) = plot.descendants.filterIsInstance<TextView>().any {
                it.text.toString() == QuoteText().price(price) && (it.parent as View).visibility == View.VISIBLE
            }
            fun answer(series: Series, price: Double): QuoteState {
                val bar = Candle(300, price, price, price, price, null)
                return QuoteState(series, History(series, listOf(bar), 300), QuoteState.Status.DELAYED)
            }
            home.data(answer(indices.first(), 120.75))
            assertTrue(shows(120.75))
            home.data(answer(linked.intraday(), 60.10))
            assertTrue(shows(120.75))
            val state = Bundle().apply {
                putString("index", indices.last().instrument.symbol)
                putBoolean("sectors", true)
            }
            home.restore(state)
            assertFalse(shows(120.75))
            home.data(answer(indices.last(), 19.50))
            assertTrue(shows(19.50))
            plot.performClick()
            assertEquals(indices.last(), opened)
            val kept = Bundle()
            home.save(kept)
            assertEquals(state.getString("index"), kept.getString("index"))
            assertTrue(kept.getBoolean("sectors"))
            home.data(QuoteState(indices.last(), problem = Quotes.Failure.NETWORK))
            assertFalse(shows(19.50))
            home.pause()
            home.data(answer(indices.last(), 19.50))
            assertFalse(shows(19.50))
            home.root.descendants.first { it.contentDescription == host.getString(R.string.settings) }.performClick()
            assertTrue(settings)
            val entry = home.root.descendants.filterIsInstance<TextView>().first { it.text.toString() == other.title }
            generateSequence(entry as View) { it.parent as? View }.first { it.isClickable }.performClick()
            assertEquals(other.id, listed)
        }
    }
}
