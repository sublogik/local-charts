package com.sublogik.localcharts.link

import android.app.Application
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.os.Handler
import android.os.Looper
import android.os.PowerManager
import android.provider.Settings
import com.sublogik.localcharts.data.LinkedCharts
import com.sublogik.localcharts.data.QuoteState
import com.sublogik.localcharts.link.tailnet.TailnetNode
import com.sublogik.localcharts.model.Series
import java.io.File
import java.util.concurrent.Executors
import java.util.concurrent.RejectedExecutionException

/** Everything that makes up the link to the PC, for as long as the app is open. The screens talk to this,
 * on the main thread, and are answered there. */
internal class PcCharts(private val app: Application) : LinkedCharts, com.sublogik.localcharts.sync.WorkspaceLink {
    private val main = Handler(Looper.getMainLooper())
    private val disk = Executors.newSingleThreadExecutor { Thread(it, "pc-disk").apply { isDaemon = true } }
    private val loop = LinkThread()
    private val dir = File(app.noBackupFilesDir, "link")
    private val cache = LinkCache(File(app.cacheDir, "link-candles"))
    private val network: NetWatch = NetWatch(app) { up, changed -> networkChanged(up, changed) }
    val tailnet = TailnetNode(app, network, tailscaleServer(app))
    private val dialer = Dialer(loop, tailnet)
    val names = LinkNames(File(dir, "names.json"), ::store)
    private val link: PcLink = PcLink(loop, dialer, Vault(dir), cache, ::store, { main.post(it) }, version(), ::phone)

    override var view = LinkView()
        private set
    /** Told of every change of the link or of Tailscale. */
    private val watchers = linkedSetOf<() -> Unit>()

    override var sink: (QuoteState) -> Unit = {}

    init {
        link.watcher = {
            view = it
            changed()
        }
        link.sink = { sink(it) }
        link.told = names::learn
        tailnet.watcher = { changed() }
        tailnet.ready = link::tailnetChanged
        link.tailnetNeeded = tailnet::need
        link.start()
        network.start()
    }

    private fun networkChanged(up: Boolean, changed: Boolean): Unit = link.network(up, changed)

    private fun changed() = watchers.toList().forEach { it() }

    private fun store(work: () -> Unit) {
        try { disk.execute(work) } catch (_: RejectedExecutionException) {}
    }

    private fun version() = "Local Charts " + app.packageManager.getPackageInfo(app.packageName, 0).versionName

    private fun phone(): String =
        Words.phone(Settings.Global.getString(app.contentResolver, Settings.Global.DEVICE_NAME), android.os.Build.MODEL)

    override fun watch(watcher: () -> Unit) { watchers.add(watcher) }
    override fun unwatch(watcher: () -> Unit) { watchers.remove(watcher) }

    /** The screen goes off after the app was left. */
    private val dark = object : BroadcastReceiver() {
        override fun onReceive(context: Context, intent: Intent) {
            link.foreground(false, now = true)
            listen(false)
        }
    }
    private var listening = false
    private fun listen(on: Boolean) {
        if (listening == on) return
        listening = on
        if (on) app.registerReceiver(dark, IntentFilter(Intent.ACTION_SCREEN_OFF)) else app.unregisterReceiver(dark)
    }

    fun show() {
        listen(false)
        tailnet.resume()
        link.foreground(true)
    }

    fun hide() {
        val lit = app.getSystemService(PowerManager::class.java).isInteractive
        listen(lit)
        tailnet.rest()
        link.foreground(false, now = !lit)
    }

    override fun display(series: List<Series>, force: Boolean, small: Boolean) = link.display(series, force, small)
    override fun older(series: Series) = link.older(series)
    override fun hold(on: Boolean) = link.hold(on)
    override fun exchange(peer: String, request: ByteArray) = link.exchange(peer, request)
    fun retry() = link.retry()
    fun pair(code: PairingCode) = link.pair(code)
    fun cancelPairing() = link.cancelPairing()
    fun search(text: String, done: (List<Found>?, Note?) -> Unit) = link.search(text, done)
    fun endSearch() = link.endSearch()

    /** [done] with false when the phone's key could not be deleted. */
    fun remove(done: (Boolean) -> Unit) {
        names.wipe()
        // Not one after the other: the app may be closed in between.
        tailnet.signOut()
        link.remove {
            // Candles that were on their way can have brought a name.
            names.wipe()
            done(it)
        }
    }

    fun close() {
        listen(false)
        network.close()
        link.close()
        tailnet.close()
        loop.post {
            dialer.close()
            disk.shutdown()
            loop.close()
        }
    }
}
