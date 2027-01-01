package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Intent
import android.content.res.ColorStateList
import android.text.format.Formatter
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import androidx.core.net.toUri
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.HandPreference
import com.sublogik.localcharts.update.InstallLaunchOutcome
import com.sublogik.localcharts.update.UpdateManager
import com.sublogik.localcharts.update.UpdateProblem
import com.sublogik.localcharts.update.UpdateUiState

internal fun Activity.themeName(mode: ThemeMode) = getString(when (mode) {
    ThemeMode.SYSTEM -> R.string.theme_system
    ThemeMode.DARK -> R.string.theme_dark
    ThemeMode.LIGHT -> R.string.theme_light
    ThemeMode.OUTDOOR -> R.string.theme_outdoor
})

internal class SettingsView(
    private val host: Activity, private val store: MobileState, private val pc: PcCharts,
    private val updater: UpdateManager,
    private val chartSettings: () -> Unit, private val showPairing: () -> Unit,
    private val showLink: () -> Unit, private val syncStatus: () -> String,
    guideExpanded: Boolean = false,
    private val onThemeChanged: (ThemeMode) -> Unit = {}
) {
    private lateinit var clear: View
    private lateinit var themeSummary: TextView
    private lateinit var syncSummary: TextView
    private lateinit var linkSummary: TextView
    private lateinit var providers: LinearLayout
    private lateinit var updateBox: LinearLayout
    private var preferred = store.preferred
    private var lastUpdateState: UpdateUiState? = null
    private val guide = host.gestureGuide(guideExpanded)
    val guideOpen get() = guide.isSelected
    val root = build()

    fun refresh() {
        clear.visibility = if (store.recent.isEmpty()) View.GONE else View.VISIBLE
        val theme = host.themeName(store.themeMode)
        if (themeSummary.text != theme) themeSummary.text = theme
        val sync = syncStatus()
        if (syncSummary.text != sync) syncSummary.text = sync
        val link = host.summary(pc.view)
        if (linkSummary.text != link) linkSummary.text = link
        if (preferred != store.preferred) {
            preferred = store.preferred
            providers.removeAllViews()
            addProviders()
        }
        renderUpdates()
    }

    private fun addProviders() = with(host) {
        providers.append(segmented(feeds.map(::feedLabel), feeds.indexOf(preferred)) {
            preferred = feeds[it]
            store.preferred = preferred
        })
    }

    private fun renderUpdates() = with(host) {
        val state = updater.state
        if (state == lastUpdateState) return@with
        lastUpdateState = state
        updateBox.removeAllViews()
        when (state) {
            UpdateUiState.Idle -> {
                updateBox.append(row(getString(R.string.updates_check_now), image = R.drawable.lc_forward) {
                    updater.checkNow()
                })
            }
            UpdateUiState.Checking -> {
                updateBox.append(description(getString(R.string.updates_checking)))
            }
            UpdateUiState.UpToDate -> {
                updateBox.append(row(getString(R.string.updates_check_now), getString(R.string.updates_up_to_date), R.drawable.lc_forward) {
                    updater.checkNow()
                })
            }
            is UpdateUiState.Available -> {
                val size = Formatter.formatShortFileSize(this, state.release.apk.size)
                updateBox.append(label(getString(R.string.updates_available, state.release.version.toString(), size),
                    15, palette.success, true).apply { pad(16, 10) })
                updateBox.append(button(getString(R.string.updates_download_verify), true) {
                    updater.downloadAndVerify(state.release)
                }.apply { pad(16, 8) })
            }
            is UpdateUiState.Downloading -> {
                val pct = if (state.totalBytes > 0) ((state.downloadedBytes * 100L) / state.totalBytes).toInt().coerceIn(0, 100) else 0
                updateBox.append(description(getString(R.string.updates_downloading, pct)))
            }
            is UpdateUiState.ReadyToInstall -> {
                updateBox.append(label(getString(R.string.updates_ready_title, state.release.version.toString()),
                    15, palette.success, true).apply { pad(16, 10) })
                updateBox.append(description(getString(R.string.updates_ready_detail)))
                updateBox.append(button(getString(R.string.updates_install_confirm), true) {
                    updater.launchUserConfirmedInstall(this, state) { outcome ->
                        if (outcome == InstallLaunchOutcome.PERMISSION_REQUIRED) {
                            Toast.makeText(this, R.string.updates_permission_needed, Toast.LENGTH_LONG).show()
                        }
                    }
                }.apply { pad(16, 8) })
            }
            is UpdateUiState.Error -> {
                val textId = when (state.problem) {
                    UpdateProblem.OFFLINE -> R.string.updates_err_offline
                    UpdateProblem.NO_ANDROID_ASSET -> R.string.updates_err_no_apk
                    UpdateProblem.CHECKSUM_MISMATCH, UpdateProblem.MISSING_CHECKSUM, UpdateProblem.OVERSIZED -> R.string.updates_err_checksum
                    UpdateProblem.SIGNATURE_MISMATCH, UpdateProblem.UNSIGNED_APK, UpdateProblem.INSTALLED_SIGNATURE_UNAVAILABLE ->
                        R.string.updates_err_signature
                    UpdateProblem.DOWNGRADE_REFUSED -> R.string.updates_err_downgrade
                    UpdateProblem.PACKAGE_MISMATCH -> R.string.updates_err_package
                    UpdateProblem.DISK_ERROR -> R.string.updates_err_disk
                    UpdateProblem.INVALID_RELEASE, UpdateProblem.UNEXPECTED_URL, UpdateProblem.TOO_MANY_REDIRECTS ->
                        R.string.updates_err_invalid
                }
                updateBox.append(description(getString(textId)).apply { setTextColor(palette.amber) })
                updateBox.append(row(getString(R.string.updates_check_now), image = R.drawable.lc_forward) {
                    updater.checkNow()
                })
            }
        }
    }

    private fun build() = with(host) {
        val contents = box(true)
        contents.append(pageTitle(getString(R.string.settings)))
        contents.line()
        contents.append(section(getString(R.string.appearance)))
        contents.append(row(getString(R.string.theme), themeName(store.themeMode), R.drawable.lc_forward) {
            val sheet = BottomSheet(this, getString(R.string.theme))
            for (mode in ThemeMode.entries) {
                sheet.body.append(choiceRow(themeName(mode), mode == store.themeMode) {
                    sheet.close()
                    if (store.themeMode != mode) {
                        store.themeMode = mode
                        onThemeChanged(mode)
                        recreate()
                    }
                })
            }
            sheet.show()
        }.also {
            themeSummary = (it.getChildAt(0) as LinearLayout).getChildAt(1) as TextView
        })
        contents.append(toggle(getString(R.string.safe_colors), store.colorBlindSafe) {
            store.colorBlindSafe = it
            recreate()
        }.apply { pad(12) })
        contents.line()
        contents.append(toggle(getString(R.string.left_handed), store.handPreference == HandPreference.LEFT) {
            store.handPreference = if (it) HandPreference.LEFT else HandPreference.RIGHT
            recreate()
        }.apply { pad(12) })
        contents.line()
        contents.append(guide)
        contents.append(section(getString(R.string.default_feed)))
        providers = box(true)
        contents.append(providers)
        addProviders()
        contents.append(box().apply {
            pad(12, 2)
            append(toggle(getString(R.string.known_fallback), store.knownFallback) {
                store.knownFallback = it
            }, 1f)
        })
        contents.line()
        contents.append(row(getString(R.string.quick_settings), image = R.drawable.lc_sliders) { chartSettings() })
        contents.line()
        contents.append(box().apply {
            pad(16, 12)
            append(box(true).apply {
                append(label(getString(R.string.sync_devices), 15, strong = true))
                append(label(syncStatus(), 13, palette.muted).apply {
                    setPaddingRelative(0, d(4), d(8), 0)
                    syncSummary = this
                })
            }, 1f)
            append(ImageView(host).apply {
                setImageResource(R.drawable.lc_forward)
                imageTintList = ColorStateList.valueOf(palette.muted)
            })
            action { showPairing() }
        })
        contents.line()
        contents.append(row(getString(R.string.link_title), summary(pc.view), R.drawable.lc_forward) { showLink() }.also {
            linkSummary = (it.getChildAt(0) as LinearLayout).getChildAt(1) as TextView
        })
        contents.line()
        if (android.os.Build.VERSION.SDK_INT >= 33) addLanguageChoice(contents)
        contents.append(section(getString(R.string.privacy)))
        contents.append(description(getString(R.string.visible_quotes)))
        contents.append(description(getString(R.string.privacy_details)))
        clear = row(getString(R.string.clear_recent)) {
            store.clearRecent()
            refresh()
        }
        contents.append(clear)
        contents.line()
        contents.append(section(getString(R.string.updates_section)))
        contents.append(toggle(getString(R.string.updates_opt_in), store.updateChecksEnabled) {
            store.updateChecksEnabled = it
        }.apply { pad(12) })
        contents.append(description(getString(R.string.updates_opt_in_detail)))
        updateBox = box(true)
        contents.append(updateBox)
        renderUpdates()
        contents.line()
        contents.append(section(getString(R.string.about)))
        val version = packageManager.getPackageInfo(packageName, 0).versionName
        contents.append(row(getString(R.string.app_name), getString(R.string.version, version)))
        contents.append(row(getString(R.string.website), image = R.drawable.lc_external) {
            val url = "https://github.com/sublogik/local-charts/releases".toUri()
            val intent = Intent(Intent.ACTION_VIEW, url)
            try { startActivity(intent) } catch (_: android.content.ActivityNotFoundException) {
                Toast.makeText(this, url.toString(), Toast.LENGTH_LONG).show()
            }
        })
        contents.append(row(getString(R.string.licences), image = R.drawable.lc_forward) { showLicences() })
        scroll(contents).apply { id = R.id.settings_scroll }
    }

    private fun showLicences() = with(host) {
        val panel = Panel(this, getString(R.string.licences))
        panel.show()
        // A few hundred kilobytes: read beside the main thread and shown in pieces that a TextView can lay out.
        Thread {
            val parts = assets.open("licences.txt").use { it.readBytes().decodeToString() }.split("\n\u000c\n")
            runOnUiThread {
                if (!isDestroyed) for (part in parts) panel.body.append(label(part, 12, palette.muted).apply { pad(16, 8) })
            }
        }.start()
    }

    @androidx.annotation.RequiresApi(33)
    private fun addLanguageChoice(contents: LinearLayout): Unit = with(host) {
        val manager = getSystemService(android.app.LocaleManager::class.java) ?: return
        val available = android.app.LocaleConfig(this).supportedLocales ?: return
        val active = manager.applicationLocales[0]
        fun language(locale: java.util.Locale) =
            locale.getDisplayName(locale).replaceFirstChar { it.titlecase(locale) }
        val collator = java.text.Collator.getInstance()
        val locales = (0 until available.size()).mapNotNull { available[it] }
            .sortedWith { a, b -> collator.compare(language(a), language(b)) }
        val names = listOf(getString(R.string.system_language)) + locales.map(::language)
        val checked = if (active == null) 0 else locales.indexOfFirst { option ->
            android.os.LocaleList.matchesLanguageAndScript(active, option)
        } + 1
        val label = getString(R.string.app_language)
        contents.append(row(label, names[checked], R.drawable.lc_forward) {
            android.app.AlertDialog.Builder(this)
                .setTitle(label)
                .setSingleChoiceItems(names.toTypedArray(), checked) { dialog, i ->
                    dialog.dismiss()
                    if (i != checked) {
                        manager.applicationLocales = if (i == 0) android.os.LocaleList.getEmptyLocaleList()
                            else android.os.LocaleList(locales[i - 1])
                    }
                }
                .setNegativeButton(R.string.cancel, null)
                .show()
        })
        contents.line()
    }
}
