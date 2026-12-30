package com.sublogik.localcharts.ui

import java.text.DecimalFormat
import kotlin.math.abs
import kotlin.math.floor
import kotlin.math.log10

internal class QuoteText {
    private val regular = DecimalFormat("#,##0.00")
    private val signed = DecimalFormat("+#,##0.00;-#,##0.00")
    private val compact = DecimalFormat("0.##")

    /** The places the market trades in, where the PC's data says so. */
    var decimals: Int? = null

    fun price(value: Double, signedValue: Boolean = false): String {
        val formatter = if (signedValue) signed else regular
        if (!value.isFinite()) return "—"
        val fixed = decimals
        val digits = when {
            fixed != null -> fixed
            value == 0.0 -> 2
            abs(value) >= 1.0 -> 2
            else -> (3 - floor(log10(abs(value))).toInt()).coerceIn(3, 10)
        }
        formatter.maximumFractionDigits = digits
        formatter.minimumFractionDigits = fixed ?: 2
        return formatter.format(value)
    }

    fun percent(value: Double) = if (value.isFinite()) {
        signed.maximumFractionDigits = 2
        signed.minimumFractionDigits = 2
        signed.format(value)
    } else "—"

    fun volume(value: Double?): String = when {
        value == null || !value.isFinite() -> "—"
        value >= 1e12 -> compact.format(value / 1e12) + "T"
        value >= 1e9 -> compact.format(value / 1e9) + "B"
        value >= 1e6 -> compact.format(value / 1e6) + "M"
        value >= 1e3 -> compact.format(value / 1e3) + "K"
        else -> compact.format(value)
    }
}
