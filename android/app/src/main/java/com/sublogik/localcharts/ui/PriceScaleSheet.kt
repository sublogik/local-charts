package com.sublogik.localcharts.ui

import android.app.Activity
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.model.ChartOptions
import com.sublogik.localcharts.model.HandPreference
import com.sublogik.localcharts.model.PriceScaleMode

internal fun Activity.scaleSheet(store: MobileState, chart: ChartView, changed: (ChartOptions) -> Unit) {
    val sheet = BottomSheet(this, getString(R.string.price_scale))
    val body = sheet.body
    var current = store.options
    fun save(options: ChartOptions) {
        current = options
        store.options = options
        changed(options)
    }
    if (chart.isShown) body.append(toggle(getString(R.string.auto), chart.viewport.auto, chart::setAuto).apply {
        pad(12)
        tooltipText = getString(R.string.auto_hint)
    })
    if (chart.isShown && chart.viewport.effectiveMode != current.mode) {
        body.append(description(getString(R.string.linear_fallback)))
    }
    for (mode in PriceScaleMode.entries) {
        val title = when (mode) {
            PriceScaleMode.REGULAR -> R.string.scale_regular
            PriceScaleMode.PERCENT -> R.string.scale_percent
            PriceScaleMode.INDEXED_100 -> R.string.scale_index
            PriceScaleMode.LOGARITHMIC -> R.string.scale_log
        }
        body.append(choiceRow(getString(title), mode == current.mode) {
            save(current.copy(mode = mode))
            sheet.close()
        })
    }
    body.line()
    body.append(toggle(getString(R.string.invert_scale), current.inverted) {
        save(current.copy(inverted = it))
    }.apply { pad(12) })
    body.append(toggle(getString(R.string.price_only), current.scalePriceOnly) {
        save(current.copy(scalePriceOnly = it))
    }.apply { pad(12) })
    body.append(toggle(getString(R.string.left_handed), store.handPreference == HandPreference.LEFT) {
        store.handPreference = if (it) HandPreference.LEFT else HandPreference.RIGHT
        sheet.close()
        recreate()
    }.apply { pad(12) })
    sheet.show()
}
