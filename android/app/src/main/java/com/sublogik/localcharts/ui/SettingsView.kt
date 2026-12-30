package com.sublogik.localcharts.ui

import android.app.Activity
import android.content.Intent
import android.content.res.ColorStateList
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import androidx.core.net.toUri
import com.sublogik.localcharts.R
import com.sublogik.localcharts.data.MobileState
import com.sublogik.localcharts.link.PcCharts
import com.sublogik.localcharts.model.HandPreference

internal fun Activity.themeName(mode: ThemeMode) = getString(when (mode) {
    ThemeMode.SYSTEM -> R.string.theme_system
    ThemeMode.DARK -> R.string.theme_dark
    ThemeMode.LIGHT -> R.string.theme_light
    ThemeMode.OUTDOOR -> R.string.theme_outdoor
})

internal class SettingsView(
    private val host: Activity, private val store: MobileState, private val pc: PcCharts,
    private val chartSettings: () -> Unit, private val showPairing: () -> Unit,
    private val showLink: () -> Unit, private val syncStatus: () -> String,
    guideExpanded: Boolean = false
) {
    private lateinit var clear: View
    private lateinit var syncSummary: TextView
    private lateinit var linkSummary: TextView
    private lateinit var providers: LinearLayout
    private var preferred = store.preferred
    private val guide = host.gestureGuide(guideExpanded)
    val guideOpen get() = guide.isSelected
    val root = build()

    fun refresh() {
        clear.visibility = if (store.recent.isEmpty()) View.GONE else View.VISIBLE
        val sync = syncStatus()
        if (syncSummary.text != sync) syncSummary.text = sync
        val link = host.summary(pc.view)
        if (linkSummary.text != link) linkSummary.text = link
        if (preferred != store.preferred) {
            preferred = store.preferred
            providers.removeAllViews()
            addProviders()
        }
    }

    private fun addProviders() = with(host) {
        providers.append(segmented(feeds.map(::feedLabel), feeds.indexOf(preferred)) {
            preferred = feeds[it]
            store.preferred = preferred
        })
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
                        recreate()
                    }
                })
            }
            sheet.show()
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
        contents.append(section(getString(R.string.about)))
        val version = packageManager.getPackageInfo(packageName, 0).versionName
        contents.append(row(getString(R.string.app_name), getString(R.string.version, version)))
        contents.append(row(getString(R.string.website), image = R.drawable.lc_external) {
            val url = "https://github.com/sublogik/local-charts/releases".toUri()
            val intent = Intent(Intent.ACTION_VIEW, url)
            try { startActivity(intent) } catch (_: android.content.ActivityNotFoundException) {
                android.widget.Toast.makeText(this, url.toString(), android.widget.Toast.LENGTH_LONG).show()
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
