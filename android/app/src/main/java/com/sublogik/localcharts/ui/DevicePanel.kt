package com.sublogik.localcharts.ui

import android.app.Activity
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipDescription
import android.content.ClipboardManager
import android.content.Intent
import android.net.Uri
import android.os.Build
import android.os.Bundle
import androidx.core.net.toUri
import android.os.PersistableBundle
import android.text.InputType
import android.text.format.DateUtils
import android.view.Gravity
import android.view.View
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.Toast
import com.sublogik.localcharts.R
import com.sublogik.localcharts.sync.DeviceSync
import com.sublogik.localcharts.sync.Place
import com.sublogik.localcharts.sync.Problem

internal class DevicePanel(
    private val host: Activity, private val sync: DeviceSync, saved: Bundle?,
    private val chooseFolder: (Uri?) -> Unit, private val dismissed: () -> Unit
) {
    private val panel = Panel(host, host.getString(R.string.sync_devices))
    private var create = saved?.getBoolean("create") == true
    private var location = if (saved?.getBoolean("mirror") == true) Place.FOLDER else Place.SERVER
    private var folder = saved?.getString("directory")?.toUri()
    private val address = input(R.string.sync_address, false)
    private val token = input(R.string.sync_token, true)
    private val code = input(R.string.sync_code, true)
    private var closed = false
    private var check: View? = null
    private val copy: android.widget.TextView = host.button(host.getString(R.string.sync_copy)) { shareCode() }

    private fun input(title: Int, secret: Boolean): EditText = with(host) {
        field(if (secret) "" else "https://").apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS or
                if (secret) InputType.TYPE_TEXT_VARIATION_PASSWORD else InputType.TYPE_TEXT_VARIATION_URI
            imeOptions = EditorInfo.IME_ACTION_NEXT or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            isSaveEnabled = false
            importantForAutofill = View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS
            contentDescription = getString(title)
            id = View.generateViewId()
            changes {
                protect()
                updateCheck()
            }
        }
    }

    private fun updateCheck() {
        val storage = if (location == Place.SERVER) {
            address.text.trim().let { it.isNotEmpty() && it.toString() != "https://" } && token.text.isNotBlank()
        } else folder != null
        check?.let {
            it.isEnabled = storage && (create || code.text.isNotBlank())
            it.alpha = if (it.isEnabled) 1f else 0.42f
        }
    }

    private fun protect() {
        panel.privateInput(code.text.isNotEmpty() || token.text.isNotEmpty())
    }

    private fun shareCode() = with(host) {
        val text = sync.code() ?: return@with
        val clip = ClipData.newPlainText(getString(R.string.sync_code), text).apply {
            if (Build.VERSION.SDK_INT >= 33) {
                description.extras = PersistableBundle().apply { putBoolean(ClipDescription.EXTRA_IS_SENSITIVE, true) }
            } else {
                description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
            }
        }
        getSystemService(ClipboardManager::class.java).setPrimaryClip(clip)
        copy.text = getString(R.string.sync_copied)
        copy.postDelayed({ copy.text = getString(R.string.sync_copy) }, 4000L)
    }

    fun show() {
        panel.onClose {
            closed = true
            token.text.clear()
            code.text.clear()
            if (!host.isChangingConfigurations) sync.cancelPreview()
            dismissed()
        }
        render()
        panel.show()
    }

    fun close() = panel.close()

    fun chosen(uri: Uri) {
        folder = uri
        location = Place.FOLDER
        render()
    }

    private fun LinearLayout.paired() = with(host) {
        val now = System.currentTimeMillis()
        val status = when {
            sync.busy -> getString(R.string.sync_progress)
            sync.paused -> getString(R.string.sync_paused)
            sync.problem != null -> getString(R.string.sync_problem)
            sync.lastSync > 0 && now - sync.lastSync < DateUtils.MINUTE_IN_MILLIS -> getString(R.string.sync_recent)
            sync.lastSync > 0 -> getString(R.string.sync_ok,
                DateUtils.getRelativeTimeSpanString(sync.lastSync, now, DateUtils.MINUTE_IN_MILLIS))
            else -> getString(R.string.sync_wait)
        }
        append(label(status, 17, when {
            sync.paused || sync.problem != null -> host.palette.amber
            sync.busy || sync.lastSync == 0L -> host.palette.muted
            else -> host.palette.success
        }, true).apply { pad(16, 14) })
        append(row(sync.address ?: getString(if (sync.destination == Place.FOLDER)
            R.string.sync_folder else R.string.sync_devices), getString(R.string.sync_help)))
        if (sync.partial) append(description(getString(R.string.sync_layouts_partial)))
        line()
        fun View.available(): View = apply {
            isEnabled = !sync.busy
            alpha = if (isEnabled) 1f else 0.5f
        }
        if (!sync.paused) append(row(getString(R.string.sync_now), image = R.drawable.lc_sync) {
            sync.refresh()
        }.available())
        append(row(getString(if (sync.paused) R.string.sync_resume else R.string.sync_pause)) {
            sync.setPaused(!sync.paused)
        }.available())
        line()
        if (sync.code() != null) {
            append(section(getString(R.string.pair_device)))
            append(description(getString(R.string.sync_private)))
            append(copy)
        }
        line()
        append(button(getString(R.string.sync_disconnect)) {
            AlertDialog.Builder(host).setTitle(R.string.sync_disconnect).setMessage(R.string.sync_warning)
                .setNegativeButton(R.string.cancel, null)
                .setPositiveButton(R.string.sync_disconnect) { _, _ -> sync.forget() }.show()
        }.apply { setTextColor(host.palette.negative) }.available())
    }

    private fun LinearLayout.entry(title: Int, edit: EditText) {
        (edit.parent as? android.view.ViewGroup)?.removeView(edit)
        append(host.label(host.getString(title), 14, strong = true).apply {
            setPadding(0, host.d(14), 0, host.d(7))
            labelFor = edit.id
        })
        append(edit)
    }

    private fun LinearLayout.fields() = with(host) {
        append(segmented(listOf(getString(R.string.sync_join), getString(R.string.sync_create)), if (create) 1 else 0) {
            if (create != (it == 1)) {
                create = it == 1
                code.text.clear()
                rerender()
            }
        })
        append(section(getString(R.string.sync_storage)))
        append(segmented(listOf(getString(R.string.sync_server), getString(R.string.sync_folder)), location.ordinal) {
            if (Place.entries[it] != location) {
                location = Place.entries[it]
                token.text.clear()
                rerender()
            }
        })
        val remote = location == Place.SERVER
        append(description(getString(if (remote) R.string.sync_server_details else R.string.sync_folder_details)))
        if (!remote) {
            append(row(getString(if (folder == null) R.string.sync_folder_pick else R.string.sync_folder_change),
                if (folder == null) null else getString(R.string.sync_folder_chosen), R.drawable.lc_forward) {
                try { chooseFolder(folder) }
                catch (_: android.content.ActivityNotFoundException) {
                    Toast.makeText(host, R.string.sync_denied, Toast.LENGTH_LONG).show()
                }
            })
        }
        append(box(true).apply {
            pad(16, 0)
            if (remote) {
                entry(R.string.sync_address, address)
                entry(R.string.sync_token, token)
                token.imeOptions = (if (create) EditorInfo.IME_ACTION_DONE else EditorInfo.IME_ACTION_NEXT) or
                    EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            }
            if (!create) {
                entry(R.string.sync_code, code)
                code.imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            }
        })
        if (!create) append(description(getString(R.string.sync_get_code)))
        append(description(getString(R.string.sync_help)))
        if (remote) append(description(getString(R.string.sync_guard)))
        append(row(getString(R.string.sync_guide), image = R.drawable.lc_external) {
            val uri = "https://github.com/sublogik/local-charts/blob/main/docs/device-sync.md".toUri()
            try { startActivity(Intent(Intent.ACTION_VIEW, uri)) }
            catch (_: android.content.ActivityNotFoundException) {
                Toast.makeText(host, uri.toString(), Toast.LENGTH_LONG).show()
            }
        })
    }

    private fun rerender() {
        sync.cancelPreview()
        render()
    }

    private fun LinearLayout.summary(review: DeviceSync.Review) = with(host) {
        append(section(getString(R.string.sync_preview)))
        for ((title, n) in listOf(
            R.string.sync_count to review.local, R.string.sync_after to review.merged,
            R.string.sync_shared to review.lists.size, R.string.desktop_layouts to review.layouts
        )) {
            append(box().apply {
                pad(16, 12)
                append(label(getString(title)), 1f)
                append(label(n.toString(), 16, strong = true))
            })
            line()
        }
        append(description(getString(R.string.sync_preview_help)))
        if (!sync.busy) append(button(getString(R.string.sync_review_again)) { rerender() })
    }

    fun render() = with(host) {
        if (closed || isFinishing || isDestroyed) return@with
        check = null
        panel.body.removeAllViews()
        panel.footer.removeAllViews()
        panel.footer.pad(16, 8)
        val review = sync.review
        if (sync.paired) {
            code.text.clear()
            token.text.clear()
            address.text.clear()
            panel.body.paired()
        } else if (review != null) {
            panel.body.summary(review)
        } else if (!sync.busy) {
            panel.body.fields()
        }
        sync.problem?.let { problem ->
            val text = when (problem) {
                Problem.CODE -> R.string.sync_code_error
                Problem.ADDRESS -> R.string.sync_address_error
                Problem.MISSING -> R.string.sync_missing
                Problem.INVALID -> R.string.sync_invalid
                Problem.NEWER -> R.string.sync_newer
                Problem.INCOMPLETE -> R.string.sync_partial
                Problem.PERMISSION -> R.string.sync_denied
                Problem.FULL -> R.string.sync_space
                Problem.STORE -> R.string.sync_store
                Problem.CONFLICT -> R.string.sync_conflict
                Problem.OCCUPIED -> R.string.sync_occupied
                Problem.NETWORK -> R.string.sync_network
            }
            panel.footer.append(label(getString(text), 14, host.palette.amber).apply { pad(0, 8) })
        }
        if (sync.busy && !sync.paired) {
            panel.body.append(label(getString(R.string.sync_checking), 16).apply {
                gravity = Gravity.CENTER
                pad(16, 28)
            })
        } else if (!sync.paired) {
            panel.footer.append(button(getString(if (review == null) R.string.sync_check else R.string.sync_confirm), true) {
                if (review == null) {
                    sync.preview(location, if (location == Place.SERVER) address.text.toString() else folder?.toString().orEmpty(),
                        token.text.toString(), code.text.toString(), create)
                } else {
                    sync.confirm()
                }
            }.also { if (review == null) check = it })
            updateCheck()
        }
    }

    /** Never put tokens, pairing codes or server addresses in saved state. */
    fun options() = Bundle().apply {
        putBoolean("create", create)
        putBoolean("mirror", location == Place.FOLDER)
        putString("directory", folder?.toString())
    }
}
