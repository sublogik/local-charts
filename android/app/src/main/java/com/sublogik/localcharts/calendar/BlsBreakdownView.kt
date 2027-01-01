package com.sublogik.localcharts.calendar

import android.app.Activity
import android.content.Context
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Path
import android.view.Gravity
import android.view.View
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.view.isVisible
import com.sublogik.localcharts.R
import com.sublogik.localcharts.ui.*
import java.time.YearMonth
import java.time.format.DateTimeFormatter
import java.util.Locale

/**
 * In-app BLS Release Breakdown view (flat monochrome, Dark / Light / Outdoor parity, zero blue).
 * Renders either full-screen (phone slide-in with Back button) or in the right pane of a tablet
 * side-by-side split.
 */
internal class BlsBreakdownView(
    private val host: Activity,
    private val onSelectReport: (BlsReport) -> Unit,
    private val onRefresh: (BlsReport) -> Unit,
    private val onBack: () -> Unit,
    private val isOnline: () -> Boolean = { true }
) {
    private val headerTitle = host.label(size = 19, strong = true).fit(14, 19)
    private val periodLabel = host.label(size = 13, color = host.palette.muted)
    private val statusLabel = host.label(size = 12, color = host.palette.muted).apply {
        gravity = Gravity.END
    }
    private val backButton = host.icon(R.drawable.lc_back, host.getString(R.string.back)) { onBack() }
    private val refreshButton = host.icon(R.drawable.lc_refresh, host.getString(R.string.bls_refresh)) {
        currentReport?.let(onRefresh)
    }
    private val tabsRow = host.box()
    private val bodyContainer = host.box(true)
    private val scrollView = host.scroll(bodyContainer).apply { isVerticalScrollBarEnabled = false }
    private val footerLabel = host.label(
        host.getString(R.string.bls_source_attribution),
        size = 11,
        color = host.palette.muted
    ).apply {
        pad(16, 10)
    }

    private var currentReport: BlsReport? = null
    private var expandedSeriesId: String? = null
    private var expandedDetailView: View? = null
    private var showBack: Boolean = true

    val root: LinearLayout = host.box(true).apply {
        setBackgroundColor(host.palette.base)
        append(host.box().apply {
            minimumHeight = host.d(52)
            setPaddingRelative(host.d(4), 0, host.d(4), 0)
            append(backButton)
            append(headerTitle.apply { setPaddingRelative(host.d(6), 0, host.d(6), 0) }, 1f)
            append(refreshButton)
        })
        append(tabsRow.apply {
            pad(14, 6)
        })
        append(host.box().apply {
            pad(16, 4)
            append(periodLabel, 1f)
            append(statusLabel)
        })
        line()
        append(scrollView, weight = 1f)
        line()
        append(footerLabel)
    }

    fun setBackVisible(visible: Boolean) {
        showBack = visible
        backButton.isVisible = visible
        val startPad = if (visible) host.d(6) else host.d(14)
        headerTitle.setPaddingRelative(startPad, 0, host.d(6), 0)
    }

    fun render(snapshot: BlsSnapshot?, selectedReport: BlsReport?) {
        currentReport = selectedReport
        if (selectedReport == null) {
            renderEmptyPrompt()
            return
        }
        headerTitle.text = host.getString(reportTitleRes(selectedReport))
        refreshButton.isVisible = true
        refreshButton.isEnabled = snapshot?.loading != true
        refreshButton.alpha = if (snapshot?.loading == true) 0.45f else 1f
        rebuildReportTabs(selectedReport)

        val breakdown = snapshot?.breakdown
        val period = breakdown?.latestPeriod()
        periodLabel.text = if (period != null) {
            formatMonthYear(period.first, period.second)
        } else {
            host.getString(R.string.bls_monthly_release)
        }

        val inlineStatus = when {
            snapshot?.loading == true && breakdown != null -> host.getString(R.string.say_updating)
            breakdown != null && !isOnline() -> host.getString(R.string.calendar_offline)
            breakdown != null && snapshot?.error is BlsError.RateLimited ->
                host.getString(R.string.bls_rate_limited_short)
            breakdown != null && snapshot?.error != null ->
                host.getString(R.string.calendar_refresh_failed)
            else -> ""
        }
        statusLabel.text = inlineStatus
        statusLabel.isVisible = inlineStatus.isNotEmpty()

        bodyContainer.removeAllViews()
        expandedDetailView = null
        if (breakdown == null) {
            if (snapshot?.loading == true || (isOnline() && snapshot != null && !snapshot.answered)) {
                renderLoadingState()
            } else {
                renderErrorState(selectedReport, snapshot?.error)
            }
            return
        }

        renderColumnHeader(selectedReport)
        val rows = breakdown.rows()
        val grouped = LinkedHashMap<BlsGroup, MutableList<BlsRowMetrics>>()
        for (row in rows) {
            grouped.getOrPut(row.spec.category.group) { ArrayList() }.add(row)
        }

        for ((group, groupRows) in grouped) {
            bodyContainer.append(host.label(
                host.getString(groupTitleRes(group)),
                size = 12,
                color = host.palette.muted,
                strong = true
            ).apply {
                setPaddingRelative(host.d(16), host.d(12), host.d(16), host.d(6))
                androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
            })
            val card = host.box(true).apply {
                background = host.plate(host.palette.panel, 12)
            }
            groupRows.forEachIndexed { idx, row ->
                if (idx > 0) card.line()
                card.append(buildRowView(row))
            }
            bodyContainer.append(host.box(true).apply {
                pad(12, 0)
                append(card)
            })
        }
        bodyContainer.addView(View(host), LinearLayout.LayoutParams(1, host.d(16)))
    }

    private fun renderEmptyPrompt() {
        headerTitle.text = host.getString(R.string.calendar_bls_badge)
        refreshButton.isVisible = false
        periodLabel.text = host.getString(R.string.bls_monthly_release)
        statusLabel.isVisible = false
        rebuildReportTabs(null)
        bodyContainer.removeAllViews()
        bodyContainer.append(host.description(host.getString(R.string.bls_pick_prompt)).apply {
            pad(16, 18)
        })
    }

    private fun rebuildReportTabs(selected: BlsReport?) {
        tabsRow.removeAllViews()
        val p = host.palette
        val track = host.box().apply {
            background = host.plate(p.fill, 10, p.line)
            pad(2, 2)
        }
        for (report in BlsReport.entries) {
            val active = report == selected
            val tab = host.label(
                host.getString(reportTabRes(report)),
                size = 13,
                color = if (active) p.inverseText else p.muted,
                strong = true
            ).apply {
                gravity = Gravity.CENTER
                pad(8, 8)
                minimumHeight = host.d(36)
                isSelected = active
                action(host.getString(reportTitleRes(report)), color = if (active) p.pill else 0) {
                    if (report != currentReport) {
                        expandedSeriesId = null
                        expandedDetailView = null
                        onSelectReport(report)
                    }
                }
            }
            track.append(tab, weight = 1f)
        }
        tabsRow.append(track, weight = 1f)
    }

    private fun renderLoadingState() {
        bodyContainer.append(host.description(host.getString(R.string.bls_loading)).apply {
            pad(16, 20)
        })
    }

    private fun renderErrorState(report: BlsReport, error: BlsError?) {
        val message = when {
            !isOnline() -> host.getString(R.string.calendar_offline)
            error is BlsError.RateLimited -> host.getString(R.string.bls_rate_limited)
            else -> host.getString(R.string.bls_error)
        }
        bodyContainer.append(host.box(true).apply {
            pad(16, 18)
            append(host.label(message, size = 14, color = host.palette.muted).apply {
                setLineSpacing(3f * host.dp, 1f)
            })
            addView(host.button(host.getString(R.string.retry), primary = true) {
                onRefresh(report)
            }, LinearLayout.LayoutParams(-2, -2).apply { topMargin = host.d(12) })
        })
    }

    private fun renderColumnHeader(report: BlsReport) {
        val p = host.palette
        val primaryColLabel = when (report) {
            BlsReport.CPI, BlsReport.PPI -> host.getString(R.string.bls_col_mom)
            BlsReport.EMPLOYMENT, BlsReport.JOLTS -> host.getString(R.string.bls_col_latest)
        }
        bodyContainer.append(host.box().apply {
            setPaddingRelative(host.d(26), host.d(10), host.d(26), host.d(4))
            append(host.label(host.getString(R.string.bls_col_category), 11, p.muted, true), 1f)
            addView(
                host.label(primaryColLabel, 11, p.muted, true).apply { gravity = Gravity.END },
                LinearLayout.LayoutParams(host.d(62), -2)
            )
            addView(
                host.label(host.getString(R.string.bls_col_yoy), 11, p.muted, true).apply { gravity = Gravity.END },
                LinearLayout.LayoutParams(host.d(62), -2)
            )
            addView(
                host.label(host.getString(R.string.bls_col_trend), 11, p.muted, true).apply { gravity = Gravity.END },
                LinearLayout.LayoutParams(host.d(56), -2).apply { marginStart = host.d(8) }
            )
        })
    }

    private fun buildRowView(row: BlsRowMetrics): View {
        val p = host.palette
        val categoryName = host.getString(categoryLabelRes(row.spec.category))
        val isExpanded = expandedSeriesId == row.spec.seriesId

        val container = host.box(true)
        if (row.spec.headline) {
            container.setBackgroundColor(p.fill)
        }

        val periodSuffix = row.latest?.let { " · ${formatMonthYear(it.year, it.month)}" }.orEmpty()
        val detailLine = host.label(
            "${row.spec.seriesId}$periodSuffix\n" + host.getString(
                R.string.bls_row_detail,
                row.latestRawText(),
                row.momText(),
                row.yoyText()
            ),
            size = 11,
            color = p.muted
        ).apply {
            setPaddingRelative(host.d(14), 0, host.d(14), host.d(10))
            setLineSpacing(2f * host.dp, 1f)
            isVisible = isExpanded
        }
        if (isExpanded) {
            expandedDetailView = detailLine
        }

        val mainRow = host.box().apply {
            setPaddingRelative(host.d(14), host.d(10), host.d(14), host.d(10))
            minimumHeight = host.d(48)
            val nameView = host.label(
                categoryName,
                size = 13,
                color = p.text,
                strong = row.spec.headline
            ).apply {
                maxLines = 2
                ellipsize = android.text.TextUtils.TruncateAt.END
                setPaddingRelative(0, 0, host.d(6), 0)
            }
            append(nameView, weight = 1f)

            val primaryText = row.primaryText()
            addView(
                host.label(
                    primaryText,
                    size = 13,
                    color = if (row.latest != null) p.text else p.muted,
                    strong = row.spec.headline
                ).fit(10, 13).apply { gravity = Gravity.END },
                LinearLayout.LayoutParams(host.d(62), -2)
            )

            val yoyText = row.yoyText()
            addView(
                host.label(yoyText, size = 13, color = p.muted).fit(10, 13).apply { gravity = Gravity.END },
                LinearLayout.LayoutParams(host.d(62), -2)
            )

            val spark = BlsSparklineView(host).apply {
                bind(row.sparkline, emphasis = row.spec.headline, barStyle = row.spec.kind == BlsSeriesKind.PAYROLLS_LEVEL)
            }
            addView(
                spark,
                LinearLayout.LayoutParams(host.d(56), host.d(22)).apply { marginStart = host.d(8) }
            )

            val a11y = "$categoryName, ${row.primaryText()}, YoY ${row.yoyText()}"
            action(a11y) {
                if (expandedSeriesId == row.spec.seriesId) {
                    detailLine.isVisible = false
                    expandedSeriesId = null
                    expandedDetailView = null
                } else {
                    expandedDetailView?.isVisible = false
                    detailLine.isVisible = true
                    expandedSeriesId = row.spec.seriesId
                    expandedDetailView = detailLine
                }
            }
        }
        container.append(mainRow)
        container.append(detailLine)
        return container
    }

    private fun formatMonthYear(year: Int, month: Int): String {
        val locale = host.resources.configuration.locales[0] ?: Locale.getDefault()
        return try {
            val ym = YearMonth.of(year, month)
            ym.format(DateTimeFormatter.ofPattern("MMMM yyyy", locale))
        } catch (_: Exception) {
            "$year-${month.toString().padStart(2, '0')}"
        }
    }

    companion object {
        fun reportTitleRes(report: BlsReport): Int = when (report) {
            BlsReport.CPI -> R.string.bls_title_cpi
            BlsReport.EMPLOYMENT -> R.string.bls_title_employment
            BlsReport.PPI -> R.string.bls_title_ppi
            BlsReport.JOLTS -> R.string.bls_title_jolts
        }

        fun reportTabRes(report: BlsReport): Int = when (report) {
            BlsReport.CPI -> R.string.bls_tab_cpi
            BlsReport.EMPLOYMENT -> R.string.bls_tab_jobs
            BlsReport.PPI -> R.string.bls_tab_ppi
            BlsReport.JOLTS -> R.string.bls_tab_jolts
        }

        fun groupTitleRes(group: BlsGroup): Int = when (group) {
            BlsGroup.HEADLINE -> R.string.bls_group_headline
            BlsGroup.HOUSING_SHELTER -> R.string.bls_group_housing
            BlsGroup.GOODS_SERVICES -> R.string.bls_group_goods_services
            BlsGroup.PAYROLLS -> R.string.bls_group_payrolls
            BlsGroup.HOUSEHOLD_SURVEY -> R.string.bls_group_household
            BlsGroup.WAGES_HOURS -> R.string.bls_group_wages_hours
            BlsGroup.COMPONENTS -> R.string.bls_group_components
            BlsGroup.DEMAND_TURNOVER -> R.string.bls_group_demand
        }

        fun categoryLabelRes(category: BlsCategory): Int = when (category) {
            BlsCategory.CPI_ALL_ITEMS -> R.string.bls_cat_cpi_all_items
            BlsCategory.CPI_CORE -> R.string.bls_cat_cpi_core
            BlsCategory.CPI_SHELTER -> R.string.bls_cat_cpi_shelter
            BlsCategory.CPI_OER -> R.string.bls_cat_cpi_oer
            BlsCategory.CPI_RENT -> R.string.bls_cat_cpi_rent
            BlsCategory.CPI_FOOD -> R.string.bls_cat_cpi_food
            BlsCategory.CPI_ENERGY -> R.string.bls_cat_cpi_energy
            BlsCategory.CPI_SERVICES_EX_ENERGY -> R.string.bls_cat_cpi_services_ex_energy
            BlsCategory.CPI_USED_VEHICLES -> R.string.bls_cat_cpi_used_vehicles
            BlsCategory.CPI_NEW_VEHICLES -> R.string.bls_cat_cpi_new_vehicles
            BlsCategory.CPI_MEDICAL_CARE -> R.string.bls_cat_cpi_medical_care
            BlsCategory.EMP_TOTAL_NONFARM -> R.string.bls_cat_emp_total_nonfarm
            BlsCategory.EMP_TOTAL_PRIVATE -> R.string.bls_cat_emp_total_private
            BlsCategory.EMP_MANUFACTURING -> R.string.bls_cat_emp_manufacturing
            BlsCategory.EMP_HEALTH_CARE -> R.string.bls_cat_emp_health_care
            BlsCategory.EMP_LEISURE_HOSPITALITY -> R.string.bls_cat_emp_leisure_hospitality
            BlsCategory.EMP_GOVERNMENT -> R.string.bls_cat_emp_government
            BlsCategory.EMP_UNEMPLOYMENT_U3 -> R.string.bls_cat_emp_unemployment_u3
            BlsCategory.EMP_UNDEREMPLOYMENT_U6 -> R.string.bls_cat_emp_underemployment_u6
            BlsCategory.EMP_PARTICIPATION_RATE -> R.string.bls_cat_emp_participation_rate
            BlsCategory.EMP_AVERAGE_HOURLY_EARNINGS -> R.string.bls_cat_emp_average_hourly_earnings
            BlsCategory.EMP_AVERAGE_WEEKLY_HOURS -> R.string.bls_cat_emp_average_weekly_hours
            BlsCategory.PPI_FINAL_DEMAND -> R.string.bls_cat_ppi_final_demand
            BlsCategory.PPI_CORE_EX_FOOD_ENERGY -> R.string.bls_cat_ppi_core_ex_food_energy
            BlsCategory.PPI_CORE_EX_FOOD_ENERGY_TRADE -> R.string.bls_cat_ppi_core_ex_food_energy_trade
            BlsCategory.PPI_GOODS -> R.string.bls_cat_ppi_goods
            BlsCategory.PPI_SERVICES -> R.string.bls_cat_ppi_services
            BlsCategory.PPI_TRADE_SERVICES -> R.string.bls_cat_ppi_trade_services
            BlsCategory.PPI_ENERGY -> R.string.bls_cat_ppi_energy
            BlsCategory.JOLTS_OPENINGS -> R.string.bls_cat_jolts_openings
            BlsCategory.JOLTS_OPENINGS_RATE -> R.string.bls_cat_jolts_openings_rate
            BlsCategory.JOLTS_HIRES -> R.string.bls_cat_jolts_hires
            BlsCategory.JOLTS_QUITS_RATE -> R.string.bls_cat_jolts_quits_rate
            BlsCategory.JOLTS_LAYOFFS -> R.string.bls_cat_jolts_layoffs
        }
    }
}

/**
 * Lightweight flat monochrome 12-month sparkline View (line with endpoint dot or bars for
 * payroll deltas, plus subtle zero baseline when crossing zero). Zero blue.
 */
internal class BlsSparklineView(context: Context) : View(context) {
    private val linePaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
        strokeCap = Paint.Cap.ROUND
        strokeJoin = Paint.Join.ROUND
    }
    private val fillPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.FILL
    }
    private val zeroPaint = Paint(Paint.ANTI_ALIAS_FLAG).apply {
        style = Paint.Style.STROKE
    }
    private val path = Path()
    private var values: List<Double> = emptyList()
    private var emphasis: Boolean = false
    private var barStyle: Boolean = false

    init {
        importantForAccessibility = IMPORTANT_FOR_ACCESSIBILITY_NO
    }

    fun bind(points: List<Double>, emphasis: Boolean, barStyle: Boolean = false) {
        this.values = points.filter { it.isFinite() }
        this.emphasis = emphasis
        this.barStyle = barStyle
        invalidate()
    }

    override fun onDraw(canvas: Canvas) {
        super.onDraw(canvas)
        if (values.size < 2 || width <= 4 || height <= 4) return

        val p = context.palette
        val density = context.dp
        val padX = 2f * density
        val padY = 2.5f * density
        val left = padX
        val right = width - padX
        val top = padY
        val bottom = height - padY
        val plotW = (right - left).coerceAtLeast(1f)
        val plotH = (bottom - top).coerceAtLeast(1f)

        var minVal = Double.POSITIVE_INFINITY
        var maxVal = Double.NEGATIVE_INFINITY
        for (v in values) {
            if (v < minVal) minVal = v
            if (v > maxVal) maxVal = v
        }
        if (barStyle) {
            minVal = minOf(minVal, 0.0)
            maxVal = maxOf(maxVal, 0.0)
        }
        val span = maxVal - minVal
        val lo = if (span < 1e-9) minVal - 1.0 else minVal
        val hi = if (span < 1e-9) maxVal + 1.0 else maxVal

        fun mapY(v: Double): Float {
            val t = ((v - lo) / (hi - lo)).coerceIn(0.0, 1.0).toFloat()
            return bottom - t * plotH
        }

        if (lo < 0.0 && hi > 0.0) {
            val zeroY = mapY(0.0)
            zeroPaint.color = p.edge
            zeroPaint.strokeWidth = maxOf(1f, 0.8f * density)
            canvas.drawLine(left, zeroY, right, zeroY, zeroPaint)
        }

        val ink = if (emphasis) p.text else p.muted
        if (barStyle) {
            val zeroY = mapY(0.0)
            val slot = plotW / values.size.toFloat()
            val barW = (slot * 0.65f).coerceAtLeast(1.5f * density)
            fillPaint.color = ink
            values.forEachIndexed { idx, v ->
                val cx = left + (idx + 0.5f) * slot
                val y = mapY(v)
                val barTop = minOf(y, zeroY)
                val barBottom = maxOf(y, zeroY).coerceAtLeast(barTop + 1f)
                fillPaint.alpha = if (idx == values.lastIndex) 255 else 180
                canvas.drawRect(cx - barW / 2f, barTop, cx + barW / 2f, barBottom, fillPaint)
            }
            fillPaint.alpha = 255
        } else {
            val step = plotW / (values.size - 1).toFloat()
            path.rewind()
            var lastX = left
            var lastY = bottom
            values.forEachIndexed { idx, v ->
                val x = left + idx * step
                val y = mapY(v)
                if (idx == 0) path.moveTo(x, y) else path.lineTo(x, y)
                lastX = x
                lastY = y
            }
            linePaint.color = ink
            linePaint.strokeWidth = (if (emphasis) 1.5f else 1.25f) * density
            canvas.drawPath(path, linePaint)
            fillPaint.color = ink
            canvas.drawCircle(lastX, lastY, 2.1f * density, fillPaint)
        }
    }
}
