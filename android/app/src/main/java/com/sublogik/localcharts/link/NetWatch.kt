package com.sublogik.localcharts.link

import android.content.Context
import android.net.ConnectivityManager
import android.net.LinkProperties
import android.net.Network
import android.os.Handler
import android.os.HandlerThread
import org.json.JSONArray
import org.json.JSONObject
import java.net.Inet4Address
import java.net.NetworkInterface
import java.net.SocketException

/** What Android says of the network this app uses, a VPN included. Android does not let an app's own code
 * list the interfaces, so the Tailscale library is told them from here. */
internal class NetWatch(
    context: Context,
    /** Up, and whether it is another network than before. On a thread of its own. */
    private val told: (up: Boolean, changed: Boolean) -> Unit
) : AutoCloseable {
    class Interfaces(val list: String, val main: String, val gateway: String)

    private val manager = context.getSystemService(ConnectivityManager::class.java)
    private val thread = HandlerThread("pc-network").apply { start() }
    private var identity: String? = null
    private var tailnet: ((Interfaces, Boolean) -> Unit)? = null
    private var held: LinkProperties? = null

    private val callback = object : ConnectivityManager.NetworkCallback() {
        override fun onLinkPropertiesChanged(network: Network, linkProperties: LinkProperties) = push(linkProperties)
        override fun onLost(network: Network) = push(null)
    }

    fun start() {
        Handler(thread.looper).post { if (manager.activeNetwork == null) push(null) }
        manager.registerDefaultNetworkCallback(callback, Handler(thread.looper))
    }

    /** The library begins to run, or ends with null. It is told the present state first. */
    fun tailnet(tell: ((Interfaces, Boolean) -> Unit)?) {
        synchronized(this) { tailnet = tell }
        tell?.invoke(interfaces(held), false)
    }

    private fun push(properties: LinkProperties?) {
        // Temporary IPv6 addresses come and go. Another interface or IPv4 address is another network.
        val now = properties?.let { link ->
            link.interfaceName + link.linkAddresses.filter { it.address is Inet4Address }.sortedBy { it.toString() }
        }.orEmpty()
        val changed = identity != null && now != identity
        identity = now
        held = properties
        synchronized(this) { tailnet }?.invoke(interfaces(properties), changed)
        told(properties != null, changed)
    }

    private fun interfaces(properties: LinkProperties?): Interfaces {
        val all = JSONArray()
        try {
            for (one in NetworkInterface.getNetworkInterfaces()) try {
                val addresses = JSONArray()
                for (address in one.interfaceAddresses) {
                    addresses.put(address.address.hostAddress?.substringBefore('%') + "/" + address.networkPrefixLength)
                }
                all.put(JSONObject().put("name", one.name).put("index", one.index).put("mtu", one.mtu)
                    .put("up", one.isUp).put("loop", one.isLoopback).put("p2p", one.isPointToPoint)
                    .put("multi", one.supportsMulticast()).put("addrs", addresses))
            } catch (_: SocketException) {
                // It went away while it was looked at.
            }
        } catch (_: SocketException) {}
        val gateway = properties?.routes?.firstOrNull { it.isDefaultRoute && it.gateway is Inet4Address }
            ?.gateway?.hostAddress.orEmpty()
        return Interfaces(all.toString(), properties?.interfaceName.orEmpty(), gateway)
    }

    override fun close() {
        manager.unregisterNetworkCallback(callback)
        thread.quitSafely()
    }
}
