package com.sublogik.localcharts.ui

import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Typeface
import androidx.core.graphics.drawable.toDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.widget.CheckBox
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import kotlin.math.roundToInt

internal val Context.palette: Palette
    get() = (this as? com.sublogik.localcharts.MainActivity)?.colors ?: defaultPalette

private val defaultPalette = Palette(ThemeMode.DARK, night = true, colorBlindSafe = false)

internal val Context.screenClass get() = resources.configuration.let {
    ScreenClass.resolve(it.screenWidthDp, it.screenHeightDp)
}

internal fun View.tick() = performHapticFeedback(android.view.HapticFeedbackConstants.CLOCK_TICK)

internal val Context.dp: Float get() = resources.displayMetrics.density
internal fun Context.d(n: Int) = (n * dp).roundToInt()
internal fun Context.box(vertical: Boolean = false) = LinearLayout(this).apply {
    orientation = if (vertical) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
    gravity = if (vertical) Gravity.START else Gravity.CENTER_VERTICAL
}
internal fun View.pad(h: Int, v: Int = 0) {
    setPadding(context.d(h), context.d(v), context.d(h), context.d(v))
}
internal fun LinearLayout.append(v: View, weight: Float = 0f, fill: Boolean = false) {
    val vertical = orientation == LinearLayout.VERTICAL
    val match = ViewGroup.LayoutParams.MATCH_PARENT
    val wrap = ViewGroup.LayoutParams.WRAP_CONTENT
    val width = if (!vertical && weight > 0) 0 else if (vertical || fill) match else wrap
    val height = if (vertical && weight > 0) 0 else if (!vertical && fill) match else wrap
    addView(v, LinearLayout.LayoutParams(width, height, weight))
}
internal fun LinearLayout.line() {
    addView(View(context).apply { setBackgroundColor(context.palette.line) },
        LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, if (context.palette.outdoor) (1.25f * context.dp).roundToInt() else 1))
}

// Text drawn onto a canvas does not inherit the typeface from the app theme.
internal fun Context.inter(strong: Boolean = false): Typeface {
    val regular = resources.getFont(com.sublogik.localcharts.R.font.inter_regular)
    return if (strong) Typeface.create(regular, Typeface.BOLD) else regular
}

internal fun Context.label(caption: CharSequence = "", size: Int = 14, color: Int = palette.text, strong: Boolean = false) =
    TextView(this).apply {
        text = caption
        textSize = size.toFloat()
        setTextColor(color)
        typeface = context.inter(strong)
        includeFontPadding = false
        gravity = Gravity.CENTER_VERTICAL
        fontFeatureSettings = "tnum"
    }

internal fun Context.surface(color: Int, radius: Int = 0) =
    GradientDrawable().apply { setColor(color); cornerRadius = radius * dp }

internal fun View.action(description: String? = null, color: Int = 0, click: () -> Unit) {
    val mask = if (color == 0) (-1).toDrawable() else context.surface(-1, 8)
    background = RippleDrawable(ColorStateList.valueOf(context.palette.ripple),
        if (color == 0) null else context.surface(color, 8), mask)
    minimumHeight = maxOf(minimumHeight, context.d(48))
    minimumWidth = maxOf(minimumWidth, context.d(48))
    if (description != null) {
        contentDescription = description
        tooltipText = description
    }
    isFocusable = true
    setOnClickListener { click() }
}

internal fun Context.button(caption: String, primary: Boolean = false, click: () -> Unit) =
    label(caption, 14, if (primary) palette.inverseText else palette.text, true).apply {
        gravity = Gravity.CENTER
        pad(12, 6)
        action(color = if (primary) palette.text else 0, click = click)
    }

internal fun Context.icon(image: Int, description: String, click: () -> Unit) = ImageView(this).apply {
    setImageResource(image)
    imageTintList = ColorStateList.valueOf(palette.text)
    scaleType = ImageView.ScaleType.CENTER
    action(description, click = click)
}

internal fun Context.toggle(caption: String, value: Boolean, change: (Boolean) -> Unit) =
    CheckBox(this).apply {
        text = caption
        textSize = 15f
        setTextColor(palette.text)
        minimumHeight = d(48)
        isChecked = value
        setOnCheckedChangeListener { _, checked -> change(checked) }
    }

internal val Context.useRail get() = screenClass.rail > 0
internal val Context.compactHeight get() = screenClass == ScreenClass.LANDSCAPE
internal val Context.narrowActions get() = resources.configuration.let {
    (it.screenWidthDp - screenClass.rail) / it.fontScale < 350
}

/** Keep the whole translated action name for TalkBack when only the icon fits. */
internal fun TextView.actionLabel(label: Int, image: Int, ink: Int) {
    val title = context.getString(label)
    setTextColor(ink)
    if (!context.narrowActions) {
        text = title
        return
    }
    text = ""
    contentDescription = title
    tooltipText = title
    setCompoundDrawablesRelativeWithIntrinsicBounds(image, 0, 0, 0)
    compoundDrawableTintList = ColorStateList.valueOf(ink)
    pad(13)
}

internal fun Context.plate(color: Int, radius: Int, edge: Int = palette.line) =
    surface(color, radius).apply { setStroke(if (palette.outdoor) d(1) else 1, edge) }

/** The blur is baked into a nine-patch. Only its straight edges stretch. */
internal fun Context.lift(content: View, dock: Boolean = false) = android.widget.FrameLayout(this).apply {
    val gap = if (dock) 12 else 10
    background = getDrawable(if (dock) com.sublogik.localcharts.R.drawable.lc_tray_shadow
        else com.sublogik.localcharts.R.drawable.lc_card_shadow)?.mutate()?.apply {
        alpha = if (palette.outdoor) 48 else if (palette.dark) 255 else 85
    }
    setPadding(0, 0, 0, 0)
    addView(content, android.widget.FrameLayout.LayoutParams(-1, -2).apply {
        setMargins(d(gap), d(gap - 4), d(gap), d(gap + 4))
    })
}

internal fun Context.mark(ticker: String, size: Int = 34) = label(size = size * 54 / 100, strong = true).apply {
    gravity = Gravity.CENTER
    typeface = context.inter(strong = true)
    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
    width = d(size)
    height = d(size)
    setAutoSizeTextTypeUniformWithConfiguration(10, size * 54 / 100, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
    setTextColor(palette.markInk)
    setMark(ticker)
}

internal fun Palette.markColor(ticker: String) = marks[Math.floorMod(ticker.hashCode(), marks.size)] or (0xff shl 24)
internal fun monogram(ticker: String) = (ticker.firstOrNull { it.isLetterOrDigit() } ?: '·').uppercase()

internal fun TextView.setMark(ticker: String) {
    val color = context.palette.markColor(ticker)
    text = monogram(ticker)
    val circle = background as? GradientDrawable
    if (circle != null) circle.setColor(color) else background = context.plate(color, 50, 0x20151515)
}

internal fun TextView.single() = apply {
    setSingleLine()
    ellipsize = android.text.TextUtils.TruncateAt.END
}

/** Full text stays available to accessibility services even in a narrow column. */
internal fun TextView.fit(min: Int = 11, max: Int = 16) = single().apply {
    setHorizontallyScrolling(false)
    setAutoSizeTextTypeUniformWithConfiguration(min, max, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
}

internal fun Context.pageTitle(title: String) = label(title, 26).apply {
    typeface = context.inter(strong = true)
    letterSpacing = -.035f
    minimumHeight = d(60)
    setPaddingRelative(d(18), d(6), d(4), d(6))
    androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
}

internal fun Context.tabs(names: List<String>, selected: Int, change: (Int) -> Unit) =
    android.widget.HorizontalScrollView(this).apply {
        isHorizontalScrollBarEnabled = false
        val strip = box()
        names.forEachIndexed { i, title ->
            val on = i == selected
            val tab = label(title, 14, if (on) palette.text else palette.muted, strong = true).apply {
                gravity = Gravity.CENTER
                pad(4, 6)
                action { if (!isSelected) change(i) }
                isSelected = on
                if (on) foreground = android.graphics.drawable.InsetDrawable(
                    surface(palette.text, 2), 0, 0, 0, 0
                ).let { bar ->
                    android.graphics.drawable.LayerDrawable(arrayOf(bar)).apply {
                        setLayerHeight(0, d(3))
                        setLayerGravity(0, Gravity.BOTTOM or Gravity.FILL_HORIZONTAL)
                    }
                }
            }
            strip.addView(tab, LinearLayout.LayoutParams(-2, -2).apply { marginEnd = d(12) })
            if (on) tab.addOnLayoutChangeListener { v, _, _, _, _, _, _, _, _ ->
                if (v.right > width || v.left < scrollX) scrollTo(v.left - d(8), 0)
            }
        }
        addView(strip)
    }
