package com.sublogik.localcharts.ui

import android.os.SystemClock
import android.view.InputDevice
import android.view.MotionEvent
import android.view.ViewGroup
import android.view.inspector.WindowInspector
import android.widget.EditText
import android.widget.TextView
import androidx.core.view.descendants
import androidx.test.core.app.ActivityScenario
import androidx.test.filters.SdkSuppress
import androidx.test.platform.app.InstrumentationRegistry
import com.sublogik.localcharts.MainActivity
import com.sublogik.localcharts.OfflineApp
import com.sublogik.localcharts.R
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.util.Locale

@SdkSuppress(minSdkVersion = 29) // WindowInspector locates the real dialog without a test-only app hook.
class ScanRangeTest {
    @Test fun tappingLeftOfCoincidentHandlesOpensTheLowerBound() = exercise(drag = false)
    @Test fun aSecondFingerOnApplyCancelsTheDragWithoutSubmitting() = exercise(drag = true)

    private fun exercise(drag: Boolean) {
        val runner = InstrumentationRegistry.getInstrumentation()
        assumeTrue(runner.targetContext.applicationContext is OfflineApp)
        var submitted = false
        var rangeVisible = false
        ActivityScenario.launch(MainActivity::class.java).use { app ->
            app.onActivity { it.scanFilters(ScanFilter(50.0, 50.0), WatchScan()) { submitted = true } }
            runner.waitForIdleSync()
            app.onActivity { activity ->
                val sheet = WindowInspector.getGlobalWindowViews().filterIsInstance<ViewGroup>()
                    .single { it.descendants.any { v -> v is ScanRange } }
                val slider = sheet.descendants.filterIsInstance<ScanRange>().first()
                rangeVisible = slider.isShown && slider.width > 0 && slider.height > 0
                if (!rangeVisible) return@onActivity // Short windows only offer text fields.
                val inputs = sheet.descendants.filterIsInstance<EditText>().take(2).toList()
                val apply = sheet.descendants.filterIsInstance<TextView>()
                    .single { it.text == activity.getString(R.string.screener_apply) }
                val parser = ScanFilterText(activity.resources.configuration.locales[0] ?: Locale.getDefault())
                fun value(i: Int) = requireNotNull(parser.number(inputs[i].text.toString()))
                val p = IntArray(2).also(slider::getLocationInWindow)
                val q = IntArray(2).also(apply::getLocationInWindow)
                val start = SystemClock.uptimeMillis()
                fun send(action: Int, fraction: Float, two: Boolean = false) {
                    val count = if (two) 2 else 1
                    val index = if (two) 1 shl MotionEvent.ACTION_POINTER_INDEX_SHIFT else 0
                    val event = MotionEvent.obtain(start, SystemClock.uptimeMillis(), action or index, count,
                        Array(count) { i -> MotionEvent.PointerProperties().apply {
                            id = i
                            toolType = MotionEvent.TOOL_TYPE_FINGER
                        } },
                        Array(count) { i -> MotionEvent.PointerCoords().apply {
                            x = if (i == 0) p[0] + slider.width * fraction else q[0] + apply.width / 2f
                            y = if (i == 0) p[1] + slider.height / 2f else q[1] + apply.height / 2f
                            pressure = 1f
                        } }, 0, 0, 1f, 1f, 0, 0, InputDevice.SOURCE_TOUCHSCREEN, 0)
                    try { assertTrue(sheet.dispatchTouchEvent(event)) } finally { event.recycle() }
                }
                send(MotionEvent.ACTION_DOWN, if (drag) .5f else .2f)
                if (drag) {
                    send(MotionEvent.ACTION_MOVE, .2f)
                    assertTrue(value(0) < 50.0)
                    send(MotionEvent.ACTION_POINTER_DOWN, .2f, true)
                    send(MotionEvent.ACTION_POINTER_UP, .2f, true)
                }
                send(MotionEvent.ACTION_UP, .2f)
                if (drag) assertEquals(50.0, value(0), 0.0)
                else assertTrue(value(0) < 50.0)
                assertEquals(50.0, value(1), 0.0)
            }
            assumeTrue(rangeVisible)
            runner.waitForIdleSync()
            assertFalse(submitted)
        }
    }
}
