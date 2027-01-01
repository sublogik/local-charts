package com.sublogik.localcharts.calendar

import android.animation.ValueAnimator
import android.app.Activity
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.drawable.RippleDrawable
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.text.format.DateFormat
import android.view.Gravity
import android.view.View
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.ui.*
import java.time.Instant
import java.time.LocalDate
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Date
import java.util.Locale

/**
 * Adaptive Economic Calendar screen (flat monochrome, Dark / Light / Outdoor parity, zero blue).
 * - Phone Portrait & Landscape: full-screen week calendar with smooth slide-in [BlsBreakdownView].
 * - Tablet / Unfolded (>= 720dp content width): side-by-side split with Calendar on the left and
 *   [BlsBreakdownView] on the right.
 */
internal class CalendarScreen(
    private val host: Activity,
    private val session: CalendarSession,
    private val isOnline: () -> Boolean
) {
    private val mainHandler = Handler(Looper.getMainLooper())
    private val autoRefresh = Runnable {
        if (visible && isOnline()) {
            session.requestWeek(session.selectedMonday, force = false, online = true)
            session.selectedReport?.let { session.requestBls(it, force = false, online = true) }
        }
    }

    private val isSplit: Boolean = run {
        val cfg = host.resources.configuration
        val contentDp = cfg.screenWidthDp - host.screenClass.rail
        contentDp >= 720
    }

    private var visible = false
    private var activeFilterSheet: BottomSheet? = null

    private val weekRangeLabel = host.label(size = 13, color = host.palette.muted, strong = true).apply {
        gravity = Gravity.CENTER
    }
    private val statusStrip = host.label(size = 12, color = host.palette.muted).apply {
        pad(16, 4)
        isVisible = false
    }
    private val chipStrip = host.box()
    private val listBody = host.box(true)
    private val listScroll: ScrollView = host.scroll(listBody).apply {
        isVerticalScrollBarEnabled = false
    }
    private val refreshButton = host.icon(R.drawable.lc_refresh, host.getString(R.string.calendar_refresh)) {
        session.requestWeek(session.selectedMonday, force = true, online = isOnline())
    }

    private val breakdownView = BlsBreakdownView(
        host = host,
        onSelectReport = { report -> openBreakdown(report, animate = false) },
        onRefresh = { report -> session.requestBls(report, force = true, online = isOnline()) },
        onBack = { closeBreakdown() },
        isOnline = isOnline
    ).apply {
        setBackVisible(!isSplit)
    }

    private val listPane: LinearLayout = host.box(true).apply {
        setBackgroundColor(host.palette.base)
        // Header bar
        append(host.box().apply {
            setPaddingRelative(0, 0, host.d(6), 0)
            append(host.pageTitle(host.getString(R.string.calendar_title)).fit(18, 26), 1f)
            append(refreshButton)
            append(host.icon(R.drawable.lc_filter, host.getString(R.string.calendar_filters)) {
                showFilterSheet()
            })
        })
        // Week pager: Prev | This Week | Next
        append(buildWeekPager())
        // Quick filter chips
        append(HorizontalScrollView(host).apply {
            isHorizontalScrollBarEnabled = false
            setPadding(host.d(12), host.d(4), host.d(12), host.d(6))
            clipToPadding = false
            addView(chipStrip)
        })
        append(statusStrip)
        line()
        append(listScroll, weight = 1f)
    }

    val root: View = if (isSplit) {
        host.box(vertical = false).apply {
            setBackgroundColor(host.palette.base)
            append(listPane, weight = 1.15f, fill = true)
            addView(
                View(host).apply { setBackgroundColor(host.palette.line) },
                LinearLayout.LayoutParams(1, -1)
            )
            append(breakdownView.root, weight = 1f, fill = true)
        }
    } else {
        FrameLayout(host).apply {
            setBackgroundColor(host.palette.base)
            addView(listPane, FrameLayout.LayoutParams(-1, -1))
            addView(breakdownView.root.apply { isVisible = false }, FrameLayout.LayoutParams(-1, -1))
        }
    }

    private val onSessionChanged: () -> Unit = {
        if (visible) render()
    }

    private fun platedRipple(face: android.graphics.drawable.Drawable, radiusDp: Int): RippleDrawable =
        RippleDrawable(ColorStateList.valueOf(host.palette.ripple), face, host.surface(-1, radiusDp))

    private fun buildWeekPager(): View {
        val p = host.palette
        return host.box().apply {
            pad(12, 4)
            val prev = host.box().apply {
                gravity = Gravity.CENTER
                pad(10, 6)
                append(ImageView(host).apply {
                    setImageResource(R.drawable.lc_prev)
                    setColorFilter(p.text)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                })
                append(host.label(host.getString(R.string.calendar_prev_week), 13, p.text, true).apply {
                    setPaddingRelative(host.d(2), 0, host.d(4), 0)
                })
                action(host.getString(R.string.calendar_prev_week)) {
                    selectWeek(session.selectedMonday - 7L)
                }
                background = platedRipple(host.plate(p.panel, 10, p.line), 10)
            }
            val center = host.box(true).apply {
                gravity = Gravity.CENTER
                pad(8, 4)
                append(host.label(host.getString(R.string.calendar_this_week), 13, p.text, true).apply {
                    gravity = Gravity.CENTER
                })
                append(weekRangeLabel.apply { setPadding(0, host.d(2), 0, 0) })
                action(host.getString(R.string.calendar_this_week)) {
                    selectWeek(session.currentWeekMonday())
                }
            }
            val next = host.box().apply {
                gravity = Gravity.CENTER
                pad(10, 6)
                append(host.label(host.getString(R.string.calendar_next_week), 13, p.text, true).apply {
                    setPaddingRelative(host.d(4), 0, host.d(2), 0)
                })
                append(ImageView(host).apply {
                    setImageResource(R.drawable.lc_forward)
                    setColorFilter(p.text)
                    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                })
                action(host.getString(R.string.calendar_next_week)) {
                    selectWeek(session.selectedMonday + 7L)
                }
                background = platedRipple(host.plate(p.panel, 10, p.line), 10)
            }
            append(prev)
            append(center, weight = 1f)
            append(next)
        }
    }

    private fun selectWeek(monday: Long) {
        session.selectedMonday = monday
        listScroll.scrollTo(0, 0)
        session.requestWeek(monday, force = false, online = isOnline())
        render()
    }

    fun onVisible(online: Boolean) {
        visible = true
        session.attach(onSessionChanged)
        session.requestWeek(session.selectedMonday, force = false, online = online)
        session.selectedReport?.let { session.requestBls(it, force = false, online = online) }
        render()
    }

    fun pause() {
        visible = false
        mainHandler.removeCallbacks(autoRefresh)
        session.detach(onSessionChanged)
        activeFilterSheet?.close()
        activeFilterSheet = null
    }

    /** Handles system back press: returns true if a phone slide-in breakdown was closed. */
    fun back(): Boolean {
        if (activeFilterSheet != null) {
            activeFilterSheet?.close()
            activeFilterSheet = null
            return true
        }
        if (!isSplit && session.selectedReport != null) {
            closeBreakdown()
            return true
        }
        return false
    }

    fun save(out: Bundle) {
        out.putLong("calendarMonday", session.selectedMonday)
        out.putString("calendarBlsReport", session.selectedReport?.name)
        out.putInt("calendarScrollY", listScroll.scrollY)
    }

    fun restore(saved: Bundle?) {
        if (saved == null) return
        if (saved.containsKey("calendarMonday")) {
            session.selectedMonday = saved.getLong("calendarMonday", session.selectedMonday)
        }
        if (saved.containsKey("calendarBlsReport")) {
            session.selectedReport = BlsReport.fromNameOrNull(saved.getString("calendarBlsReport"))
        }
        val scrollY = saved.getInt("calendarScrollY", 0)
        if (scrollY > 0) listScroll.post { listScroll.scrollTo(0, scrollY) }
    }

    private fun openBreakdown(report: BlsReport, animate: Boolean) {
        val wasClosed = session.selectedReport == null
        session.selectedReport = report
        session.requestBls(report, force = false, online = isOnline())
        if (!isSplit) {
            breakdownView.root.isVisible = true
            listPane.isVisible = false
            if (animate && wasClosed && ValueAnimator.areAnimatorsEnabled() && root.width > 0) {
                val rtl = root.layoutDirection == View.LAYOUT_DIRECTION_RTL
                breakdownView.root.translationX = (if (rtl) -1 else 1) * root.width * 0.14f
                breakdownView.root.alpha = 0.7f
                breakdownView.root.animate()
                    .translationX(0f)
                    .alpha(1f)
                    .setDuration(180)
                    .setInterpolator(navigationEase)
                    .start()
            } else {
                breakdownView.root.translationX = 0f
                breakdownView.root.alpha = 1f
            }
        }
        render()
    }

    private fun closeBreakdown() {
        session.selectedReport = null
        if (!isSplit) {
            breakdownView.root.animate().cancel()
            breakdownView.root.translationX = 0f
            breakdownView.root.alpha = 1f
            breakdownView.root.isVisible = false
            listPane.isVisible = true
        }
        render()
    }

    private fun render() {
        val nowMs = System.currentTimeMillis()
        val monday = session.selectedMonday
        val week = session.weekSnapshot(monday)
        val filter = session.filter

        weekRangeLabel.text = formatWeekRange(monday)
        refreshButton.isEnabled = !week.loading
        refreshButton.alpha = if (week.loading) 0.45f else 1f
        rebuildFilterChips(filter)

        if (!isSplit) {
            val open = session.selectedReport != null
            breakdownView.root.isVisible = open
            listPane.isVisible = !open
        }

        val report = session.selectedReport
        val blsSnap = report?.let { session.blsSnapshot(it, nowMs) }
        breakdownView.render(blsSnap, report)

        val statusMsg = when {
            week.loading && week.events.isNotEmpty() -> host.getString(R.string.say_updating)
            !isOnline() && week.events.isNotEmpty() -> host.getString(R.string.calendar_offline)
            week.error != null && week.events.isNotEmpty() -> host.getString(R.string.calendar_refresh_failed)
            else -> ""
        }
        statusStrip.text = statusMsg
        statusStrip.isVisible = statusMsg.isNotEmpty()

        val zone = ZoneId.systemDefault()
        val offsetFn: (Long) -> Long = { at ->
            zone.rules.getOffset(Instant.ofEpochMilli(at)).totalSeconds.toLong()
        }
        val todayEpoch = CalendarClock.localDay(nowMs, offsetFn)
        val days = CalendarClock.groupByLocalDay(week.events, monday, filter, offsetFn)

        listBody.removeAllViews()
        when {
            week.events.isEmpty() && (week.loading || (isOnline() && !week.answered)) -> {
                listBody.append(host.description(host.getString(R.string.calendar_loading)).apply {
                    pad(16, 20)
                })
            }
            week.events.isEmpty() && (!isOnline() || week.error != null) -> {
                val msg = if (!isOnline()) host.getString(R.string.calendar_offline)
                else host.getString(R.string.calendar_error)
                listBody.append(host.box(true).apply {
                    pad(16, 20)
                    append(host.label(msg, 14, host.palette.muted))
                    addView(host.button(host.getString(R.string.retry), primary = true) {
                        session.requestWeek(monday, force = true, online = isOnline())
                    }, LinearLayout.LayoutParams(-2, -2).apply { topMargin = host.d(12) })
                })
            }
            days.isEmpty() -> {
                listBody.append(host.description(host.getString(R.string.calendar_empty)).apply {
                    pad(16, 20)
                })
            }
            else -> {
                renderColumnLegend()
                val showCountry = filter.topEconomies || filter.countries.size != 1
                for (group in days) {
                    listBody.append(buildDayHeader(group.epochDay, group.epochDay == todayEpoch))
                    val card = host.box(true).apply {
                        background = host.plate(host.palette.panel, 12)
                    }
                    group.events.forEachIndexed { idx, event ->
                        if (idx > 0) card.line()
                        card.append(buildEventRow(event, showCountry))
                    }
                    listBody.append(host.box(true).apply {
                        pad(12, 0)
                        append(card)
                    })
                }
                listBody.addView(View(host), LinearLayout.LayoutParams(1, host.d(24)))
            }
        }

        scheduleNextRefresh(week, blsSnap, nowMs)
    }

    private fun scheduleNextRefresh(week: WeekSnapshot, bls: BlsSnapshot?, nowMs: Long) {
        mainHandler.removeCallbacks(autoRefresh)
        if (!visible || !isOnline()) return
        val delays = ArrayList<Long>(2)
        if (!week.loading && week.answered) {
            val wait = (week.dueMs - nowMs).coerceAtLeast(1_000L)
            delays.add(wait)
        }
        if (bls != null && !bls.loading && bls.nextRefreshWaitMs != null) {
            delays.add(bls.nextRefreshWaitMs.coerceAtLeast(1_000L))
        }
        val nextDelay = delays.minOrNull() ?: return
        mainHandler.postDelayed(autoRefresh, nextDelay.coerceAtMost(CalendarClock.FRESH_MS))
    }

    private fun rebuildFilterChips(filter: CalendarFilter) {
        chipStrip.removeAllViews()
        fun addChip(text: String, selected: Boolean, onClick: () -> Unit) {
            val p = host.palette
            val chip = host.label(
                text,
                size = 12,
                color = if (selected) p.inverseText else p.text,
                strong = selected
            ).apply {
                gravity = Gravity.CENTER
                pad(12, 6)
                minimumHeight = host.d(36)
                isSelected = selected
                action(text) { onClick() }
                val face = if (selected) host.surface(p.pill, 18) else host.plate(p.panel, 18, p.line)
                background = platedRipple(face, 18)
            }
            chipStrip.addView(chip, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(6) })
        }

        // Impact chips (combinable; All clears impacts)
        addChip(host.getString(R.string.calendar_impact_all), filter.impacts.isEmpty()) {
            session.updateFilter(filter.copy(impacts = emptySet()))
        }
        addChip(host.getString(R.string.calendar_impact_high), Importance.HIGH in filter.impacts) {
            session.updateFilter(filter.toggleImpact(Importance.HIGH))
        }
        addChip(host.getString(R.string.calendar_impact_medium), Importance.MEDIUM in filter.impacts) {
            session.updateFilter(filter.toggleImpact(Importance.MEDIUM))
        }
        addChip(host.getString(R.string.calendar_impact_low), Importance.LOW in filter.impacts) {
            session.updateFilter(filter.toggleImpact(Importance.LOW))
        }

        // Visual separator
        chipStrip.addView(
            View(host).apply { setBackgroundColor(host.palette.line) },
            LinearLayout.LayoutParams(1, host.d(20)).apply {
                marginStart = host.d(2)
                marginEnd = host.d(8)
            }
        )

        // Country & highlight presets
        addChip(
            host.getString(R.string.calendar_preset_us_highlights),
            filter.isUsHighlights()
        ) {
            session.updateFilter(
                if (filter.isUsHighlights()) CalendarFilter.unitedStates()
                else CalendarFilter.usHighlights()
            )
        }
        addChip(
            host.getString(R.string.calendar_country_us),
            !filter.topEconomies && filter.countries == setOf("us") && filter.reports.isEmpty()
        ) {
            session.updateFilter(filter.copy(topEconomies = false, countries = setOf("us"), reports = emptySet()))
        }
        addChip(
            host.getString(R.string.calendar_country_top20),
            filter.topEconomies
        ) {
            session.updateFilter(
                if (filter.topEconomies) filter.copy(topEconomies = false, countries = setOf("us"))
                else filter.copy(topEconomies = true, countries = emptySet())
            )
        }
        addChip(
            host.getString(R.string.calendar_country_all),
            !filter.topEconomies && filter.countries.isEmpty()
        ) {
            session.updateFilter(filter.copy(topEconomies = false, countries = emptySet()))
        }
    }

    private fun renderColumnLegend() {
        val p = host.palette
        listBody.append(host.box().apply {
            setPaddingRelative(host.d(26), host.d(8), host.d(26), host.d(2))
            append(View(host), weight = 1f)
            for (resId in listOf(
                R.string.calendar_col_actual,
                R.string.calendar_col_forecast,
                R.string.calendar_col_prior
            )) {
                addView(
                    host.label(host.getString(resId), 11, p.muted, true).apply { gravity = Gravity.END },
                    LinearLayout.LayoutParams(host.d(66), -2)
                )
            }
        })
    }

    private fun buildDayHeader(epochDay: Long, isToday: Boolean): View {
        val p = host.palette
        return host.box().apply {
            setPaddingRelative(host.d(14), host.d(12), host.d(16), host.d(6))
            if (isToday) {
                addView(
                    View(host).apply { background = host.surface(p.text, 2) },
                    LinearLayout.LayoutParams(host.d(3), host.d(16)).apply { marginEnd = host.d(8) }
                )
            }
            append(host.label(
                formatDayHeading(epochDay),
                size = 13,
                color = if (isToday) p.text else p.muted,
                strong = true
            ).apply {
                androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
            }, 1f)
            if (isToday) {
                append(host.label(
                    host.getString(R.string.calendar_today),
                    size = 11,
                    color = p.inverseText,
                    strong = true
                ).apply {
                    background = host.surface(p.pill, 8)
                    pad(8, 2)
                })
            }
        }
    }

    private fun buildEventRow(event: EconomicEvent, showCountry: Boolean): View {
        val p = host.palette
        val blsReport = matchBlsReport(event)
        val hasFigures = event.actual != null || event.forecast != null || event.prior != null

        val row = host.box(true).apply {
            setPaddingRelative(host.d(14), host.d(10), host.d(14), host.d(10))
            minimumHeight = host.d(48)
        }

        // Top line: time, importance bars, optional country code, event name
        val topLine = host.box().apply {
            val timeText = formatEventTime(event)
            addView(
                host.label(timeText, size = 12, color = p.muted).fit(10, 12),
                LinearLayout.LayoutParams(host.d(56), -2)
            )
            addView(
                ImpactBarsView(host).apply { level = event.importance },
                LinearLayout.LayoutParams(host.d(14), host.d(12)).apply { marginEnd = host.d(8) }
            )
            if (showCountry) {
                addView(
                    host.label(event.country.uppercase(Locale.ROOT), size = 11, color = p.muted, strong = true)
                        .apply {
                            background = host.surface(p.fill, 4)
                            pad(5, 2)
                        },
                    LinearLayout.LayoutParams(-2, -2).apply { marginEnd = host.d(8) }
                )
            }
            append(
                host.label(event.name, size = 14, color = p.text, strong = event.importance == Importance.HIGH).apply {
                    maxLines = 2
                    ellipsize = android.text.TextUtils.TruncateAt.END
                },
                weight = 1f
            )
        }
        row.append(topLine)

        // Figures row: always right-aligned with column legend so Actual/Forecast/Prior never clip
        if (hasFigures) {
            val figuresLine = host.box().apply {
                setPaddingRelative(0, host.d(6), 0, 0)
                append(View(host), weight = 1f)
                val actualStr = event.formatFigure(event.actual)
                val forecastStr = event.formatFigure(event.forecast)
                val priorStr = event.formatFigure(event.prior)
                addView(
                    host.label(
                        actualStr,
                        size = 13,
                        color = if (event.actual != null) p.text else p.muted,
                        strong = event.actual != null
                    ).fit(10, 13).apply { gravity = Gravity.END },
                    LinearLayout.LayoutParams(host.d(66), -2)
                )
                addView(
                    host.label(forecastStr, size = 13, color = p.muted).fit(10, 13).apply { gravity = Gravity.END },
                    LinearLayout.LayoutParams(host.d(66), -2)
                )
                addView(
                    host.label(priorStr, size = 13, color = p.muted).fit(10, 13).apply { gravity = Gravity.END },
                    LinearLayout.LayoutParams(host.d(66), -2)
                )
            }
            row.append(figuresLine)
        }

        // Dedicated BLS badge row so long localized labels never push figures off-screen on 360dp phones
        if (blsReport != null) {
            val badgeRow = host.box().apply {
                setPaddingRelative(0, host.d(6), 0, 0)
                val badge = host.box().apply {
                    background = host.plate(p.fill, 8, p.line)
                    pad(8, 3)
                    append(host.label(
                        host.getString(R.string.calendar_bls_badge),
                        size = 11,
                        color = p.text,
                        strong = true
                    ).single())
                    addView(ImageView(host).apply {
                        setImageResource(R.drawable.lc_forward)
                        setColorFilter(p.muted)
                        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
                    }, LinearLayout.LayoutParams(host.d(13), host.d(13)).apply { marginStart = host.d(2) })
                }
                append(badge)
            }
            row.append(badgeRow)
        }

        if (blsReport != null) {
            val a11y = "${event.name}. ${host.getString(R.string.calendar_bls_badge)}"
            row.action(a11y) { openBreakdown(blsReport, animate = true) }
        }
        return row
    }

    private fun showFilterSheet() {
        activeFilterSheet?.close()
        val sheet = BottomSheet(host, host.getString(R.string.calendar_filters), fraction = 0.85f)
        activeFilterSheet = sheet
        sheet.onClose { if (activeFilterSheet === sheet) activeFilterSheet = null }

        fun rebuildSheetBody() {
            sheet.body.removeAllViews()
            val filter = session.filter

            // Quick actions: U.S. highlights + Reset
            sheet.body.append(host.box().apply {
                pad(16, 8)
                append(host.button(host.getString(R.string.calendar_preset_us_highlights)) {
                    session.updateFilter(CalendarFilter.usHighlights())
                    rebuildSheetBody()
                })
                addView(View(host), LinearLayout.LayoutParams(host.d(8), 1))
                append(host.button(host.getString(R.string.calendar_filter_reset)) {
                    session.updateFilter(CalendarFilter.unitedStates())
                    rebuildSheetBody()
                })
            })
            sheet.body.line()

            // Impact levels
            sheet.body.append(host.section(host.getString(R.string.calendar_section_impact)))
            sheet.body.append(host.choiceRow(host.getString(R.string.calendar_impact_all), filter.impacts.isEmpty()) {
                session.updateFilter(filter.copy(impacts = emptySet()))
                rebuildSheetBody()
            })
            for ((level, res) in listOf(
                Importance.HIGH to R.string.calendar_impact_high,
                Importance.MEDIUM to R.string.calendar_impact_medium,
                Importance.LOW to R.string.calendar_impact_low,
                Importance.NONE to R.string.calendar_impact_holidays
            )) {
                sheet.body.append(host.choiceRow(host.getString(res), level in filter.impacts) {
                    session.updateFilter(filter.toggleImpact(level))
                    rebuildSheetBody()
                })
            }
            sheet.body.line()

            // Countries
            sheet.body.append(host.section(host.getString(R.string.calendar_section_countries)))
            sheet.body.append(
                host.choiceRow(
                    host.getString(R.string.calendar_country_all),
                    !filter.topEconomies && filter.countries.isEmpty()
                ) {
                    session.updateFilter(filter.copy(topEconomies = false, countries = emptySet()))
                    rebuildSheetBody()
                }
            )
            sheet.body.append(
                host.choiceRow(host.getString(R.string.calendar_country_top20), filter.topEconomies) {
                    val nextTop = !filter.topEconomies
                    val cleaned = if (nextTop) filter.countries - TOP_ECONOMIES else filter.countries
                    session.updateFilter(filter.copy(topEconomies = nextTop, countries = cleaned))
                    rebuildSheetBody()
                }
            )
            val weekCodes = session.weekSnapshot(session.selectedMonday).events.map { it.country }.toSet()
            val allCodes = (TOP_ECONOMIES + filter.countries + weekCodes + "us")
                .map { it.lowercase(Locale.ROOT) }
                .distinct()
                .sortedBy { countryDisplayName(it) }
            for (code in allCodes) {
                val selected = (filter.topEconomies && code in TOP_ECONOMIES) || code in filter.countries
                sheet.body.append(host.choiceRow(countryDisplayName(code), selected, code.uppercase(Locale.ROOT)) {
                    session.updateFilter(filter.toggleCountry(code))
                    rebuildSheetBody()
                })
            }
            sheet.body.line()

            // Report families
            sheet.body.append(host.section(host.getString(R.string.calendar_section_reports)))
            sheet.body.append(host.choiceRow(host.getString(R.string.calendar_all_events), filter.reports.isEmpty()) {
                session.updateFilter(filter.copy(reports = emptySet()))
                rebuildSheetBody()
            })
            for (report in ReportFamily.entries) {
                sheet.body.append(host.choiceRow(host.getString(reportLabelRes(report)), report in filter.reports) {
                    session.updateFilter(filter.toggleReport(report))
                    rebuildSheetBody()
                })
            }
            sheet.body.line()

            // Categories (Sectors)
            sheet.body.append(host.section(host.getString(R.string.calendar_section_categories)))
            sheet.body.append(host.choiceRow(host.getString(R.string.calendar_all_categories), filter.sectors.isEmpty()) {
                session.updateFilter(filter.copy(sectors = emptySet()))
                rebuildSheetBody()
            })
            for (sector in Sector.entries) {
                sheet.body.append(host.choiceRow(host.getString(sectorLabelRes(sector)), sector in filter.sectors) {
                    session.updateFilter(filter.toggleSector(sector))
                    rebuildSheetBody()
                })
            }
        }

        rebuildSheetBody()
        sheet.show()
    }

    private fun countryDisplayName(code: String): String {
        if (code == "eu" || code == "ez") return host.getString(R.string.calendar_country_eu)
        val appLocale = host.resources.configuration.locales[0] ?: Locale.getDefault()
        val display = try {
            Locale.Builder().setRegion(code.uppercase(Locale.ROOT)).build().getDisplayCountry(appLocale)
        } catch (_: Exception) {
            ""
        }
        return display.takeIf { it.isNotBlank() && !it.equals(code, ignoreCase = true) }
            ?: code.uppercase(Locale.ROOT)
    }

    private fun formatEventTime(event: EconomicEvent): String {
        if (!event.exactTime) return host.getString(R.string.calendar_all_day)
        return DateFormat.getTimeFormat(host).format(Date(event.atMs))
    }

    private fun formatDayHeading(epochDay: Long): String {
        val locale = host.resources.configuration.locales[0] ?: Locale.getDefault()
        val date = LocalDate.ofEpochDay(epochDay)
        return date.format(DateTimeFormatter.ofPattern("EEE, MMM d", locale))
    }

    private fun formatWeekRange(monday: Long): String {
        val locale = host.resources.configuration.locales[0] ?: Locale.getDefault()
        val start = LocalDate.ofEpochDay(monday)
        val end = LocalDate.ofEpochDay(monday + 6L)
        val fmt = DateTimeFormatter.ofPattern("MMM d", locale)
        return "${start.format(fmt)} – ${end.format(fmt)}"
    }

    companion object {
        fun reportLabelRes(report: ReportFamily): Int = when (report) {
            ReportFamily.CPI -> R.string.calendar_report_cpi
            ReportFamily.PPI -> R.string.calendar_report_ppi
            ReportFamily.FOMC -> R.string.calendar_report_fomc
            ReportFamily.CLAIMS -> R.string.calendar_report_claims
            ReportFamily.PAYROLLS -> R.string.calendar_report_payrolls
            ReportFamily.PCE -> R.string.calendar_report_pce
            ReportFamily.GDP -> R.string.calendar_report_gdp
            ReportFamily.UNEMPLOYMENT -> R.string.calendar_report_unemployment
            ReportFamily.RETAIL_SALES -> R.string.calendar_report_retail_sales
            ReportFamily.PMI -> R.string.calendar_report_pmi
            ReportFamily.OPENINGS -> R.string.calendar_report_openings
            ReportFamily.EARNINGS -> R.string.calendar_report_earnings
            ReportFamily.ADP -> R.string.calendar_report_adp
            ReportFamily.CONFIDENCE -> R.string.calendar_report_confidence
            ReportFamily.HOUSING -> R.string.calendar_report_housing
            ReportFamily.OIL -> R.string.calendar_report_oil
        }

        fun sectorLabelRes(sector: Sector): Int = when (sector) {
            Sector.GDP -> R.string.calendar_sector_gdp
            Sector.JOBS -> R.string.calendar_sector_jobs
            Sector.PRICES -> R.string.calendar_sector_prices
            Sector.MONEY -> R.string.calendar_sector_money
            Sector.TRADE -> R.string.calendar_sector_trade
            Sector.GOVERNMENT -> R.string.calendar_sector_government
            Sector.BUSINESS -> R.string.calendar_sector_business
            Sector.CONSUMER -> R.string.calendar_sector_consumer
            Sector.HOUSING -> R.string.calendar_sector_housing
            Sector.MARKET -> R.string.calendar_sector_market
            Sector.HOLIDAYS -> R.string.calendar_sector_holidays
        }
    }
}

/** Three-bar flat monochrome importance glyph (zero blue). */
internal class ImpactBarsView(context: Context) : View(context) {
    private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    var level: Importance = Importance.NONE
        set(value) {
            field = value
            invalidate()
        }

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        val p = context.palette
        val activeBars = when (level) {
            Importance.NONE -> 0
            Importance.LOW -> 1
            Importance.MEDIUM -> 2
            Importance.HIGH -> 3
        }
        val barWidth = (width / 4.2f).coerceAtLeast(2f)
        val gap = (width - barWidth * 3f) / 2f
        val heights = floatArrayOf(0.42f, 0.70f, 1.0f)
        for (i in 0 until 3) {
            val left = i * (barWidth + gap)
            val top = height * (1f - heights[i])
            paint.color = when {
                i < activeBars && level == Importance.HIGH -> p.text
                i < activeBars -> p.muted
                else -> p.line
            }
            canvas.drawRoundRect(left, top, left + barWidth, height.toFloat(), 1.5f, 1.5f, paint)
        }
    }
}
