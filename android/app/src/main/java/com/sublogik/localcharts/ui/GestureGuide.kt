package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.view.View
import android.widget.LinearLayout
import androidx.core.view.isVisible
import com.sublogik.localcharts.R

/** The same inline reference in Settings and Chart settings, without leaving the current page. */
internal fun Context.gestureGuide(expanded: Boolean = false, reveal: (View) -> Unit = {}) = box(true).apply {
    val guide = this
    val help = box(true).apply { isVisible = false }
    val title = label(getString(R.string.gesture_guide), 15, strong = true).apply { pad(16, 8) }
    fun update() {
        title.setCompoundDrawablesRelativeWithIntrinsicBounds(0, 0,
            if (help.isVisible) R.drawable.lc_down else R.drawable.lc_forward, 0)
        title.compoundDrawableTintList = android.content.res.ColorStateList.valueOf(palette.muted)
        title.isSelected = help.isVisible
    }
    fun example(name: Int, body: Int, fingers: Int, vertical: Boolean = false, swipe: Boolean = false) {
        help.append(box().apply {
            setPaddingRelative(d(14), d(10), d(16), d(10))
            addView(MotionMark(context, fingers, vertical, swipe), LinearLayout.LayoutParams(d(48), d(44)))
            append(box(true).apply {
                setPaddingRelative(d(12), 0, 0, 0)
                append(label(getString(name), 15, strong = true))
                append(label(getString(body), 13, palette.muted).apply {
                    setPadding(0, d(4), 0, 0)
                    setLineSpacing(2 * dp, 1f)
                })
            }, 1f)
        })
    }
    fun populate() {
        if (help.childCount == 0) {
            example(R.string.gesture_dock, R.string.gesture_dock_help, 1, useRail, true)
            if (!useRail) help.append(description(getString(R.string.gesture_chart_dock_help)))
            example(R.string.gesture_symbols, R.string.gesture_symbols_help, 3, swipe = true)
            example(R.string.gesture_intervals, R.string.gesture_intervals_help, 3, true, true)
            help.append(description(getString(R.string.gesture_cancel)))
            help.line()
            example(R.string.gesture_focus, R.string.gesture_focus_help, 4)
            example(R.string.gesture_zoom, R.string.gesture_zoom_help, 1)
            example(R.string.gesture_candles, R.string.chart_help, 2)
            help.append(description(getString(R.string.gesture_system)))
        }
    }
    title.action {
        populate()
        help.isVisible = !help.isVisible
        guide.isSelected = help.isVisible
        update()
        if (help.isVisible) title.post { reveal(guide) }
    }
    if (expanded) {
        populate()
        help.isVisible = true
        guide.isSelected = true
    }
    update()
    append(title)
    append(help)
}

/** Each point represents a fingertip. The arrows indicate the allowed direction. */
private class MotionMark(context: Context, private val fingers: Int, private val vertical: Boolean,
                         private val swipe: Boolean) : View(context) {
    private val pen = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        color = context.palette.text
        strokeCap = Paint.Cap.ROUND
        strokeWidth = 1.5f
    }
    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    override fun onDraw(canvas: Canvas) {
        canvas.translate(width / 2f, height / 2f)
        canvas.scale(context.dp, context.dp)
        if (vertical) canvas.rotate(-90f)
        pen.style = Paint.Style.FILL
        for (i in 0 until fingers) {
            val gap = (i - (fingers - 1) / 2f) * 9
            canvas.drawCircle(if (swipe) 0f else gap, if (swipe) gap else 0f, 3f, pen)
        }
        if (swipe) {
            repeat(2) {
                canvas.drawLine(8f, 0f, 19f, 0f, pen)
                canvas.drawLine(15f, -4f, 19f, 0f, pen)
                canvas.drawLine(15f, 4f, 19f, 0f, pen)
                canvas.rotate(180f)
            }
        } else if (fingers == 1) {
            pen.style = Paint.Style.STROKE
            canvas.drawCircle(0f, 0f, 8f, pen)
            canvas.drawCircle(0f, 0f, 13f, pen)
        }
    }
}
