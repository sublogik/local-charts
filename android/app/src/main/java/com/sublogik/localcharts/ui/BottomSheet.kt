package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.Dialog
import android.graphics.Color
import android.widget.EditText
import android.os.Build
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import androidx.core.graphics.drawable.toDrawable
import androidx.core.view.WindowCompat
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.LifecycleOwner
import com.sublogik.localcharts.R

/** Only the grip/header drags the sheet. Scrolling a long form never closes it. */
internal class BottomSheet(
    private val host: Activity, title: String, private val fraction: Float = .62f,
    scrollHeader: Boolean = false, private val fitContent: Boolean = false,
    toolbar: View? = null, secure: Boolean = false
) : DefaultLifecycleObserver {
    private val dialog = Dialog(host, host.panelTheme)
    val header = host.box(true)
    val body = host.box(true)
    private val card = host.box(true)
    var onCompactHeight: ((Boolean) -> Unit)? = null
    private var compact: Boolean? = null
    private val contents = if (scrollHeader) host.box(true).apply { append(header); append(body) } else body
    private val scroller = host.scroll(contents).apply { isVerticalScrollBarEnabled = false }
    private var dismissed: (() -> Unit)? = null
    private var closed = false

    fun reveal(view: View) = scroller.smoothScrollTo(0, view.top)
    fun top() = scroller.scrollTo(0, 0)
    fun onScroll(changed: () -> Unit) = scroller.setOnScrollChangeListener { _, _, _, _, _ -> changed() }
    fun onClose(action: () -> Unit) { dismissed = action }

    override fun onDestroy(owner: LifecycleOwner) = close()

    private fun release() {
        if (closed) return
        closed = true
        (host as? LifecycleOwner)?.lifecycle?.removeObserver(this)
        dismissed?.invoke()
        dismissed = null
    }

    init {
        with(host) {
            // Insets can change without a change in window bounds (notably the IME).
            // Size from the current safe area during measurement, including the shadow.
            val backdrop = object : FrameLayout(host) {
                override fun onMeasure(widthMeasureSpec: Int, heightMeasureSpec: Int) {
                    val params = getChildAt(0).layoutParams
                    val width = MeasureSpec.getSize(widthMeasureSpec) - paddingLeft - paddingRight
                    val available = MeasureSpec.getSize(heightMeasureSpec) - paddingTop - paddingBottom
                    val short = available < d(360)
                    if (compact != short) {
                        compact = short
                        onCompactHeight?.invoke(short)
                    }
                    params.width = minOf(d(520), width.coerceAtLeast(0)) + d(24)
                    val limit = (available.coerceAtLeast(0) * if (available < d(500)) 1f else fraction).toInt() + d(8)
                    // Short pickers hug their rows. Tall ones scroll below the pinned title.
                    if (fitContent) {
                        params.height = FrameLayout.LayoutParams.WRAP_CONTENT
                        (params as FrameLayout.LayoutParams).topMargin = (available - limit).coerceAtLeast(0)
                    } else {
                        params.height = limit
                    }
                    super.onMeasure(widthMeasureSpec, heightMeasureSpec)
                }
            }.apply {
                fitSystemBars()
                setBackgroundColor(0x77000000)
                setOnClickListener { close() }
                importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            }
            val colors = palette
            card.background = plate(colors.floating, 28, colors.edge).apply {
                cornerRadii = FloatArray(8) { if (it < 4) 28 * dp else 0f }
            }
            card.isClickable = true
            card.importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO
            val handle = box(true)
            handle.addView(View(this).apply { background = surface(colors.edge, 2) },
                LinearLayout.LayoutParams(d(38), d(4)).apply { gravity = Gravity.CENTER; topMargin = d(10) })
            handle.append(toolbar ?: box().apply {
                setPaddingRelative(d(18), 0, d(8), 0)
                append(label(title, 21).apply {
                    typeface = context.inter(strong = true)
                    letterSpacing = -.025f
                    maxLines = if (compactHeight) 1 else 2
                    ellipsize = android.text.TextUtils.TruncateAt.END
                    androidx.core.view.ViewCompat.setAccessibilityHeading(this, true)
                }, 1f)
                append(icon(R.drawable.lc_close, getString(R.string.close_label)) { close() })
            })
            val holder = lift(card, dock = true)
            var down = 0f
            // A custom toolbar may replace the standard close button.
            if (toolbar != null) {
                // A second contact must cancel the live range gesture, even
                // when it lands on Apply, another range, or the backdrop.
                for (group in listOf(backdrop, holder, card, handle, scroller, body)) {
                    group.isMotionEventSplittingEnabled = false
                }
                androidx.core.view.ViewCompat.addAccessibilityAction(handle, getString(R.string.close_label)) { _, _ ->
                    close()
                    true
                }
            }
            @android.annotation.SuppressLint("ClickableViewAccessibility")
            handle.setOnTouchListener { _, event ->
                when (event.actionMasked) {
                    MotionEvent.ACTION_DOWN -> down = event.rawY
                    MotionEvent.ACTION_MOVE -> holder.translationY = (event.rawY - down).coerceAtLeast(0f)
                    MotionEvent.ACTION_UP -> if (holder.translationY > d(64)) close() else holder.translationY = 0f
                    MotionEvent.ACTION_CANCEL -> holder.translationY = 0f
                }
                true
            }
            card.append(handle)
            if (!scrollHeader) card.append(header)
            card.append(scroller, 1f)
            card.layoutParams = (card.layoutParams as FrameLayout.LayoutParams).apply {
                height = if (fitContent) FrameLayout.LayoutParams.WRAP_CONTENT else -1
                bottomMargin = 0
            }
            backdrop.addView(holder, FrameLayout.LayoutParams(-1, -1, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL))
            dialog.setContentView(backdrop)
            dialog.window?.apply {
                if (secure) addFlags(WindowManager.LayoutParams.FLAG_SECURE)
                setBackgroundDrawable(Color.TRANSPARENT.toDrawable())
                matchBars(colors)
                if (Build.VERSION.SDK_INT >= 30) WindowCompat.setDecorFitsSystemWindows(this, false)
                else {
                    @Suppress("DEPRECATION")
                    setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
                }
            }
        }
    }

    fun show(focus: EditText? = null) {
        (host as? LifecycleOwner)?.lifecycle?.addObserver(this)
        dialog.setOnDismissListener { release() }
        dialog.show()
        dialog.window?.setLayout(-1, -1)
        if (focus != null) {
            focus.requestFocus()
            dialog.window?.let { window ->
                WindowCompat.getInsetsController(window, focus).show(androidx.core.view.WindowInsetsCompat.Type.ime())
            }
        }
    }

    fun close() {
        dialog.dismiss()
        release()
    }
}
