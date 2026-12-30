package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.Dialog
import android.content.Context
import android.graphics.Color
import androidx.core.graphics.drawable.toDrawable
import androidx.core.view.WindowCompat
import android.os.Build
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.Window
import android.view.WindowInsets
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ScrollView
import com.sublogik.localcharts.R

@Suppress("DEPRECATION")
internal fun View.fitSystemBars() {
    setOnApplyWindowInsetsListener { v, insets ->
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            val edges = insets.getInsets(WindowInsets.Type.systemBars() or
                WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
            v.setPadding(edges.left, edges.top, edges.right, edges.bottom)
        } else {
            v.setPadding(insets.systemWindowInsetLeft, insets.systemWindowInsetTop,
                insets.systemWindowInsetRight, insets.systemWindowInsetBottom)
        }
        insets
    }
}

internal fun Context.section(title: String) = label(title, 13, palette.muted, true).apply { pad(16, 12) }

internal fun Context.description(body: String) = label(body, 14, palette.muted).apply {
    setLineSpacing(3f * dp, 1f)
    pad(16, 10)
}

internal fun Context.field(placeholder: String, numeric: Boolean = false) = EditText(this).apply {
    hint = placeholder
    setSingleLine()
    inputType = if (numeric) InputType.TYPE_CLASS_NUMBER else InputType.TYPE_CLASS_TEXT or
        InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or InputType.TYPE_TEXT_FLAG_CAP_CHARACTERS
    imeOptions = if (numeric) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_SEARCH
    setTextColor(palette.text)
    setHintTextColor(palette.muted)
    textSize = 16f
    background = surface(palette.fill, 9)
    pad(12, 8)
    minimumHeight = d(48)
}

internal fun EditText.changes(callback: (String) -> Unit) {
    addTextChangedListener(object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, start: Int, count: Int, after: Int) {}
        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {}
        override fun afterTextChanged(s: Editable?) { callback(s?.toString().orEmpty()) }
    })
}

internal fun Context.scroll(content: View) = ScrollView(this).apply {
    isFillViewport = false
    overScrollMode = View.OVER_SCROLL_IF_CONTENT_SCROLLS
    addView(content, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
}

internal fun Context.row(name: String, detail: String? = null, image: Int? = null, click: (() -> Unit)? = null) =
    box().apply {
        minimumHeight = d(54)
        pad(16, 8)
        append(box(true).apply {
            append(label(name, 15, strong = true))
            if (!detail.isNullOrBlank()) append(label(detail, 13, palette.muted).apply { setPaddingRelative(0, d(4), d(8), 0) })
        }, 1f)
        if (image != null) {
            append(android.widget.ImageView(this@row).apply {
                setImageResource(image)
                imageTintList = android.content.res.ColorStateList.valueOf(palette.muted)
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            })
        }
        if (click != null) action(click = click)
    }

/** The row exposes the same choice to TalkBack that the check mark shows. */
internal fun Context.choiceRow(name: String, selected: Boolean, detail: String? = null, click: () -> Unit) =
    row(name, detail, if (selected) R.drawable.lc_check else null, click).apply { isSelected = selected }

/** Fixed header and action area surround a single scrolling region. */
internal class Panel(private val activity: Activity, title: String) {
    private val dialog = Dialog(activity, activity.panelTheme)
    val header = activity.box(true)
    val body = activity.box(true)
    val footer = activity.box(true)

    init {
        with(activity) {
            val outer = FrameLayout(this).apply {
                setBackgroundColor(palette.base)
                fitSystemBars()
            }
            val shell = box(true)
            shell.append(box().apply {
                append(icon(R.drawable.lc_back, getString(R.string.back)) { close() })
                append(label(title, 19, strong = true).apply { pad(4, 12) }, 1f)
            })
            shell.line()
            shell.append(header)
            shell.append(scroll(body), weight = 1f)
            shell.append(footer)
            val maxWidth = minOf(resources.displayMetrics.widthPixels, d(680))
            outer.addView(shell, FrameLayout.LayoutParams(maxWidth, -1, Gravity.CENTER_HORIZONTAL))
            dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
            dialog.setContentView(outer)
            dialog.window?.apply {
                matchBars(activity.palette)
                setBackgroundDrawable(Color.TRANSPARENT.toDrawable())
                if (Build.VERSION.SDK_INT >= 30) WindowCompat.setDecorFitsSystemWindows(this, false)
                else legacyResize(this, 0)
            }
        }
    }

    fun privateInput(enabled: Boolean) {
        if (enabled) dialog.window?.addFlags(WindowManager.LayoutParams.FLAG_SECURE)
        else dialog.window?.clearFlags(WindowManager.LayoutParams.FLAG_SECURE)
    }

    fun show(focus: EditText? = null) {
        dialog.show()
        dialog.window?.setLayout(-1, -1)
        if (focus != null) {
            focus.requestFocus()
            focus.post {
                if (focus.hasWindowFocus()) {
                    activity.getSystemService(android.view.inputmethod.InputMethodManager::class.java)
                        .showSoftInput(focus, 0)
                }
            }
            dialog.window?.let {
                val mode = WindowManager.LayoutParams.SOFT_INPUT_STATE_ALWAYS_VISIBLE
                if (Build.VERSION.SDK_INT < 30) legacyResize(it, mode) else it.setSoftInputMode(mode)
            }
        }
    }

    /** API 26–29 lack IME insets and use framework resizing. */
    @Suppress("DEPRECATION")
    private fun legacyResize(window: Window, state: Int) {
        window.setSoftInputMode(state or WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
    }

    fun onClose(done: () -> Unit) = dialog.setOnDismissListener { done() }
    fun close() = dialog.dismiss()
}

internal val Context.panelTheme get() = if (palette.dark) R.style.AppTheme else R.style.AppTheme_Light

internal fun Window.matchBars(palette: Palette) {
    WindowCompat.getInsetsController(this, decorView).apply {
        isAppearanceLightStatusBars = !palette.dark
        isAppearanceLightNavigationBars = !palette.dark
    }
}
