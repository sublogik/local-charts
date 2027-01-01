package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.view.Gravity
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.RadioButton
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.History
import com.sublogik.localcharts.model.Hours
import com.sublogik.localcharts.model.Interval
import com.sublogik.localcharts.model.Series
import com.sublogik.localcharts.model.TradingDay
import com.sublogik.localcharts.sync.IntervalChange
import com.sublogik.localcharts.sync.SyncedIntervals
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** Trading hours are dated. Neither an old cache entry nor a different symbol
 * can supply a ruler. Some providers offer a choice without supplying times. */
internal class SessionTimes private constructor(val day: TradingDay, val zone: ZoneId) {
    val start = day.pre ?: day.open
    val end = day.post ?: day.close
    val marks = listOfNotNull(day.pre, day.open, day.close, day.post)

    fun fraction(time: Long) = (time - start).toFloat() / (end - start)
    fun range(hours: Hours): Pair<Long, Long>? = when (hours) {
        Hours.REGULAR -> day.open to day.close
        Hours.EXTENDED -> day.pre?.let { start -> day.post?.let { end -> start to end } }
        else -> null
    }

    companion object {
        fun of(series: Series, snapshot: History?, now: Long): SessionTimes? {
            if (snapshot == null || snapshot.series != series || !series.supportsSession) return null
            val day = snapshot.tradingDay?.takeIf { now < it.open + TradingDay.DAY && it.status(now) != null } ?: return null
            val zone = runCatching { ZoneId.of(snapshot.zone) }.getOrNull() ?: return null
            return SessionTimes(day, zone)
        }
    }
}

@android.annotation.SuppressLint("ViewConstructor") // Only created for a dated exchange session.
private class SessionRuler(context: Context, private val times: SessionTimes, clock: DateTimeFormatter) : View(context) {
    private val colors = context.palette
    private val dp = context.dp
    private val pen = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        typeface = context.inter()
        textSize = android.util.TypedValue.applyDimension(android.util.TypedValue.COMPLEX_UNIT_SP,
            11f, resources.displayMetrics)
        fontFeatureSettings = "tnum"
        strokeCap = Paint.Cap.ROUND
    }
    private val labels = times.marks.map { clock.format(Instant.ofEpochSecond(it)) }
    private val widths = labels.map(pen::measureText)
    private val refresh = Runnable { invalidate() }

    init { importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO }

    override fun onDetachedFromWindow() {
        removeCallbacks(refresh)
        super.onDetachedFromWindow()
    }

    override fun onDraw(canvas: Canvas) {
        val gutter = 7 * dp
        fun x(time: Long) = gutter + times.fraction(time) * (width - 2 * gutter)
        val day = times.day
        pen.strokeWidth = dp * 4
        pen.color = colors.edge
        canvas.drawLine(gutter, 10 * dp, width - gutter, 10 * dp, pen)
        pen.color = colors.text
        canvas.drawLine(x(day.open), 10 * dp, x(day.close), 10 * dp, pen)
        pen.strokeWidth = dp.coerceAtLeast(1f)
        var tick = times.start
        while (tick <= times.end) {
            pen.color = if (tick in day.open..day.close) colors.muted else colors.edge
            val bottom = if ((tick - times.start) % 3600L == 0L) 25 else 21
            canvas.drawLine(x(tick), 15 * dp, x(tick), bottom * dp, pen)
            tick += 1800
        }
        var right = 0f
        for ((i, at) in times.marks.withIndex()) {
            val w = widths[i]
            val left = (x(at) - w / 2).coerceIn(0f, (width - w).coerceAtLeast(0f))
            if (left < right || i != labels.lastIndex && left + w + 4 * dp > width - widths.last()) continue
            pen.color = if (at == day.open || at == day.close) colors.text else colors.muted
            canvas.drawText(labels[i], left, 29 * dp - pen.ascent(), pen)
            right = left + w + 4 * dp
        }
        val now = System.currentTimeMillis() / 1000
        if (now in times.start..times.end) {
            pen.color = colors.success
            canvas.drawLine(x(now), 2 * dp, x(now), 27 * dp, pen)
            canvas.drawCircle(x(now), 10 * dp, 4 * dp, pen)
        }
        removeCallbacks(refresh)
        if (now <= times.end) postDelayed(refresh, 60_000 - System.currentTimeMillis() % 60_000)
    }
}

internal fun Activity.intervalSheet(
    store: MobileState, series: Series, shown: Hours, snapshot: History?,
    synced: () -> SyncedIntervals? = { null },
    editSynced: ((IntervalChange, () -> Unit) -> Unit)? = null,
    onRefresh: ((() -> Unit)?) -> Unit = {},
    choose: (Series) -> Unit
) {
    val withHours = series.supportsSession
    val sheet = BottomSheet(this, getString(if (withHours) R.string.interval_session else R.string.interval),
        fraction = .9f, fitContent = true)
    sheet.onClose { onRefresh(null) }
    val body = sheet.body
    val scale = resources.configuration.fontScale.coerceAtLeast(1f)
    val width = minOf(520, resources.configuration.screenWidthDp)
    body.setPaddingRelative(d(18), 0, d(18), d(16))
    body.append(intervalChoices(store, series, width - 36, synced, editSynced, onRefresh) { interval ->
        sheet.close()
        if (interval != series.interval) choose(series.copy(interval = interval))
    })

    if (withHours) {
        val times = SessionTimes.of(series, snapshot, System.currentTimeMillis() / 1000)
        val clock = times?.let { DateTimeFormatter.ofPattern("HH:mm", resources.configuration.locales[0]).withZone(it.zone) }
        body.append(box().apply {
            setPaddingRelative(d(4), d(16), d(4), d(8))
            append(label(getString(R.string.session), 16, strong = true), 1f)
            val location = times?.let {
                val names = android.icu.text.TimeZoneNames.getInstance(resources.configuration.locales[0])
                val city = names.getExemplarLocationName(it.zone.id)
                val short = names.getDisplayName(it.zone.id, android.icu.text.TimeZoneNames.NameType.SHORT_GENERIC,
                    it.day.open * 1000)
                listOfNotNull(city, short).distinct().joinToString(" · ").ifEmpty { it.zone.id }
            }
            if (location != null) append(label(location, 12, palette.muted).apply {
                maxWidth = d((width - 44) / 2)
                gravity = Gravity.END
            })
        })
        if (times != null && clock != null) {
            body.addView(SessionRuler(this, times, clock), LinearLayout.LayoutParams(-1, d((39 + 18 * scale).toInt())))
        }
        for (hours in series.choices) {
            val selected = hours == shown
            val range = times?.range(hours)?.let { (start, end) ->
                val first = clock!!.format(Instant.ofEpochSecond(start))
                val last = clock.format(Instant.ofEpochSecond(end))
                "$first – $last"
            }
            val row = box().apply {
                minimumHeight = d(54)
                pad(11, 5)
                addView(ImageView(context).apply {
                    setImageResource(if (hours == Hours.REGULAR) R.drawable.lc_sun else R.drawable.lc_moon)
                    imageTintList = ColorStateList.valueOf(palette.text)
                }, LinearLayout.LayoutParams(d(20), d(20)))
                val inline = scale <= 1.18f && width >= 360
                append(box(!inline).apply {
                    pad(10)
                    append(label(name(hours), 15), if (inline) 1f else 0f)
                    if (range != null) append(label(range, 13, palette.muted))
                }, 1f)
                append(RadioButton(context).apply {
                    buttonTintList = ColorStateList.valueOf(if (selected) palette.text else palette.muted)
                    isChecked = selected
                    isClickable = false
                    isFocusable = false
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                })
                isSelected = selected
                action {
                    sheet.close()
                    if (!selected) choose(series.copy(hours = hours))
                }
            }
            body.append(row)
            body.line()
        }
    }

    sheet.show()
}
