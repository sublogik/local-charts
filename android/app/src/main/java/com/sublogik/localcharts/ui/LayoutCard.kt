package com.sublogik.localcharts.ui

import android.content.Context
import android.graphics.Canvas
import android.graphics.Path
import android.graphics.Typeface
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.text.style.StyleSpan
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.core.view.isVisible
import androidx.core.graphics.withClip
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.model.ChartLayout
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.LayoutSlot
import com.sublogik.localcharts.model.Series

/** A window into the saved slots, not a copy of the layout. Keep the full title and
 * slot count accessible, even if only four plots can fit in the card. */
@android.annotation.SuppressLint("ViewConstructor") // Adapter creates cards with their chart preferences and actions.
internal class LayoutCard(
    host: Context, private val options: ChartOptions,
    open: (ChartLayout) -> Unit, menu: (ChartLayout) -> Unit
) : FrameLayout(host) {
    private val card = object : LinearLayout(host) {
        private val corners = Path()

        init { orientation = VERTICAL }

        override fun onSizeChanged(w: Int, h: Int, oldw: Int, oldh: Int) {
            val radius = 16 * host.dp
            corners.rewind()
            corners.addRoundRect(1f, 1f, w - 1f, h - 1f, radius, radius, Path.Direction.CW)
        }

        // Software canvases do not support clipToOutline.
        override fun dispatchDraw(canvas: Canvas) {
            if (canvas.isHardwareAccelerated) return super.dispatchDraw(canvas)
            canvas.withClip(corners) { super.dispatchDraw(canvas) }
        }
    }
    private val title = host.label(size = 16).single()
    private val plots = host.box()
    private val cells = mutableListOf<Cell>()
    private lateinit var layout: ChartLayout
    private var shape = emptyList<Int>()

    init {
        with(host) {
            card.clipToOutline = true
            card.append(box().apply {
                title.setPaddingRelative(d(14), 0, 0, 0)
                append(title, 1f)
                append(icon(R.drawable.lc_options, getString(R.string.layout_menu)) { menu(layout) })
            })
            card.line()
            card.append(plots)
            card.action { open(layout) }
            card.background = plate(palette.panel, 16)
            plots.setBackgroundColor(palette.line)
            plots.setOnClickListener { open(layout) }
            plots.isFocusable = false
            plots.importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
            addView(lift(card).apply { setPadding(d(4), 0, d(4), 0) })
        }
    }

    private inner class Cell : LinearLayout(context) {
        private val label = context.label(size = 11, color = context.palette.muted).single()
        private val plot = MiniChart(context, options)
        private val note = context.label(size = 11, color = context.palette.muted).apply {
            gravity = Gravity.CENTER
            maxLines = 3
            ellipsize = android.text.TextUtils.TruncateAt.END
        }
        lateinit var slot: LayoutSlot
        private var loaded: QuoteState? = null

        init {
            orientation = VERTICAL
            setBackgroundColor(context.palette.base)
            append(label.apply { pad(8, 4) })
            append(plot, 1f)
            append(note, 1f)
        }

        fun show(next: LayoutSlot, quote: QuoteState?) {
            if (::slot.isInitialized && slot == next && loaded === quote) return
            slot = next
            loaded = quote
            val own = quote?.takeIf { it.series.key == next.series?.key }
            val dated = own?.datedHistory()
            val history = own?.previewHistory() ?: dated
            label.text = context.getString(R.string.format_details, slot.instrument.ticker,
                if (dated == null) slot.period else context.summary(own))
            plot.history = history
            plot.isVisible = history != null
            note.isVisible = history == null
            if (history == null) note.text = when {
                !slot.instrument.charted -> context.getString(R.string.symbol_unavailable)
                slot.interval?.offered(slot.instrument) != true -> context.getString(R.string.layout_pick_time)
                next.series == null -> context.getString(R.string.layout_pick_hours)
                quote == null -> feedLabel(slot.instrument.feed)
                else -> context.summary(quote)
            }
        }
    }

    fun bind(value: ChartLayout, quote: (Series?) -> QuoteState?) = with(context) {
        layout = value
        val count = value.slots.size
        title.text = SpannableStringBuilder(value.title).apply {
            val flag = Spanned.SPAN_EXCLUSIVE_EXCLUSIVE
            setSpan(StyleSpan(Typeface.BOLD), 0, length, flag)
            val start = length
            append(" ").append(resources.getQuantityString(R.plurals.chart_total, count, count))
            setSpan(RelativeSizeSpan(.8f), start, length, flag)
            setSpan(ForegroundColorSpan(palette.muted), start, length, flag)
        }
        val slots = value.slots.take(PREVIEW)
        // A single symbol in several intervals reads well as a large and two small plots.
        val narrow = (resources.configuration.screenWidthDp - screenClass.rail) / resources.configuration.fontScale < 330
        val next = when {
            slots.size == 4 -> listOf(2, 2)
            slots.size == 3 && (narrow || slots.distinctBy { it.instrument }.size == 1) -> listOf(2, 1)
            else -> List(slots.size) { 1 }
        }
        if (shape != next) {
            plots.removeAllViews()
            shape = next
            cells.clear()
            val height = d(if (2 in shape) 158 else 116)
            for ((i, n) in shape.withIndex()) {
                val stack = box(true)
                repeat(n) { r ->
                    val cell = Cell()
                    cells.add(cell)
                    stack.addView(cell, LinearLayout.LayoutParams(-1, 0, 1f).apply { topMargin = r })
                }
                plots.addView(stack, LinearLayout.LayoutParams(0, height, 1f).apply { marginStart = if (i == 0) 0 else 1 })
            }
        }
        for ((i, slot) in slots.withIndex()) cells[i].show(slot, quote(slot.series))
        card.contentDescription = listOf(title.text, slots.joinToString(", ") {
            it.instrument.ticker + " " + it.period
        }).joinToString(", ")
    }

    fun data(quote: QuoteState) {
        for (cell in cells) if (cell.slot.series?.key == quote.series.key) cell.show(cell.slot, quote)
    }

    companion object { const val PREVIEW = 4 }
}
