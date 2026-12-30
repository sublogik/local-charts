package com.sublogik.localcharts.ui

import android.app.Activity
import android.graphics.Typeface
import android.text.InputType
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import com.sublogik.localcharts.R
import java.math.BigDecimal
import java.text.DecimalFormatSymbols
import java.util.Locale

/** Editing uses ungrouped decimals so a pasted dot always means a decimal point. */
internal class ScanFilterText(locale: Locale) {
    private val symbols = DecimalFormatSymbols.getInstance(locale)

    fun display(value: Double?): String {
        if (value == null) return ""
        if (!value.isFinite()) return value.toString()
        return BigDecimal.valueOf(value).stripTrailingZeros().toPlainString()
            .replace('.', symbols.decimalSeparator).replace('-', symbols.minusSign)
    }

    fun number(text: String): Double? {
        val decimal = buildString {
            for (c in text.trim()) when (c) {
                '.', symbols.decimalSeparator -> append('.')
                '-', '−', symbols.minusSign -> append('-')
                '+' -> append(c)
                else -> append(c.digitToIntOrNull() ?: return null)
            }
        }
        val value = decimal.toDoubleOrNull() ?: return null
        // A nonzero bound too small to represent must not silently become zero.
        if (!value.isFinite() || value == 0.0 && decimal.any { it in '1'..'9' }) return null
        return value
    }

    /** Only a blank field removes a bound. Point to the first field that needs correction. */
    fun read(fields: List<String>, invalid: (Int) -> Unit): ScanFilter? {
        val (minPrice, maxPrice, minChange, maxChange) = fields.mapIndexed { index, text ->
            if (text.isBlank()) return@mapIndexed null
            number(text) ?: run {
                invalid(index)
                return null
            }
        }
        val result = ScanFilter(minPrice, maxPrice, minChange, maxChange)
        if (result.valid) return result
        invalid(if (minPrice != null && maxPrice != null && minPrice > maxPrice) 1 else 3)
        return null
    }
}

internal fun Activity.scanFilters(current: ScanFilter, scan: WatchScan, applyFilters: (ScanFilter) -> Unit) {
    val toolbar = box().apply {
        isMotionEventSplittingEnabled = false
        pad(20)
    }
    val title = getString(R.string.screener_heading)
    val sheet = BottomSheet(this, title, .9f, fitContent = true, toolbar = toolbar)
    val medium = Typeface.create("sans-serif-medium", Typeface.NORMAL)
    val numbers = ScanFilterText(resources.configuration.locales[0] ?: Locale.getDefault())
    val fields = mutableListOf<EditText>()
    val titles = mutableListOf<View>()
    val strips = mutableListOf<ScanRange>()
    val body = sheet.body.apply { setPadding(d(20), 0, d(20), d(24)) }

    fun bound(title: Int, labelId: Int, percent: Boolean, value: Double?): View {
        val label = label(getString(labelId), 13, palette.muted)
        val edit = field("").apply {
            id = View.generateViewId()
            label.labelFor = id
            // Preserve pasted decimal separators and negative futures prices.
            setRawInputType(InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_SIGNED or
                InputType.TYPE_NUMBER_FLAG_DECIMAL)
            imeOptions = EditorInfo.IME_ACTION_NEXT or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            hint = getString(R.string.screener_any)
            contentDescription = getString(title)
            background = null
            pad(0)
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            typeface = context.inter()
            fontFeatureSettings = "tnum"
            includeFontPadding = false
            textSize = 16f
            setText(numbers.display(value))
            setSelectAllOnFocus(true)
            setOnFocusChangeListener { _, focused ->
                label.setTextColor(if (focused) palette.text else palette.muted)
            }
        }
        fields.add(edit)
        return box().apply {
            pad(14)
            append(label)
            append(edit, 1f)
            if (percent) append(label("%", 14, palette.muted).apply {
                setPaddingRelative(d(2), 0, 0, 0)
                visibility = if (edit.text.isEmpty()) View.GONE else View.VISIBLE
                edit.changes { visibility = if (it.isEmpty()) View.GONE else View.VISIBLE }
            })
            setOnClickListener {
                edit.requestFocus()
                getSystemService(android.view.inputmethod.InputMethodManager::class.java)
                    .showSoftInput(edit, 0)
            }
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        }
    }

    fun range(caption: Int, samples: List<Double>, unit: String?, percent: Boolean, low: View, high: View) {
        val heading = box().apply {
            append(label(getString(caption), 16).apply {
                typeface = medium
                letterSpacing = -.012f
                androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
            }, 1f)
            if (!unit.isNullOrBlank()) append(label(unit, 13, palette.muted))
        }
        titles.add(heading)
        body.append(heading)
        val strip = ScanRange(this, numbers, fields[fields.lastIndex - 1], fields.last(), samples, percent)
        strips.add(strip)
        body.append(strip)
        body.append(box().apply {
            background = surface(palette.fill, 13)
            append(low, 1f)
            addView(View(context).apply { setBackgroundColor(palette.edge) }, 1, d(22))
            append(high, 1f)
        })
    }
    // A pending batch can still introduce a different listing currency.
    val currency = if (scan.running) null else scan.currency
    range(R.string.screener_price, if (currency.isNullOrBlank()) emptyList() else scan.prices, currency, false,
        bound(R.string.screener_min_price, R.string.screener_min, false, current.minPrice),
        bound(R.string.screener_max_price, R.string.screener_max, false, current.maxPrice))
    range(R.string.screener_change, scan.moves, null, true,
        bound(R.string.screener_min_change, R.string.screener_min, true, current.minChange),
        bound(R.string.screener_max_change, R.string.screener_max, true, current.maxChange))

    fun submit() {
        val result = numbers.read(fields.map { it.text.toString() }) { index ->
            fields[index].apply {
                requestFocus()
                error = getString(R.string.screener_invalid)
                selectAll()
            }
        } ?: return
        sheet.close()
        applyFilters(result)
    }
    fields.zipWithNext { edit, next -> edit.nextFocusForwardId = next.id }
    fields.last().apply {
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setOnEditorActionListener { _, action, _ ->
            (action == EditorInfo.IME_ACTION_DONE).also { done -> if (done) submit() }
        }
    }
    val clear = label(getString(R.string.screener_clear), 16, palette.muted).fit().apply {
        action {
            fields.forEach { it.text.clear() }
            sheet.top()
        }
    }
    fun update() {
        clear.isEnabled = fields.any { it.text.isNotEmpty() }
        clear.setTextColor(palette.muted)
        clear.alpha = if (clear.isEnabled) 1f else .62f
    }
    fields.forEach { edit ->
        edit.changes {
            fields.firstOrNull { it.error != null }?.error = null
            update()
        }
    }
    update()
    toolbar.append(clear, 1f)
    toolbar.append(label(title, 17).fit(12, 17).apply {
        gravity = Gravity.CENTER
        typeface = medium
        letterSpacing = -.015f
        androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
    }, 1.25f)
    toolbar.append(label(getString(R.string.screener_apply), 16).fit().apply {
        typeface = medium
        gravity = Gravity.END or Gravity.CENTER_VERTICAL
        action { submit() }
    }, 1f)
    sheet.onCompactHeight = { short ->
        strips.forEach { it.visibility = if (short) View.GONE else View.VISIBLE }
        titles.forEachIndexed { index, row ->
            val space = if (short) 6 else if (index == 0) 14 else 26
            row.setPadding(0, d(space), 0, d(if (short) 3 else 6))
        }
    }
    sheet.show()
}
