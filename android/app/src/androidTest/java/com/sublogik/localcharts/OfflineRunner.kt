package com.sublogik.localcharts

import android.app.Application
import android.content.Context
import androidx.test.runner.AndroidJUnitRunner
import okhttp3.OkHttpClient
import java.io.IOException

/** A fresh Home starts loading immediately, including during ActivityScenario.launch. */
class OfflineRunner : AndroidJUnitRunner() {
    override fun newApplication(loader: ClassLoader, className: String, context: Context): Application =
        super.newApplication(loader, OfflineApp::class.java.name, context)
}

internal class OfflineApp : Application(), MarketClient {
    override val http by lazy {
        OkHttpClient.Builder().addInterceptor { throw IOException("Offline test") }
            .proxy(java.net.Proxy.NO_PROXY)
            .dns(object : okhttp3.Dns {
                override fun lookup(hostname: String): List<java.net.InetAddress> =
                    throw java.net.UnknownHostException("Offline test")
            }).build()
    }
}
