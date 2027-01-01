package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.content.pm.PackageManager
import android.os.SystemClock
import android.text.InputType
import android.text.format.DateUtils
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.core.net.toUri
import com.sublogik.localcharts.R
import com.sublogik.localcharts.link.ConnectionStage
import com.sublogik.localcharts.link.LinkDiagnosis
import com.sublogik.localcharts.link.LinkDiagnostics
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Pairing
import com.sublogik.localcharts.link.PairingCode
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.link.StepState
import com.sublogik.localcharts.link.tailnet.TailnetNode

/** Adds the PC, says how it is reached, and holds the Tailscale sign-in. */
internal class LinkPanel(
    private val host: Activity, private val pc: PcCharts,
    /** Asks for the camera and answers whether it may be used. */
    private val askCamera: ((Boolean) -> Unit) -> Unit, private val dismissed: () -> Unit
) {
    private enum class Page { HOME, SCAN, TYPE }

    private val panel = Panel(host, host.getString(R.string.link_title))
    private var page = Page.HOME
    private var problem = 0
    private var closed = false
    private var drawn: Any? = null
    private var scanner: ScanView? = null
    private var countdown: TextView? = null
    private val update = ::render
    private val tick = object : Runnable {
        override fun run() {
            val left = pc.view.pairing?.takeIf { it.result == null } ?: return
            val seconds = ((left.until - SystemClock.elapsedRealtime()) / 1000).coerceAtLeast(0)
            countdown?.text = host.getString(R.string.link_waiting, DateUtils.formatElapsedTime(seconds))
            countdown?.postDelayed(this, 1000)
        }
    }

    fun show() {
        pc.watch(update)
        pc.hold(true)
        pc.tailnet.browse = ::browse
        panel.onClose {
            closed = true
            pc.unwatch(update)
            pc.hold(false)
            pc.tailnet.browse = {}
            scanner?.close()
            if (pc.view.pairing?.result != null && !host.isChangingConfigurations) pc.cancelPairing()
            dismissed()
        }
        render()
        panel.show()
    }

    fun close() = panel.close()

    private fun browse(url: String) {
        try { host.startActivity(Intent(Intent.ACTION_VIEW, url.toUri()).addCategory(Intent.CATEGORY_BROWSABLE)) }
        catch (_: ActivityNotFoundException) { Toast.makeText(host, url, Toast.LENGTH_LONG).show() }
    }

    private fun go(next: Page) {
        page = next
        problem = 0
        drawn = null
        render()
    }

    private fun scan() {
        if (pc.view.pairing != null) pc.cancelPairing()
        askCamera { allowed ->
            if (closed) return@askCamera
            if (allowed) go(Page.SCAN) else {
                go(Page.TYPE)
                problem = R.string.link_camera
                drawn = null
                render()
            }
        }
    }

    private fun type() {
        if (pc.view.pairing != null) pc.cancelPairing()
        go(Page.TYPE)
    }

    /** True when [text] was a code, which is then tried. */
    private fun take(text: String): Boolean {
        val next = when (val read = PairingCode.read(text)) {
            is PairingCode.Read.Good -> {
                go(Page.HOME)
                pc.pair(read.code)
                return true
            }
            PairingCode.Read.Foreign -> R.string.link_foreign
            PairingCode.Read.Damaged -> R.string.link_damaged
            PairingCode.Read.Newer -> R.string.link_newer
        }
        if (problem != next) {
            problem = next
            warn()
        }
        return false
    }

    private var warning: TextView? = null
    private fun warn() {
        warning?.visibility = if (problem == 0) View.GONE else View.VISIBLE
        if (problem != 0) warning?.setText(problem)
    }

    private fun render() {
        if (closed || host.isFinishing || host.isDestroyed) return
        val view = pc.view
        // Moving to another state redraws the page. A field in use or a running camera is left alone.
        val now: Any = if (page == Page.HOME) listOf(view.phase, view.paired, view.trouble, view.tailscale,
            view.verifying, view.identityMismatch, view.hasLocalRoute, view.hasRemoteRoute,
            view.pairing?.check, view.pairing?.sent, view.pairing?.result, view.otherAccount, pc.tailnet.current) else page
        if (now == drawn) return
        drawn = now
        scanner?.close()
        scanner = null
        countdown = null
        warning = null
        panel.header.removeAllViews()
        panel.body.removeAllViews()
        panel.footer.removeAllViews()
        panel.privateInput(page != Page.HOME)
        when (page) {
            Page.SCAN -> scanPage()
            Page.TYPE -> typePage()
            Page.HOME -> homePage()
        }
    }

    private fun LinearLayout.advice() = with(host) {
        warning = label(size = 14, color = host.palette.amber).apply { pad(16, 10) }
        append(warning!!)
        warn()
    }

    private fun scanPage() = with(host) {
        panel.header.append(description(getString(R.string.link_point)))
        val side = minOf(resources.displayMetrics.widthPixels, d(480)) - d(32)
        val high = minOf(side, (resources.displayMetrics.heightPixels * .5f).toInt())
        val view = ScanView(host, { take(it) }) {
            Toast.makeText(host, R.string.link_camera, Toast.LENGTH_LONG).show()
            go(Page.TYPE)
        }
        scanner = view
        view.contentDescription = getString(R.string.link_point)
        panel.body.addView(view, LinearLayout.LayoutParams(-1, high).apply { setMargins(d(16), d(8), d(16), d(8)) })
        panel.body.advice()
        panel.body.append(button(getString(R.string.link_type)) { go(Page.TYPE) })
        panel.body.append(button(getString(R.string.cancel)) { go(Page.HOME) })
    }

    private fun typePage() = with(host) {
        panel.body.append(description(getString(R.string.link_steps)))
        val code: EditText = field(getString(R.string.link_code)).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
                InputType.TYPE_TEXT_VARIATION_VISIBLE_PASSWORD
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            isSaveEnabled = false
            importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
            contentDescription = getString(R.string.link_code)
            setOnEditorActionListener { _, action, _ -> action == EditorInfo.IME_ACTION_DONE && !take(text.toString()) }
        }
        panel.body.append(box(true).apply { pad(16, 6); append(code) })
        panel.body.advice()
        code.changes { problem = 0; warn() }
        panel.body.append(button(getString(R.string.cancel)) { go(Page.HOME) })
        panel.footer.pad(16, 8)
        panel.footer.append(button(getString(R.string.link_use), true) { take(code.text.toString()) })
        code.requestFocus()
        code.post { getSystemService(InputMethodManager::class.java).showSoftInput(code, 0) }
    }

    private fun homePage() {
        val view = pc.view
        val pairing = view.pairing
        when {
            pairing != null && pairing.result == null -> waiting(pairing)
            pairing != null -> result(pairing)
            view.paired -> paired()
            else -> start()
        }
        // While the number is compared there is one thing to do.
        if (pairing == null || pairing.result == Pairing.Result.UNREACHABLE || view.paired && pairing.result != null) {
            panel.body.line()
            tailscale()
        }
    }

    private fun ways() = with(host) {
        if (packageManager.hasSystemFeature(PackageManager.FEATURE_CAMERA_ANY)) {
            panel.body.append(row(getString(if (pc.view.paired) R.string.link_scan_new else R.string.link_scan),
                image = R.drawable.lc_forward, click = ::scan))
            panel.body.line()
        }
        panel.body.append(row(getString(R.string.link_type), image = R.drawable.lc_forward, click = ::type))
    }

    private fun start() = with(host) {
        panel.body.append(description(getString(R.string.link_local_primary)))
        panel.body.append(description(getString(R.string.link_ibkr_desktop_req)))
        panel.body.append(description(getString(R.string.link_steps)))
        ways()
    }

    private fun waiting(pairing: Pairing) = with(host) {
        if (!pairing.sent) {
            panel.body.append(label(getString(R.string.link_connecting), 17, strong = true).apply { pad(16, 28) })
            panel.body.append(button(getString(R.string.cancel)) { pc.cancelPairing() })
            return@with
        }
        panel.body.append(label(pairing.check, 40, strong = true).apply {
            gravity = Gravity.CENTER
            pad(16, 28)
            // Read as single digits, the way it is compared.
            contentDescription = pairing.check.filter(Char::isDigit).toList().joinToString(" ")
            // The user is at the PC now. A screen that goes off would end the request.
            keepScreenOn = true
        })
        panel.body.append(description(getString(R.string.link_number)))
        countdown = label(size = 14, color = host.palette.muted).apply { pad(16, 10) }
        panel.body.append(countdown!!)
        tick.run()
        panel.body.append(button(getString(R.string.cancel)) { pc.cancelPairing() })
    }

    private fun result(pairing: Pairing) = with(host) {
        val done = pairing.result == Pairing.Result.DONE
        panel.body.append(label(getString(when (pairing.result) {
            Pairing.Result.DONE -> R.string.link_added
            Pairing.Result.DEAD -> R.string.link_dead
            Pairing.Result.NOT_ALLOWED -> R.string.link_not_allowed
            Pairing.Result.EXPIRED -> R.string.link_expired
            Pairing.Result.OTHER -> R.string.link_other
            Pairing.Result.UNSAVED -> R.string.sync_store
            Pairing.Result.UNREACHABLE, null -> R.string.link_no_route
        }), 17, if (done) host.palette.success else host.palette.amber, true).apply {
            setLineSpacing(3f * dp, 1f)
            pad(16, 18)
        })
        if (done) main(button(getString(R.string.done), true) { close() }) else {
            if (pairing.result == Pairing.Result.UNREACHABLE) {
                main(button(getString(R.string.retry), true) { pc.retry() })
            }
            ways()
        }
    }

    private fun main(button: View) = with(host) {
        panel.body.addView(button, LinearLayout.LayoutParams(-1, -2).apply { setMargins(d(16), 0, d(16), d(16)) })
    }

    private fun stages(diagnosis: LinkDiagnosis) = with(host) {
        panel.body.append(section(getString(R.string.link_stages_title)))
        val card = box(true).apply {
            background = plate(palette.panel, 13)
            pad(12, 8)
        }
        for ((index, step) in diagnosis.steps.withIndex()) {
            if (index > 0) card.line()
            val statusColor = when (step.state) {
                StepState.DONE -> palette.success
                StepState.ACTIVE -> palette.text
                StepState.WARN, StepState.ERROR -> palette.amber
                StepState.IDLE -> palette.muted
            }
            card.append(box().apply {
                pad(4, 8)
                append(label(stepLabel(step.kind), 14, palette.text, strong = step.state == StepState.ACTIVE), 1f)
                append(label(stepStatus(step, diagnosis), 13, statusColor, strong = step.state != StepState.IDLE).apply {
                    gravity = Gravity.END
                })
            })
        }
        panel.body.addView(card, LinearLayout.LayoutParams(-1, -2).apply { setMargins(d(16), 0, d(16), d(8)) })
    }

    private fun paired() = with(host) {
        val view = pc.view
        val diagnosis = LinkDiagnostics.evaluate(view, pc.tailnet.current)
        val trouble = view.trouble
        val headline = stageHeadline(diagnosis, view)
        panel.body.append(label(headline, 17, when (diagnosis.stage) {
            ConnectionStage.CONNECTED_LOCAL, ConnectionStage.CONNECTED_REMOTE -> host.palette.success
            ConnectionStage.STANDBY, ConnectionStage.CHECKING_REACHABILITY, ConnectionStage.VERIFYING_IDENTITY -> host.palette.muted
            else -> host.palette.amber
        }, true).apply {
            setLineSpacing(3f * dp, 1f)
            pad(16, 14)
        })
        stages(diagnosis)
        if (view.phase == Phase.OPEN && trouble != null) {
            // The route to the PC is fine. Show what needs attention on the PC itself.
            panel.body.append(description(words(Note(trouble))).apply { setTextColor(host.palette.amber) })
        }
        recoveryHint(diagnosis, view)?.let { hint ->
            panel.body.append(section(getString(R.string.link_recovery_title)))
            panel.body.append(description(hint).apply { setTextColor(host.palette.amber) })
        }
        panel.body.append(description(getString(R.string.link_ibkr_desktop_req)))
        if (view.phase == Phase.WAITING || view.phase == Phase.LOCKED || view.phase == Phase.UPDATE ||
            diagnosis.stage == ConnectionStage.IDENTITY_MISMATCH || diagnosis.stage == ConnectionStage.OFFLINE) {
            panel.body.append(button(getString(R.string.retry)) { pc.retry() })
        }
        panel.body.line()
        ways()
        panel.body.line()
        panel.body.append(row(getString(R.string.link_remove)) {
            AlertDialog.Builder(host).setTitle(R.string.link_remove).setMessage(R.string.link_remove_help)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.remove) { _, _ -> pc.remove { gone ->
                    if (!gone) Toast.makeText(host, R.string.link_kept, Toast.LENGTH_LONG).show()
                } }.show()
        })
    }

    private fun tailscale() = with(host) {
        val body = panel.body
        val node = pc.tailnet
        body.append(section(getString(R.string.link_remote_optional_title)))
        fun say(id: Int, color: Int = host.palette.muted) = body.append(description(getString(id)).apply { setTextColor(color) })
        fun act(id: Int, click: () -> Unit) = body.append(button(getString(id), click = click))
        val out = { act(R.string.ts_sign_out) { node.signOut() } }
        when (node.current) {
            TailnetNode.State.ABSENT -> say(R.string.ts_absent)
            TailnetNode.State.OFF, TailnetNode.State.LEFT -> {
                say(if (node.current == TailnetNode.State.LEFT) R.string.ts_left else R.string.ts_off)
                act(R.string.ts_sign_in, node::signIn)
            }
            TailnetNode.State.RESTING -> { say(R.string.ts_ready); out() }
            TailnetNode.State.STARTING -> { say(R.string.ts_starting); out() }
            TailnetNode.State.PAUSED -> { say(R.string.ts_paused, host.palette.amber); act(R.string.retry, node::signIn); out() }
            TailnetNode.State.LEAVING -> say(R.string.ts_leaving)
            TailnetNode.State.SIGNING_IN -> {
                say(R.string.ts_browser)
                act(R.string.ts_page, node::signIn)
                act(R.string.cancel) { node.signOut() }
            }
            TailnetNode.State.APPROVAL -> { say(R.string.ts_approval, host.palette.amber); out() }
            TailnetNode.State.READY -> {
                if (pc.view.otherAccount) say(R.string.ts_other, host.palette.amber) else say(R.string.ts_ready, host.palette.success)
                out()
            }
            TailnetNode.State.EXPIRED -> {
                say(R.string.ts_expired, host.palette.amber)
                act(R.string.ts_again, node::signIn)
                out()
            }
            TailnetNode.State.SILENT -> { say(R.string.ts_silent, host.palette.amber); out() }
            TailnetNode.State.LOCKED -> { say(R.string.say_locked, host.palette.amber); act(R.string.retry, node::signIn); out() }
        }
    }
}
