package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import com.sublogik.localcharts.R
import kotlin.math.abs

/** Tap or swipe up to reveal the dock. Horizontal swipes belong to the entire toolbar. */
internal class ChartDockHandle(host: Context, private val navigate: (Page) -> Unit) : View(host) {
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply { strokeCap = Paint.Cap.ROUND }
    private val slop = ViewConfiguration.get(host).scaledTouchSlop
    private var startX = 0f
    private var startY = 0f
    private var tracking = false

    init {
        action(host.getString(R.string.show_dock)) { navigate(Page.CHART) }
    }

    override fun getAccessibilityClassName(): CharSequence = android.widget.Button::class.java.name

    override fun onDraw(canvas: Canvas) {
        canvas.save()
        val unit = context.dp
        canvas.translate(width / 2f, height / 2f)
        canvas.scale(unit, unit)
        ink.color = context.palette.text
        ink.strokeWidth = 1.7f
        canvas.drawLine(-5f, -2f, 0f, -6f, ink)
        canvas.drawLine(0f, -6f, 5f, -2f, ink)
        ink.strokeWidth = 3.4f
        canvas.drawLine(-5.5f, 5f, -.5f, 5f, ink)
        ink.color = context.palette.muted
        canvas.drawPoint(-11f, 5f, ink)
        canvas.drawPoint(5f, 5f, ink)
        canvas.drawPoint(11f, 5f, ink)
        canvas.restore()
    }

    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                tracking = true
                startX = event.x
                startY = event.y
                isPressed = true
            }
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> {
                tracking = false
                isPressed = false
            }
            MotionEvent.ACTION_MOVE, MotionEvent.ACTION_UP -> if (tracking) {
                val dx = event.x - startX
                val dy = event.y - startY
                if (abs(dx) > slop || abs(dy) > slop) isPressed = false
                if (event.actionMasked == MotionEvent.ACTION_UP) {
                    tracking = false
                    val tap = isPressed
                    isPressed = false
                    if (tap || (-dy >= context.d(24) && -dy > abs(dx) * 1.35f)) performClick()
                }
            }
        }
        return true
    }
}
