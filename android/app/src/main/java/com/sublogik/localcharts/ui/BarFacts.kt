package com.sublogik.localcharts.ui

import android.content.Context
import android.view.View
import android.view.ViewGroup
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.Candle
import kotlin.math.max

/** Keep a number and its label together. In a short landscape layout show
 * whole fields in priority order. Symbol info always has the full candle. */
internal class BarFacts(context: Context) : ViewGroup(context) {
    private val fields = List(5) { context.label(size = 12, color = context.palette.muted).apply { setSingleLine() } }
    private val compact = context.compactHeight
    private val preferredGap = context.d(10)
    private val minimumGap = context.d(5)
    private var gap = preferredGap
    private val shown = BooleanArray(fields.size)
    private var multiline = false
    private var contentWidth = 0
    private var rowHeight = 0
    private val format = QuoteText()
    private val hideOrder = intArrayOf(4, 3, 0, 2, 1)

    init { fields.forEach { addView(it) } }

    fun update(bar: Candle, includeVolume: Boolean, decimals: Int?) {
        format.decimals = decimals
        val next = arrayOf(
            context.getString(R.string.price_open, format.price(bar.open)),
            context.getString(R.string.price_high, format.price(bar.high)),
            context.getString(R.string.price_low, format.price(bar.low)),
            context.getString(R.string.price_close, format.price(bar.close)),
            if (includeVolume && bar.volume != null) context.getString(R.string.format_volume, format.volume(bar.volume)) else ""
        )
        for (i in fields.indices) if (fields[i].text != next[i]) fields[i].text = next[i]
        requestLayout()
    }

    override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
        contentWidth = MeasureSpec.getSize(widthMeasureSpec)
        var textWidth = 0
        var count = 0
        rowHeight = 0
        for (i in fields.indices) {
            val field = fields[i]
            field.measure(MeasureSpec.UNSPECIFIED, MeasureSpec.UNSPECIFIED)
            rowHeight = max(rowHeight, field.measuredHeight)
            shown[i] = field.text.isNotEmpty()
            if (shown[i]) {
                textWidth += field.measuredWidth
                count++
            }
        }
        // Spend spare space on separation, but tighten it before wrapping a quote
        // or losing a field. Keep the requested text size and complete numbers.
        val spaces = (count - 1).coerceAtLeast(0)
        gap = if (spaces == 0) preferredGap else
            ((contentWidth - textWidth) / spaces).coerceIn(minimumGap, preferredGap)
        var widthNeeded = textWidth + gap * spaces
        val column1 = max(fields[0].measuredWidth, fields[2].measuredWidth)
        val column2 = max(fields[1].measuredWidth, fields[3].measuredWidth)
        multiline = !compact && widthNeeded > contentWidth && column1 + gap + column2 <= contentWidth
        if (multiline) {
            val available = contentWidth - column1 - column2 - 2 * gap
            if (fields[4].measuredWidth > available) shown[4] = false
        } else {
            for (i in hideOrder) {
                if (widthNeeded <= contentWidth) break
                if (!shown[i]) continue
                shown[i] = false
                widthNeeded -= gap + fields[i].measuredWidth
            }
        }
        setMeasuredDimension(contentWidth, if (multiline) rowHeight * 2 else rowHeight)
    }

    override fun onLayout(changed: Boolean, left: Int, top: Int, right: Int, bottom: Int) {
        var x = 0
        for (i in fields.indices) {
            val child = fields[i]
            if (!shown[i]) {
                child.layout(0, 0, 0, 0)
                child.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                continue
            }
            child.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
            var y = 0
            if (i == 4) {
                x = contentWidth - child.measuredWidth
                if (multiline) y = rowHeight / 2
            } else if (multiline) {
                x = if (i % 2 == 0) 0 else max(fields[0].measuredWidth, fields[2].measuredWidth) + gap
                if (i > 1) y = rowHeight
            }
            child.layout(x, y, x + child.measuredWidth, y + rowHeight)
            x += child.measuredWidth + gap
        }
    }
}
