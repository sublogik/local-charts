package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.Application
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.os.Bundle
import android.os.Debug
import android.view.View
import android.widget.ListView
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.Instrument
import org.junit.Assert.assertTrue
import org.junit.Test
import java.util.UUID

/** Same offline workload on the old and new lists. Report timings, don't assert wall time. */
class ListScrollTest {
    private class Fixture(context: Context) : Activity() {
        override fun getSystemService(name: String) = baseContext.getSystemService(name)

        init {
            attachBaseContext(context)
        }
    }

    @Test fun scrollingRecyclesRowsAndOpensTheItemNowInView() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val context = runner.targetContext
        val name = "qa-scroll-" + UUID.randomUUID()
        val items = List(5000) { Instrument("YAHOO", "S$it") }
        try {
            val store = MobileState(context, name)
            store.favorites = items
            runner.runOnMainSync {
                val host = Fixture(context)
                val pc = PcCharts(context.applicationContext as Application)
                val picture = Bitmap.createBitmap(host.d(390), host.d(740), Bitmap.Config.ARGB_8888)
                val canvas = Canvas(picture)
                try {
                    var picked: Instrument? = null
                    val root = WatchlistView(host, store, pc, {}) { picked = it }.root
                    val list = root.findViewById<ListView>(R.id.watchlist_scroll)
                    fun exact(px: Int) = View.MeasureSpec.makeMeasureSpec(px, View.MeasureSpec.EXACTLY)
                    root.measure(exact(picture.width), exact(picture.height))
                    root.layout(0, 0, picture.width, picture.height)
                    val rows = mutableSetOf<View>()
                    val samples = LongArray(100)
                    for (i in -20 until samples.size) {
                        val start = Debug.threadCpuTimeNanos()
                        list.scrollListBy(host.d(32))
                        root.draw(canvas)
                        if (i >= 0) samples[i] = (Debug.threadCpuTimeNanos() - start) / 1000
                        rows.add(list.getChildAt(0))
                    }
                    val index = list.firstVisiblePosition
                    assertTrue(index > rows.size)
                    list.performItemClick(list.getChildAt(0), index, index.toLong())
                    assertTrue(picked == items[index])
                    samples.sort()
                    runner.sendStatus(2, Bundle().apply {
                        putLong("scrollMedianUs", samples[50])
                        putLong("scrollP95Us", samples[95])
                        putLong("scrollPssKiB", Debug.getPss())
                    })
                } finally {
                    picture.recycle()
                    pc.close()
                }
            }
        } finally {
            context.deleteSharedPreferences(name)
        }
    }
}
