package com.sublogik.localcharts.alert

import android.app.Activity
import android.content.Context
import android.text.InputFilter
import android.text.InputType
import android.view.inputmethod.EditorInfo
import android.widget.Toast
import com.sublogik.localcharts.R
import com.sublogik.localcharts.ui.*
import java.text.DecimalFormat
import java.text.DecimalFormatSymbols
import java.util.Locale

internal fun formatAlertPrice(price: Double, decimals: Int?, currency: String = ""): String {
    val qt = QuoteText().apply { this.decimals = decimals }
    val num = qt.price(price)
    return if (currency.equals("USD", ignoreCase = true) && num != "—") "$$num" else num
}

internal fun Context.alertConditionLabel(condition: AlertCondition): String = getString(
    when (condition) {
        AlertCondition.CROSSING -> R.string.alert_cond_crossing
        AlertCondition.CROSSING_UP -> R.string.alert_cond_up
        AlertCondition.CROSSING_DOWN -> R.string.alert_cond_down
    }
)

/**
 * TradingView-style `[+]` quick-action sheet opened from the crosshair price axis.
 * Keeps every row flat monochrome with ≥48dp touch targets.
 */
internal fun Activity.showCrosshairQuickActions(
    ticker: String,
    price: Double,
    decimals: Int?,
    currency: String,
    canDraw: Boolean,
    onAddAlert: () -> Unit,
    onDrawHorizontalLine: () -> Unit,
    onDrawTrendLine: () -> Unit,
    onDrawHorizontalRay: () -> Unit,
    onDrawPriceNote: () -> Unit,
    onMoreDrawingTools: () -> Unit
) {
    val formatted = formatAlertPrice(price, decimals, currency)
    val title = getString(R.string.format_details, ticker, formatted)
    val sheet = BottomSheet(this, title, fitContent = true)
    val body = sheet.body

    body.append(row(getString(R.string.crosshair_add_alert, formatted), image = R.drawable.lc_plus) {
        sheet.close()
        onAddAlert()
    })
    body.line()

    if (canDraw) {
        body.append(row(getString(R.string.crosshair_draw_hline, formatted), image = R.drawable.lc_draw) {
            sheet.close()
            onDrawHorizontalLine()
        })
        body.line()
        body.append(row(getString(R.string.crosshair_draw_trend, formatted), image = R.drawable.lc_trend) {
            sheet.close()
            onDrawTrendLine()
        })
        body.line()
        body.append(row(getString(R.string.crosshair_draw_hray, formatted), image = R.drawable.lc_draw) {
            sheet.close()
            onDrawHorizontalRay()
        })
        body.line()
        body.append(row(getString(R.string.crosshair_draw_note, formatted), image = R.drawable.lc_draw) {
            sheet.close()
            onDrawPriceNote()
        })
        body.line()
        body.append(row(getString(R.string.crosshair_more_tools), image = R.drawable.lc_forward) {
            sheet.close()
            onMoreDrawingTools()
        })
    } else {
        body.append(description(getString(R.string.draw_read_only_notice)))
    }
    sheet.show()
}

/**
 * Compact create / edit Price Alert BottomSheet.
 * Pre-fills trigger price and smart crossing condition (`Crossing up` when above last close,
 * `Crossing down` when below last close).
 */
internal fun Activity.showPriceAlertEditor(
    market: String,
    symbol: String,
    initialPrice: Double,
    lastClose: Double?,
    decimals: Int?,
    existing: PriceAlert? = null,
    onSave: (PriceAlert) -> Unit,
    onDelete: ((PriceAlert) -> Unit)? = null
) {
    val isEdit = existing != null
    val title = getString(
        R.string.format_details,
        getString(if (isEdit) R.string.alert_edit_title else R.string.alert_create_title),
        symbol
    )
    val sheet = BottomSheet(this, title, fitContent = true)
    val body = sheet.body

    val editFormat = DecimalFormat("0.########", DecimalFormatSymbols.getInstance(Locale.US)).apply {
        isGroupingUsed = false
        val places = (decimals ?: if (kotlin.math.abs(initialPrice) >= 1.0) 2 else 6).coerceIn(2, 8)
        minimumFractionDigits = places
        maximumFractionDigits = maxOf(places, 6)
    }

    var condition = existing?.condition ?: AlertCondition.smartDefault(initialPrice, lastClose)
    var once = existing?.once ?: true
    var active = existing?.active ?: true

    body.append(section(getString(R.string.alert_price_label)))
    val priceInput = field(getString(R.string.alert_price_label), numeric = true).apply {
        inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL
        imeOptions = EditorInfo.IME_ACTION_DONE
        setText(editFormat.format(existing?.price ?: initialPrice))
        setSelectAllOnFocus(true)
    }
    body.append(box().apply { pad(16, 4); append(priceInput, 1f) })

    body.append(section(getString(R.string.alert_condition_label)))
    val conditions = listOf(AlertCondition.CROSSING, AlertCondition.CROSSING_UP, AlertCondition.CROSSING_DOWN)
    body.append(segmented(
        conditions.map { alertConditionLabel(it) },
        conditions.indexOf(condition).coerceAtLeast(0)
    ) { idx ->
        condition = conditions[idx]
    })

    body.append(section(getString(R.string.alert_frequency_label)))
    body.append(segmented(
        listOf(getString(R.string.alert_freq_once), getString(R.string.alert_freq_every)),
        if (once) 0 else 1
    ) { idx ->
        once = idx == 0
    })

    body.append(section(getString(R.string.alert_note_label)))
    val noteInput = field(getString(R.string.alert_note_hint)).apply {
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_CAP_SENTENCES
        imeOptions = EditorInfo.IME_ACTION_DONE
        filters = arrayOf(InputFilter.LengthFilter(PriceAlert.MAX_NOTE_CHARS))
        setText(existing?.note.orEmpty())
    }
    body.append(box().apply { pad(16, 4); append(noteInput, 1f) })

    if (isEdit) {
        body.append(toggle(getString(R.string.alert_active_label), active) { checked ->
            active = checked
        }.apply { pad(12) })
    }

    fun submit() {
        val raw = priceInput.text.toString().trim().replace(',', '.')
        val parsed = raw.toDoubleOrNull()
        if (parsed == null || !parsed.isFinite() || parsed <= 0.0) {
            priceInput.error = getString(R.string.alert_price_invalid)
            return
        }
        val note = noteInput.text.toString().trim()
        val result = if (existing != null) {
            existing.copy(
                price = parsed,
                condition = condition,
                once = once,
                active = active,
                note = note
            ).sanitized()
        } else {
            PriceAlert(
                market = market,
                symbol = symbol,
                price = parsed,
                condition = condition,
                once = once,
                active = true,
                note = note
            ).sanitized()
        }
        sheet.close()
        onSave(result)
    }

    priceInput.setOnEditorActionListener { _, actionId, _ ->
        if (actionId == EditorInfo.IME_ACTION_DONE) { submit(); true } else false
    }
    noteInput.setOnEditorActionListener { _, actionId, _ ->
        if (actionId == EditorInfo.IME_ACTION_DONE) { submit(); true } else false
    }

    body.append(box().apply {
        pad(12, 10)
        if (existing != null && onDelete != null) {
            append(button(getString(R.string.alert_delete_button)) {
                sheet.close()
                onDelete(existing)
            }, 1f)
        }
        append(button(getString(if (isEdit) R.string.save else R.string.alert_add_button), primary = true) {
            submit()
        }, 1f)
    })

    sheet.show()
}

/**
 * Lists and manages all local price alerts for the active symbol (accessible from Chart Settings).
 */
internal fun Activity.showMarketAlertsSheet(
    market: String,
    symbol: String,
    lastClose: Double?,
    decimals: Int?,
    currency: String,
    store: PriceAlertStore,
    onAlertsChanged: () -> Unit
) {
    val sheet = BottomSheet(this, getString(R.string.alerts_for_symbol, symbol))
    val listHost = box(true)
    sheet.body.append(listHost)

    fun render() {
        listHost.removeAllViews()
        val items = store.forMarket(market)
        if (lastClose != null && lastClose.isFinite()) {
            val formatted = formatAlertPrice(lastClose, decimals, currency)
            listHost.append(row(getString(R.string.crosshair_add_alert, formatted), image = R.drawable.lc_plus) {
                sheet.close()
                showPriceAlertEditor(
                    market = market,
                    symbol = symbol,
                    initialPrice = lastClose,
                    lastClose = lastClose,
                    decimals = decimals,
                    onSave = { created ->
                        if (store.add(created).isFailure) {
                            Toast.makeText(this, R.string.alert_limit_reached, Toast.LENGTH_LONG).show()
                        }
                        onAlertsChanged()
                    }
                )
            })
            listHost.line()
        }
        if (items.isEmpty()) {
            listHost.append(description(getString(R.string.alert_empty, symbol)))
            return
        }
        for (alert in items) {
            val priceText = formatAlertPrice(alert.price, decimals, currency)
            val condText = alertConditionLabel(alert.condition)
            val freqText = getString(if (alert.once) R.string.alert_freq_once else R.string.alert_freq_every)
            val details = buildList {
                add(condText)
                add(freqText)
                if (!alert.active) {
                    add(getString(if (alert.triggeredAtMs != null) R.string.alert_triggered_badge else R.string.alert_paused_badge))
                }
                if (alert.note.isNotBlank()) add(alert.note)
            }.joinToString(" · ")

            val container = box().apply {
                minimumHeight = d(54)
                setPaddingRelative(d(16), d(4), d(8), d(4))
                append(box(true).apply {
                    append(label(
                        priceText,
                        15,
                        if (alert.active) palette.text else palette.muted,
                        strong = alert.active
                    ).single())
                    append(label(details, 12, if (alert.active) palette.amber else palette.muted).single())
                    action(priceText) {
                        sheet.close()
                        showPriceAlertEditor(
                            market = market,
                            symbol = symbol,
                            initialPrice = alert.price,
                            lastClose = lastClose,
                            decimals = decimals,
                            existing = alert,
                            onSave = { updated ->
                                store.update(updated)
                                onAlertsChanged()
                            },
                            onDelete = { doomed ->
                                store.delete(doomed.id)
                                onAlertsChanged()
                            }
                        )
                    }
                }, 1f)
                append(icon(
                    if (alert.active) R.drawable.lc_eye else R.drawable.lc_eye_off,
                    getString(if (alert.active) R.string.alert_paused_badge else R.string.alert_active_label)
                ) {
                    store.toggleActive(alert.id)
                    onAlertsChanged()
                    render()
                })
                append(icon(R.drawable.lc_remove, getString(R.string.alert_delete_button)) {
                    store.delete(alert.id)
                    onAlertsChanged()
                    render()
                })
            }
            listHost.append(container)
            listHost.line()
        }
    }

    render()
    sheet.show()
}
