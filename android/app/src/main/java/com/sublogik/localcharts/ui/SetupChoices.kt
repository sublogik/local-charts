package com.sublogik.localcharts.ui

import android.content.Context
import android.content.res.ColorStateList
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import com.sublogik.localcharts.R
import com.sublogik.localcharts.model.Instrument

/** Home's shortcuts open the same search and pairing flows as the rest of the app. */
internal fun Context.setupChoices(
    publicFeed: (String) -> Unit,
    computer: () -> Unit,
    sync: () -> Unit
): View {
    val compact = resources.configuration.screenWidthDp < 350
    val inset = if (compact) 10 else 14
    val mark = if (compact) 24 else 28
    val gap = if (compact) 10 else 14

    fun image(drawable: Int, tint: Int, size: Int) = ImageView(this).apply {
        setImageResource(drawable)
        imageTintList = ColorStateList.valueOf(tint)
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
        layoutParams = LinearLayout.LayoutParams(d(size), d(size))
    }

    val stacked = resources.configuration.fontScale > 1.25f
    fun choice(name: String, detail: Int, icon: Int, color: Int, tap: () -> Unit) = box(stacked).apply {
        pad(inset, 13)
        minimumHeight = d(68)
        action(click = tap)
        val heading = if (stacked) box() else this
        val description = label(getString(detail), 13, palette.muted).apply {
            setPaddingRelative(0, d(if (stacked) 7 else 4), 0, 0)
            setLineSpacing(2f * dp, 1f)
        }
        heading.addView(image(icon, color, mark))
        heading.append(box(true).apply {
            setPaddingRelative(d(gap), 0, d(8), 0)
            append(label(name, 16, strong = true).apply { letterSpacing = -.012f })
            if (!stacked) append(description)
        }, 1f)
        heading.addView(image(R.drawable.lc_forward, palette.muted, 16))
        if (stacked) {
            append(heading)
            append(description)
        }
    }

    fun group() = box(true).apply {
        background = plate(palette.panel, 18)
        clipToOutline = true
    }
    fun LinearLayout.divider() {
        addView(View(context).apply { setBackgroundColor(palette.line) },
            LinearLayout.LayoutParams(-1, if (palette.outdoor) d(1) else 1).apply {
                marginStart = d(if (stacked) inset else inset + mark + gap)
                marginEnd = d(inset)
            })
    }

    val providers = group().apply {
        append(choice(feedLabel(Instrument.YAHOO), R.string.first_yahoo,
            R.drawable.lc_feed_yahoo, palette.yahoo) { publicFeed(Instrument.YAHOO) })
        divider()
        append(choice(feedLabel(Instrument.BINANCE), R.string.first_binance,
            R.drawable.lc_feed_binance, palette.binance) { publicFeed(Instrument.BINANCE) })
        divider()
        append(choice(feedLabel(Instrument.IBKR), R.string.first_ibkr_desktop,
            R.drawable.lc_feed_ibkr, palette.ibkr, computer))
    }
    return box(true).apply {
        pad(if (compact) 10 else 14)
        append(label(getString(R.string.first_change), 13, palette.muted).apply {
            setPaddingRelative(d(4), 0, d(4), d(13))
            setLineSpacing(2f * dp, 1f)
        })
        append(providers)
        addView(group().apply {
            append(choice(getString(R.string.sync_devices), R.string.sync_detail,
                R.drawable.lc_devices, palette.text, sync))
        }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = d(12) })
    }
}
