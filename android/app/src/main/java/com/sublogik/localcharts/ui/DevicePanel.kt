package com.sublogik.localcharts.ui

import android.app.Activity
import android.text.format.DateUtils
import android.widget.LinearLayout
import com.sublogik.localcharts.R
import com.sublogik.localcharts.sync.DeviceSync
import com.sublogik.localcharts.sync.DeviceSync.Problem
import com.sublogik.localcharts.sync.DirectWorkspace

/** Reuse the existing link sheet for the QR, camera and PC identity. */
internal class DevicePanel(
    private val host: Activity, private val sync: DeviceSync,
    private val connect: () -> Unit, private val dismissed: () -> Unit
) {
    private val panel = Panel(host, host.getString(R.string.sync_devices))
    private var closed = false

    fun show() {
        panel.onClose {
            closed = true
            if (!host.isChangingConfigurations) sync.panel(false)
            dismissed()
        }
        sync.panel(true)
        render()
        panel.show()
    }

    fun close() = panel.close()

    private fun LinearLayout.summary(review: DirectWorkspace.Review) = with(host) {
        append(section(getString(R.string.sync_preview)))
        fun count(title: Int, n: Int) {
            append(box().apply {
                pad(16, 12)
                append(label(getString(title)), 1f)
                append(label(n.toString(), 16, strong = true))
            })
            line()
        }
        if ("watchlists" in review.sharing) {
            count(R.string.sync_count, review.local.size)
            count(R.string.sync_on_pc, review.remote)
            count(R.string.sync_after, review.merged)
            count(R.string.sync_shared, review.others)
        }
        if ("layouts" in review.sharing) {
            count(R.string.desktop_layouts, review.layouts)
            count(R.string.sync_drawings, review.drawings)
        }
        if ("templates" in review.sharing) count(R.string.sync_templates, review.templates)
        if ("preferences" in review.sharing) count(R.string.settings, review.settings)
        append(description(getString(R.string.sync_preview_help)))
    }

    private fun message(issue: Problem): Int = when (issue) {
        Problem.LEGACY -> R.string.sync_legacy
        Problem.CHANGED -> R.string.sync_occupied
        Problem.OFFLINE -> R.string.sync_network
        Problem.REFUSED -> R.string.say_refused
        Problem.APPROVAL -> R.string.sync_denied
        Problem.UPDATE -> R.string.say_update
        Problem.PAUSED -> R.string.sync_pc_paused
        Problem.STORAGE -> R.string.sync_store
        Problem.FULL -> R.string.sync_space
        Problem.REVIEW -> R.string.sync_conflict
        Problem.CONFLICT -> R.string.sync_blocked
    }

    private fun status(): String = with(host) {
        val now = System.currentTimeMillis()
        when {
            sync.busy -> getString(R.string.sync_progress)
            sync.paused -> getString(R.string.sync_paused)
            sync.issue != null -> getString(R.string.sync_problem)
            sync.lastSync == 0L -> getString(R.string.sync_wait)
            now - sync.lastSync < DateUtils.MINUTE_IN_MILLIS -> getString(R.string.sync_recent)
            else -> getString(R.string.sync_ok,
                DateUtils.getRelativeTimeSpanString(sync.lastSync, now, DateUtils.MINUTE_IN_MILLIS))
        }
    }

    fun render() = with(host) {
        if (closed || isFinishing || isDestroyed) return@with
        val review = sync.review
        val issue = sync.issue
        val blocked = issue == Problem.LEGACY || issue == Problem.CHANGED
        panel.body.removeAllViews()
        panel.footer.removeAllViews()
        panel.footer.pad(16, 8)
        with(panel.body) {
            when {
                review != null -> summary(review)
                sync.paired -> {
                    append(label(status(), 17, when {
                        sync.paused || issue != null -> palette.amber
                        sync.busy || sync.lastSync == 0L -> palette.muted
                        else -> palette.success
                    }, true).apply { pad(16, 14) })
                    append(description(getString(R.string.sync_detail)))
                }
                !sync.busy && issue == null && sync.linkView.paired -> {
                    append(label(host.summary(sync.linkView), 17,
                        if (sync.available) palette.success else palette.muted, true).apply { pad(16, 14) })
                    if (sync.available) append(description(getString(R.string.sync_paired_help)))
                }
                !sync.busy && issue == null -> append(description(getString(R.string.sync_help)))
            }
            if (!sync.busy && !(sync.paired && sync.paused) && issue != null) {
                append(description(getString(message(issue))))
            }
            if (sync.paired && !sync.busy && review == null && issue == Problem.CONFLICT) {
                line()
                append(row(getString(R.string.sync_discard_conflict)) {
                    sync.discardConflicts()
                })
            }
            if (sync.paired && !sync.busy && review == null) {
                line()
                append(row(getString(if (sync.paused) R.string.sync_resume else R.string.sync_pause)) {
                    sync.setPaused(!sync.paused)
                })
            }
        }
        if (blocked || sync.paired && sync.paused) return@with
        when {
            sync.busy -> if (!sync.paired) panel.body.append(description(getString(R.string.sync_checking)))
            !sync.linkView.paired -> panel.footer.append(button(getString(R.string.link_add), true) { connect() })
            !sync.available -> panel.footer.append(button(getString(R.string.link_title), true) { connect() })
            review != null -> panel.footer.append(box().apply {
                append(button(getString(R.string.cancel)) { close() }, 1f)
                append(button(getString(R.string.sync_confirm), true) { sync.confirm() }, 2f)
            })
            !sync.paired || issue == Problem.REVIEW -> panel.footer.append(
                button(getString(R.string.sync_check), true) { sync.preview() })
            else -> panel.footer.append(button(getString(R.string.sync_now), true) { sync.refresh() })
        }
        Unit
    }
}
