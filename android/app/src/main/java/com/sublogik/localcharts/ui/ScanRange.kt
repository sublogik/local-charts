package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.view.HapticFeedbackConstants
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.widget.EditText
import androidx.core.graphics.ColorUtils
import kotlin.math.abs
import kotlin.math.max
import kotlin.math.min

/** The lower and upper text inputs are also the precise and accessible controls.
 * The strip only plots observed listings. It never synthesizes a distribution. */
internal class ScanRange(
    context: Context, private val numbers: ScanFilterText, private val lower: EditText,
    private val upper: EditText, private val samples: List<Double>, private val percent: Boolean
) : View(context) {
    private val colors = context.palette
    private val dp = context.dp
    private val ink = Paint(Paint.ANTI_ALIAS_FLAG)
    private val inset = 14f * dp
    private val length get() = (width - 2 * inset).coerceAtLeast(1f)
    private val baseline get() = height - 21f * dp
    private var scale = scaleFromFields()
    private var distribution: ScanDistribution? = null
    private val slop = ViewConfiguration.get(context).scaledTouchSlop
    private var active: EditText? = null
    private var original = ""
    private var downX = 0f
    private var downY = 0f
    private var dragging = false
    private var tappedTrack = false
    private var grabOffset = 0f
    private var overlap = false

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
        minimumHeight = context.d(if (samples.isEmpty()) 48 else 84)
        for (edit in listOf(lower, upper)) edit.changes {
            if (active == null) {
                val lo = number(lower)
                val hi = number(upper)
                if (lo == null && hi == null || lo != null && (lo < scale.low || lo > scale.high) ||
                    hi != null && (hi > scale.high || hi < scale.low)) {
                    scale = scaleFromFields()
                    histogram()
                }
            }
            distribution?.select(number(lower), number(upper))
            invalidate()
        }
    }

    private fun number(edit: EditText) = numbers.number(edit.text.toString())
    private fun scaleFromFields() = ScanScale(samples, percent, number(lower), number(upper))
    private fun x(edit: EditText): Float {
        val f = number(edit)?.let { scale.fraction(it) } ?: if (edit === lower) 0f else 1f
        return inset + length * f.coerceIn(0f, 1f)
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        setMeasuredDimension(MeasureSpec.getSize(widthMeasureSpec), resolveSize(minimumHeight, heightMeasureSpec))
    }

    override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) = histogram()

    private fun histogram() {
        if (samples.isEmpty()) return
        val count = min((length / (6 * dp)).toInt().coerceIn(8, 64), max(14, samples.size * 2))
        distribution = ScanDistribution(scale, samples, count).apply {
            select(number(lower), number(upper))
        }
    }

    private fun drawDistribution(canvas: Canvas, data: ScanDistribution) {
        val step = length / data.bins.size
        val gap = min(2 * dp, step * .26f)
        val floor = baseline - 5 * dp
        val unit = (floor - 5 * dp).coerceAtLeast(0f) / data.peak
        val radius = min(2.5f * dp, (step - gap) * .5f)
        for ((index, bin) in data.bins.withIndex()) {
            if (bin.total == 0) continue
            val center = inset + (index + .5f) * step
            fun bar(count: Int, color: Int) {
                ink.color = color
                canvas.drawRoundRect(center - (step - gap) / 2, floor - count * unit,
                    center + (step - gap) / 2, floor, radius, radius, ink)
            }
            if (bin.selected < bin.total) bar(bin.total, colors.edge)
            if (bin.selected == 0) continue
            val tint = when {
                percent && bin.sign < 0 -> colors.negative
                percent && bin.sign > 0 -> colors.positive
                else -> colors.muted
            }
            bar(bin.selected, ColorUtils.blendARGB(colors.floating, tint, .84f))
        }
    }

    override fun onDraw(canvas: Canvas) {
        val a = x(lower)
        val b = x(upper)
        val y = baseline
        distribution?.let { drawDistribution(canvas, it) }
        ink.strokeCap = Paint.Cap.ROUND
        ink.strokeWidth = 3f * dp
        ink.color = colors.edge
        canvas.drawLine(inset, y, width - inset, y, ink)
        if (a <= b) {
            ink.color = colors.text
            canvas.drawLine(a, y, b, y, ink)
        }
        fun thumb(at: Float, focused: Boolean) {
            val radius = (if (focused) 13f else 11f) * dp
            ink.color = if (colors.dark) colors.floating else colors.edge
            canvas.drawCircle(at, y, radius + (if (colors.dark) 1.5f else .65f) * dp, ink)
            ink.color = android.graphics.Color.WHITE
            canvas.drawCircle(at, y, radius, ink)
        }
        thumb(a, active === lower)
        thumb(b, active === upper)
    }

    private fun move(x: Float) {
        val field = active ?: return
        val p = ((x - grabOffset - inset) / length).coerceIn(0f, 1f)
        val amount = when {
            field === lower && p == 0f || field === upper && p == 1f -> null
            field === lower -> min(scale.value(p), number(upper) ?: scale.high)
            else -> max(scale.value(p), number(lower) ?: scale.low)
        }
        val text = numbers.display(amount)
        if (field.text.toString() == text) return
        if (amount == null || field.text.isEmpty()) performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
        field.setText(text)
        field.setSelection(text.length)
    }

    private fun finish(cancel: Boolean) {
        if (cancel && dragging) active?.setText(original)
        active = null
        dragging = false
        parent?.requestDisallowInterceptTouchEvent(false)
        invalidate()
    }

    @android.annotation.SuppressLint("ClickableViewAccessibility")
    override fun onTouchEvent(event: MotionEvent): Boolean {
        when (event.actionMasked) {
            MotionEvent.ACTION_DOWN -> {
                downX = event.x
                downY = event.y
                val left = x(lower)
                val right = x(upper)
                overlap = abs(left - right) < 12 * dp
                active = when {
                    left == right -> if (downX < left) lower else upper
                    abs(left - downX) < abs(right - downX) -> lower
                    else -> upper
                }
                original = active!!.text.toString()
                val distance = downX - x(active!!)
                tappedTrack = abs(distance) > 17 * dp
                grabOffset = if (tappedTrack) 0f else distance
                dragging = false
                invalidate()
            }
            MotionEvent.ACTION_MOVE -> {
                if (active == null) return true
                if (!dragging) {
                    val dx = event.x - downX
                    if (abs(event.y - downY) > max(slop.toFloat(), abs(dx))) {
                        finish(true)
                        return true
                    }
                    if (abs(dx) < slop) return true
                    if (overlap && !tappedTrack) {
                        active = if (dx < 0) lower else upper
                        original = active!!.text.toString()
                        grabOffset = downX - x(active!!)
                    }
                    dragging = true
                    parent?.requestDisallowInterceptTouchEvent(true)
                }
                move(event.x)
            }
            MotionEvent.ACTION_UP -> {
                if (dragging || tappedTrack) move(event.x)
                finish(false)
            }
            MotionEvent.ACTION_CANCEL, MotionEvent.ACTION_POINTER_DOWN -> finish(true)
        }
        return true
    }
}
