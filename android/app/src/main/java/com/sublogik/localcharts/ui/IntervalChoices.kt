package com.sublogik.localcharts.ui

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.drawable.LayerDrawable
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.sync.IntervalChange
import com.sublogik.localcharts.sync.SyncedIntervals

/** One list for choosing a timeframe and editing the thumb scrubber's favorites.
 * Keep each interval in place when switching modes, including keyboard focus. */
internal fun Context.intervalChoices(
    store: MobileState, series: Series, widthDp: Int,
    synced: () -> SyncedIntervals? = { null },
    editSynced: ((IntervalChange, () -> Unit) -> Unit)? = null,
    onRefresh: ((() -> Unit)?) -> Unit = {},
    choose: (Interval) -> Unit
): View {
    val options = Interval.of(series.instrument)
    val content = box(true)
    val controls = linkedMapOf<Interval, TextView>()
    var editing = false
    var saving = false
    val edit = label(size = 14, strong = true).apply {
        gravity = Gravity.CENTER
        compoundDrawablePadding = d(6)
        compoundDrawableTintList = ColorStateList.valueOf(palette.text)
    }

    fun update() {
        val remote = synced()
        val useSynced = remote != null && editSynced != null
        val favorites = if (useSynced) remote.favorites else store.favoriteIntervals
        val visible = favorites.count { it in options }
        edit.text = getString(if (editing) R.string.done else R.string.sync_favorites)
        edit.setCompoundDrawablesRelativeWithIntrinsicBounds(
            if (editing) R.drawable.lc_check else R.drawable.lc_star, 0, 0, 0)
        edit.contentDescription = if (editing) edit.text else getString(R.string.all_intervals)
        for ((interval, cell) in controls) {
            val on = if (editing) interval in favorites else interval == series.interval
            cell.isSelected = on
            cell.isEnabled = !editing || if (useSynced) !saving else (if (on) visible > 1 else favorites.size < 8)
            cell.alpha = if (cell.isEnabled || (useSynced && saving)) 1f else .55f
            cell.setTextColor(if (on) palette.text else palette.muted)
            val star = when {
                !editing -> 0
                on -> R.drawable.lc_star_on
                else -> R.drawable.lc_star
            }
            cell.setCompoundDrawablesWithIntrinsicBounds(0, star, 0, 0)
            cell.compoundDrawableTintList = ColorStateList.valueOf(if (on) palette.text else palette.muted)
            cell.foreground = if (on && !editing) {
                LayerDrawable(arrayOf(surface(palette.text, 2))).apply {
                    setLayerSize(0, cell.paint.measureText(cell.text.toString()).toInt() + d(10), d(3))
                    setLayerGravity(0, Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM)
                }
            } else null
        }
    }
    edit.action {
        editing = !editing
        update()
    }

    fun group(title: Int, values: List<Interval>, first: Boolean) {
        if (values.isEmpty()) return
        content.append(box().apply {
            minimumHeight = d(if (first) 48 else 38)
            val heading = label(getString(title), 13, palette.muted, strong = true)
            androidx.core.view.ViewCompat.setAccessibilityHeading(heading, true)
            append(heading, 1f)
            if (first) append(edit)
        })
        val cells = values.map { interval ->
            label(interval.label, 16, strong = true).apply {
                gravity = Gravity.CENTER
                compoundDrawablePadding = d(3)
                pad(0, 6)
                action {
                    if (editing) {
                        val remote = synced()
                        if (remote != null && editSynced != null) {
                            if (saving) return@action
                            saving = true
                            update()
                            editSynced(IntervalChange(remote, interval, interval !in remote.favorites)) {
                                saving = false
                                update()
                            }
                        } else {
                            val current = store.favoriteIntervals
                            store.favoriteIntervals = if (interval in current) current - interval else current + interval
                            update()
                        }
                    } else choose(interval)
                }
                controls[interval] = this
            }
        }
        val needed = cells.maxOf { it.paint.measureText(it.text.toString()) } + d(10)
        val across = (d(widthDp) / maxOf(d(48).toFloat(), needed)).toInt().coerceAtLeast(1)
        // Balance the last row instead of leaving one choice alone at the far edge.
        val lines = (cells.size + across - 1) / across
        val columns = (cells.size + lines - 1) / lines
        for (row in cells.chunked(columns)) {
            content.append(box().apply {
                for (cell in row) append(cell, 1f)
                repeat(columns - row.size) { append(View(context), 1f) }
            })
            content.line()
        }
    }
    val (minutes, longer) = options.partition { it.seconds < 3600 }
    group(R.string.interval_minutes, minutes, true)
    group(R.string.interval_longer, longer, false)
    update()
    onRefresh(::update)
    return content
}
