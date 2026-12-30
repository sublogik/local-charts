package com.sublogik.localcharts.ui

import android.animation.ValueAnimator
import android.view.View
import androidx.core.animation.doOnEnd
import kotlin.math.abs

/** Translate the actual pages together. Only a completed swipe changes Back, selection and feeds. */
internal class ChartPageSlide(
    private val chart: View,
    private val dock: View,
    private val mount: (Page) -> View,
    private val select: (Page) -> Unit
) {
    private var other: View? = null
    private var otherAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    private var chartAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_AUTO
    private var destination: Page? = null
    private var committed = false
    private var shift = 0f
    private var settle: ValueAnimator? = null

    fun drag(distance: Float) {
        if (chart.width <= 0 || settle != null) return
        val page = if (distance < 0) Page.WATCHLIST else Page.HOME
        if (distance == 0f) {
            finish()
            return
        }
        if (destination != page) {
            finish()
            chart.animate().cancel()
            chartAccessibility = chart.importantForAccessibility
            destination = page
            other = mount(page).also {
                it.animate().cancel()
                otherAccessibility = it.importantForAccessibility
                it.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
                it.visibility = View.VISIBLE
            }
        }
        val width = chart.width.toFloat()
        translate(distance.coerceIn(-width, width))
    }

    private fun translate(offset: Float) {
        shift = offset
        chart.translationX = offset
        val neighbour = if (destination == Page.HOME) offset - chart.width else offset + chart.width
        other?.translationX = neighbour
        if (committed) dock.translationX = neighbour
    }

    fun commit(page: Page) {
        if (destination != page) {
            finish()
            select(page)
            return
        }
        committed = true
        select(page)
        // The old page remains visible only as the trailing edge of the slide.
        chart.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO_HIDE_DESCENDANTS
        chart.visibility = View.VISIBLE
        other?.importantForAccessibility = otherAccessibility
        animateTo(if (page == Page.HOME) chart.width.toFloat() else -chart.width.toFloat())
    }

    fun cancel() {
        if (other != null && !committed) animateTo(0f)
    }

    private fun animateTo(end: Float) {
        if (!ValueAnimator.areAnimatorsEnabled() || shift == end || chart.width == 0) return finish()
        translate(shift)
        val animation = ValueAnimator.ofFloat(shift, end)
        settle = animation
        animation.duration = (105 + 115 * abs(end - shift) / chart.width).toLong()
        animation.interpolator = navigationEase
        animation.addUpdateListener { translate(it.animatedValue as Float) }
        animation.doOnEnd { if (settle === animation) finish() }
        animation.start()
    }

    /** Synchronously settle before the next hit test, page change or activity stop. */
    fun finish() {
        val preview = other ?: return
        val running = settle
        settle = null
        running?.cancel()
        chart.translationX = 0f
        preview.translationX = 0f
        dock.translationX = 0f
        chart.importantForAccessibility = chartAccessibility
        preview.importantForAccessibility = otherAccessibility
        if (committed) chart.visibility = View.GONE else preview.visibility = View.GONE
        destination = null
        other = null
        committed = false
        shift = 0f
    }
}
