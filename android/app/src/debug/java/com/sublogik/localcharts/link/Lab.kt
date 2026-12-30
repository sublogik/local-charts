package com.sublogik.localcharts.link

import android.content.Context
import java.io.File
import java.io.IOException

/** Tests sign in at a control server on the same computer. Only debug builds can be pointed at one. */
internal fun tailscaleServer(context: Context): String =
    try { File(context.filesDir, "tailscale-server").readText().trim() } catch (_: IOException) { "" }
