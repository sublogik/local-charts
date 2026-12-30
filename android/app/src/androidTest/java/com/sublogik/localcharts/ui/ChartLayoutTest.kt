package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Context
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.Canvas
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import androidx.core.view.descendants
import com.sublogik.localcharts.data.Quotes
import android.widget.TextView
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.*
import org.junit.Assert.*
import org.junit.Test
import java.io.File
import java.util.Locale
import java.util.UUID

class ChartLayoutTest {
    private class Fixture(context: Context) : Activity() {
        override fun getSystemService(name: String) = baseContext.getSystemService(name)

        init {
            attachBaseContext(context)
        }
    }

    private fun checkControls(view: View, minimum: Int) {
        if (view.visibility != View.VISIBLE) return
        if (view.isClickable && view !is ChartView) {
            assertTrue("$view", view.width >= minimum && view.height >= minimum)
            val parent = view.parent as View
            assertTrue("$view", view.left >= 0 && view.top >= 0 && view.right <= parent.width && view.bottom <= parent.height)
            if (view is TextView) {
                for (i in 0 until view.lineCount) assertEquals(view.text.toString(), 0, view.layout.getEllipsisCount(i))
            }
        }
        if (view is ViewGroup) for (i in 0 until view.childCount) checkControls(view.getChildAt(i), minimum)
    }

    @Test fun chartShortcutsPreviewBeforeReleaseAndNeverTurnAPinchIntoASymbolChange() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val file = "chart-shortcuts-" + UUID.randomUUID()
        try {
            runner.runOnMainSync {
                val host = Fixture(context)
                val store = MobileState(context, file)
                val list = listOf("DEMO", "NEXT").map { Instrument(Instrument.YAHOO, it) }
                val item = Series(list.first(), Interval.FIVE)
                val opened = mutableListOf<Series>()
                val screen = ChartScreen(host, store, { opened.add(it) }, {}, {}, {}, {}, { list }, { _, _ -> }) { null }
                screen.bind(item)
                screen.render(QuoteState(item, History(item, List(60) {
                    Candle(it * 300L, 10.0, 12.0, 9.0, 11.0, 10.0)
                }, 18000), QuoteState.Status.DELAYED))
                val root = screen.root
                fun exact(n: Int) = View.MeasureSpec.makeMeasureSpec(n, View.MeasureSpec.EXACTLY)
                root.measure(exact(host.d(390)), exact(host.d(710)))
                root.layout(0, 0, host.d(390), host.d(710))
                val image = Bitmap.createBitmap(root.width, root.height, Bitmap.Config.ARGB_8888)
                root.draw(Canvas(image))
                image.recycle()
                var time = android.os.SystemClock.uptimeMillis()
                var start = time
                fun send(action: Int, fingers: Int, dx: Int = 0, dy: Int = 0, spread: Int = 0) {
                    time += 12
                    if (action == MotionEvent.ACTION_DOWN) start = time
                    val index = if (action == MotionEvent.ACTION_POINTER_DOWN ||
                        action == MotionEvent.ACTION_POINTER_UP) fingers - 1 else 0
                    val event = MotionEvent.obtain(start, time, action or (index shl MotionEvent.ACTION_POINTER_INDEX_SHIFT),
                        fingers, Array(fingers) { i -> MotionEvent.PointerProperties().apply {
                            id = i + 4
                            toolType = MotionEvent.TOOL_TYPE_FINGER
                        } }, Array(fingers) { i -> MotionEvent.PointerCoords().apply {
                            x = host.dp * (125 + i * 32 + dx + (2 * i - 1) * spread)
                            y = host.dp * (166 + dy)
                            pressure = 1f
                        } }, 0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0)
                    try { screen.chart.onTouchEvent(event) } finally { event.recycle() }
                }
                fun touch(count: Int) {
                    send(MotionEvent.ACTION_DOWN, 1)
                    for (i in 2..count) send(MotionEvent.ACTION_POINTER_DOWN, i)
                }
                fun release(count: Int, dx: Int = 0, dy: Int = 0) {
                    for (i in count downTo 2) send(MotionEvent.ACTION_POINTER_UP, i, dx, dy)
                    send(MotionEvent.ACTION_UP, 1, dx, dy)
                }
                touch(3)
                send(MotionEvent.ACTION_MOVE, 3, dx = -54)
                assertTrue(opened.isEmpty())
                assertTrue(root.descendants.filterIsInstance<TextView>().any {
                    it.visibility == View.VISIBLE && it.text.toString() == "NEXT"
                })
                release(3, dx = -54)
                assertEquals(listOf(item.copy(instrument = list.last())), opened)
                touch(3)
                send(MotionEvent.ACTION_MOVE, 3, dy = -60)
                release(3, dy = -60)
                assertEquals(2, opened.size)
                assertTrue(opened.last().interval > item.interval)
                touch(3)
                send(MotionEvent.ACTION_MOVE, 3, dx = 65)
                send(MotionEvent.ACTION_CANCEL, 3)
                touch(2)
                send(MotionEvent.ACTION_MOVE, 2, spread = 16)
                send(MotionEvent.ACTION_POINTER_DOWN, 3)
                send(MotionEvent.ACTION_MOVE, 3, dx = 55)
                release(3, dx = 55)
                assertEquals(2, opened.size)
                touch(4)
                send(MotionEvent.ACTION_POINTER_UP, 4)
                send(MotionEvent.ACTION_MOVE, 3, dx = 80)
                release(3, dx = 80)
                assertFalse(screen.fullscreen)
                touch(4)
                release(4)
                assertTrue(screen.fullscreen)
                screen.bind(item.copy(interval = Interval.HOUR))
                assertTrue(screen.fullscreen)
                screen.bind(item)
                screen.render(QuoteState(item, History(item,
                    listOf(Candle(300, 10.0, 12.0, 9.0, 11.0, null)), 300), QuoteState.Status.DELAYED))
                touch(4)
                release(4)
                assertFalse(screen.fullscreen)
                screen.pause()
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun secondFingerOnChartTypeCancelsTheDockTapAndSwipe() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val file = "chart-dock-" + UUID.randomUUID()
        try {
            runner.runOnMainSync {
                val config = Configuration(context.resources.configuration).apply {
                    screenWidthDp = 390
                    screenHeightDp = 844
                    fontScale = 1f
                }
                val host = Fixture(context.createConfigurationContext(config))
                val store = MobileState(context, file)
                val screen = ChartScreen(host, store, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }
                val pages = mutableListOf<Page>()
                screen.onNavigate = { pages.add(it) }
                val item = Instrument(Instrument.YAHOO, "DEMO").intraday()
                screen.bind(item)
                screen.render(QuoteState(item, History(item,
                    listOf(Candle(300, 10.0, 12.0, 9.0, 11.0, null)), 300), QuoteState.Status.DELAYED))
                fun exact(dp: Int) = View.MeasureSpec.makeMeasureSpec(host.d(dp), View.MeasureSpec.EXACTLY)
                screen.root.measure(exact(390), exact(844))
                screen.root.layout(0, 0, host.d(390), host.d(844))

                val handle = screen.root.descendants.single { it.contentDescription == host.getString(R.string.show_dock) }
                val toolbar = handle.parent as ViewGroup
                val candles = store.options.candles
                val typeLabel = host.getString(if (candles) R.string.line_chart else R.string.candle_chart)
                val type = toolbar.descendants.single { it.contentDescription == typeLabel }
                assertSame(toolbar, type.parent)
                // Deliver the contacts together. Dispatching directly to the handle misses a
                // toolbar splitting the second finger into an independent chart-type press.
                var typePressed = false
                fun gesture(second: View?, dx: Int) {
                    val down = android.os.SystemClock.uptimeMillis()
                    val fingers = Array(2) { i -> MotionEvent.PointerProperties().apply {
                        id = i + 1
                        toolType = MotionEvent.TOOL_TYPE_FINGER
                    } }
                    val points = arrayOf(handle, second ?: handle).map { view ->
                        MotionEvent.PointerCoords().apply {
                            x = view.x + view.width * .5f
                            y = view.y + view.height * .5f
                            pressure = 1f
                        }
                    }.toTypedArray()
                    fun send(action: Int, elapsed: Long, count: Int = 1) {
                        val event = MotionEvent.obtain(down, down + elapsed,
                            action or ((count - 1) shl MotionEvent.ACTION_POINTER_INDEX_SHIFT), count, fingers, points,
                            0, 0, 1f, 1f, 0, 0, android.view.InputDevice.SOURCE_TOUCHSCREEN, 0)
                        try { assertTrue(toolbar.dispatchTouchEvent(event)) } finally { event.recycle() }
                    }
                    send(MotionEvent.ACTION_DOWN, 0)
                    if (second != null) {
                        send(MotionEvent.ACTION_POINTER_DOWN, 20, 2)
                        typePressed = typePressed || type.isPressed
                        send(MotionEvent.ACTION_POINTER_UP, 42, 2)
                    }
                    points[0].x += dx * host.dp
                    if (dx != 0) send(MotionEvent.ACTION_MOVE, 60)
                    send(MotionEvent.ACTION_UP, 80)
                }
                for ((dx, expected) in listOf(0 to Page.CHART, -55 to Page.WATCHLIST)) {
                    gesture(handle, dx)
                    gesture(type, dx)
                    assertEquals("Second finger with dx=$dx", emptyList<Page>(), pages)
                    assertEquals(candles, store.options.candles)
                    assertFalse(typePressed)
                    gesture(null, dx)
                    assertEquals(listOf(expected), pages)
                    pages.clear()
                }
                screen.pause()
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun toolbarSwipesFromTheMiddleAndBothControlsTurnPagesWithoutSwitchingSeries() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val file = "chart-pages-" + UUID.randomUUID()
        try {
            runner.runOnMainSync {
                for (width in listOf(390, 360, 320)) for (hand in HandPreference.entries) {
                    val config = Configuration(context.resources.configuration).apply {
                        screenWidthDp = width
                        screenHeightDp = 844
                        fontScale = 1f
                    }
                    val host = Fixture(context.createConfigurationContext(config))
                    val store = MobileState(context, file).apply { handPreference = hand }
                    val symbols = listOf("FIRST", "SECOND").map { Instrument(Instrument.YAHOO, it) }
                    val opened = mutableListOf<Series>()
                    val pages = mutableListOf<Page>()
                    val item = Series(symbols.first(), Interval.FIVE)
                    val bar = ChartControlBar(host, store, { symbols }, { fail("search") },
                        { _, _ -> fail("feed") }, { fail("settings") }, { opened.add(it) },
                        { fail("type") }, { fail("studies") }, width >= 350) { pages.add(it) }
                    bar.bind(item)
                    fun exact(dp: Int) = View.MeasureSpec.makeMeasureSpec(host.d(dp), View.MeasureSpec.EXACTLY)
                    val row = bar.root
                    row.measure(exact(width), exact(48))
                    row.layout(0, 0, host.d(width), host.d(48))
                    val ticker = row.descendants.single { it.contentDescription?.contains("FIRST") == true }
                    val interval = row.descendants.single {
                        it.contentDescription?.startsWith(host.getString(R.string.interval)) == true
                    }
                    fun swipe(x: Float, dx: Int, dy: Int = 0, end: Int = dx, endY: Int = dy,
                              cancel: Boolean = false, flick: Boolean = false) {
                        val down = android.os.SystemClock.uptimeMillis()
                        fun send(action: Int, elapsed: Long, xOffset: Int, yOffset: Int) {
                            val event = MotionEvent.obtain(down, down + elapsed, action, x + xOffset * host.dp,
                                (24 + yOffset) * host.dp, 0)
                            try { assertTrue(row.dispatchTouchEvent(event)) } finally { event.recycle() }
                        }
                        send(MotionEvent.ACTION_DOWN, 0, 0, 0)
                        if (!flick) send(MotionEvent.ACTION_MOVE, 75, dx, dy)
                        send(if (cancel) MotionEvent.ACTION_CANCEL else MotionEvent.ACTION_UP,
                            if (flick) 45 else 110, end, endY)
                    }
                    fun View.center() = x + this.width * .5f
                    for (start in listOf(row.width * .5f, ticker.center(), interval.center())) {
                        swipe(start, -52, -9)
                        swipe(start, 52)
                        swipe(start, -65, end = 1)
                        swipe(start, 65, cancel = true)
                        assertEquals("width=$width hand=$hand start=$start, changed=$opened",
                            listOf(Page.WATCHLIST, Page.HOME), pages)
                        assertTrue(opened.isEmpty())
                        pages.clear()
                    }
                    swipe(ticker.center(), -22, flick = true)
                    swipe(interval.center(), 26, flick = true)
                    assertEquals(listOf(Page.WATCHLIST, Page.HOME), pages)
                    pages.clear()
                    swipe(ticker.center(), 1, -48, endY = 0)
                    swipe(interval.center(), -2, -38, endY = 0)
                    assertTrue(opened.isEmpty())
                    swipe(ticker.center(), 2, -48)
                    swipe(interval.center(), 2, -38)
                    assertEquals(listOf(item.copy(instrument = symbols.last()), item.copy(interval = Interval.FIFTEEN)), opened)
                    assertTrue(pages.isEmpty())
                }
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun aTileClearsItsCandleAndQuoteWhenTheFeedWithdrawsThePrice() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val item = Instrument("YAHOO", "TEST").intraday()
        val history = History(item, listOf(Candle(300, 100.0, 110.0, 90.0, 105.0, null)), 300)
        runner.runOnMainSync {
            val tile = ChartTile(runner.targetContext, com.sublogik.localcharts.model.LayoutSlot.from(item),
                com.sublogik.localcharts.model.ChartOptions(ema = 9, sma = 21), {}, {})
            val plot = tile.root.descendants.filterIsInstance<MiniChart>().single()
            fun shows(text: String) = tile.root.descendants.filterIsInstance<TextView>()
                .any { it.visibility == View.VISIBLE && it.text.toString() == text }
            val price = QuoteText().price(105.0)
            val quote = QuoteState(item, history, QuoteState.Status.DELAYED)
            tile.update(quote)
            assertSame(history, plot.history)
            assertTrue(shows(price))
            assertFalse(shows(runner.targetContext.getString(R.string.format_percent, QuoteText().percent(5.0))))
            val other = item.copy(interval = Interval.HOUR)
            tile.update(QuoteState(other, history.copy(series = other)))
            assertSame(history, plot.history)
            tile.update(QuoteState(item, problem = Quotes.Failure.NETWORK))
            assertNull(plot.history)
            assertFalse(shows(price))
            assertTrue(shows(runner.targetContext.getString(R.string.no_network)))
            tile.update(quote.copy(history = history.copy(series = other)))
            assertNull(plot.history)
            assertFalse(shows(price))
        }
    }

    @Test fun aStillVisibleCardGivesUpAnExpiredPcPreview() {
        val runner = InstrumentationRegistry.getInstrumentation()
        runner.runOnMainSync {
            val host = runner.targetContext
            val series = List(28) { Instrument(Instrument.IBKR, "S$it").intraday() }
            val last = series.last()
            val data = History(last, listOf(Candle(500, 7.0, 8.0, 6.0, 7.0, null)), 500)
            val quote = QuoteState(last, data, QuoteState.Status.STREAMING,
                note = com.sublogik.localcharts.link.Note(com.sublogik.localcharts.link.Say.LIVE))
            val cards = series.chunked(4).mapIndexed { i, window ->
                ChartLayout("card$i", "Test $i", window.map(LayoutSlot::from))
            }
            // The same bottom row can stay attached as higher-priority slots enter the viewport.
            var first = cards.size - 2
            val list = PreviewList(host, { i -> if (i < first) emptyList()
                else cards[i].slots.mapNotNull { it.series } }, {})
            list.adapter = object : android.widget.BaseAdapter() {
                override fun getCount() = cards.size
                override fun getItem(position: Int) = cards[position]
                override fun getItemId(position: Int) = position.toLong()
                override fun getView(position: Int, recycled: View?, parent: ViewGroup) =
                    (recycled as? LayoutCard ?: LayoutCard(host, ChartOptions(), {}, {})).apply {
                        bind(getItem(position), list::quote)
                    }
            }
            fun render() {
                fun exact(px: Int) = View.MeasureSpec.makeMeasureSpec(px, View.MeasureSpec.EXACTLY)
                val height = host.d(300 * cards.size)
                list.measure(exact(host.d(390)), exact(height))
                list.layout(0, 0, host.d(390), height)
            }
            fun mini() = list.descendants.filterIsInstance<MiniChart>().last()
            fun deliver() = list.accept(quote) { (it as LayoutCard).data(quote) }
            render()
            assertEquals(series.takeLast(8), list.sources())
            deliver()
            assertSame(data, mini().history)
            // Twelve visible slots take turns on the eight streams. The last price stays.
            first = cards.size - 3
            assertEquals(series.takeLast(12), list.sources())
            render()
            assertSame(data, mini().history)
            // The overall preview limit still retires the last card.
            first = 0
            assertEquals(series.take(24), list.sources())
            render()
            assertNull(mini().history)
            deliver()
            assertNull(mini().history)
            first = cards.size - 2
            list.sources()
            deliver()
            assertSame(data, mini().history)
            list.pause()
            render()
            assertNull(mini().history)
        }
    }

    @Test fun labelsAndChangeUseTheHoursThePcActuallySent() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val file = "qa-hours-" + UUID.randomUUID()
        try {
            val store = MobileState(context, file)
            val item = Series(Instrument(Instrument.IBKR, "TEST"), Interval.FIVE)
            fun bar(at: Long, price: Double) = Candle(at, price, price, price, price, null)
            val history = History(item, listOf(bar(86300, 100.0), bar(86600, 105.0), bar(86900, 110.0)),
                86900, dayStart = 86400L)
            val answer = QuoteState(item, history, QuoteState.Status.STREAMING, hours = Hours.EXTENDED)
            runner.runOnMainSync {
                val host = Fixture(context)
                val tile = ChartTile(host, LayoutSlot.from(item), ChartOptions(), {}, {})
                val screen = ChartScreen(host, store, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }
                screen.bind(item)
                val daily = QuoteText().percent(10.0)
                val candle = QuoteText().percent(5.0 / 105.0 * 100)
                fun verify(state: QuoteState, hours: Hours) {
                    tile.update(state)
                    screen.render(state)
                    val labels = tile.root.descendants.filterIsInstance<TextView>().map { it.text.toString() }.toList()
                    val header = screen.root.descendants.filterIsInstance<TextView>().map { it.text.toString() }.toList()
                    assertTrue(labels.any { it.endsWith(host.label(hours)) })
                    for (words in listOf(labels, header)) {
                        assertTrue(words.contains(QuoteText().price(110.0)))
                        assertFalse(words.any { it.contains(candle) })
                        assertEquals(hours == Hours.REGULAR, words.any { it.contains(daily) })
                    }
                    assertTrue(screen.root.descendants.any {
                        it.contentDescription?.toString()?.endsWith(host.name(hours)) == true
                    })
                }
                verify(answer, Hours.EXTENDED)
                verify(answer.copy(status = QuoteState.Status.SAVED, hours = null), Hours.REGULAR)
                verify(answer, Hours.EXTENDED)
                screen.pause()
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }

    @Test fun thumbControlsAndPlotSurviveNarrowWideAndLargeType() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val file = "qa-controls-" + UUID.randomUUID()
        val store = MobileState(context, file)
        val series = Series(Instrument("YAHOO", "TEST"), Interval.FIVE, Hours.EXTENDED)
        val data = History(series, List(100) {
            val price = 100 + kotlin.math.sin(it * .4)
            Candle(it * 300L, price, price + .4, price - .4, price + if (it % 3 == 0) -.3 else .3, 10.0 + it % 6)
        }, 30000L)
        try {
            for ((w, h) in listOf(320 to 568, 360 to 720, 412 to 844, 840 to 390)) {
                for (lang in listOf("fr", "de", "ar")) runner.runOnMainSync {
                    val config = Configuration(context.resources.configuration).apply {
                        setLocale(Locale.forLanguageTag(lang))
                        screenWidthDp = w
                        screenHeightDp = h
                        fontScale = 1.5f
                    }
                    val host = Fixture(context.createConfigurationContext(config))
                    store.handPreference = if (lang == "de") HandPreference.LEFT else HandPreference.RIGHT
                    val screen = ChartScreen(host, store, {}, {}, {}, {}, {}, { emptyList() }, { _, _ -> }) { null }
                    screen.bind(series)
                    screen.render(QuoteState(series, data, QuoteState.Status.STREAMING))
                    val nav = if (host.useRail) 0 else host.d(if (w < 360) 48 else 52)
                    val width = host.d(w - host.screenClass.rail)
                    val height = host.d(h) - nav
                    val root = screen.root
                    root.layoutDirection = config.layoutDirection
                    fun exact(n: Int) = View.MeasureSpec.makeMeasureSpec(n, View.MeasureSpec.EXACTLY)
                    root.measure(exact(width), exact(height))
                    root.layout(0, 0, width, height)
                    checkControls(root, host.d(48))
                    assertTrue(screen.chart.height >= host.d(h) * if (w > h) .85 else .75)
                    if (InstrumentationRegistry.getArguments().getString("pictures") == "1") {
                        val picture = Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888)
                        root.draw(Canvas(picture))
                        File(context.cacheDir, "chart-$lang-$w.png").outputStream().use {
                            picture.compress(Bitmap.CompressFormat.PNG, 100, it)
                        }
                        picture.recycle()
                    }
                }
            }
        } finally {
            context.deleteSharedPreferences(file)
        }
    }
}
