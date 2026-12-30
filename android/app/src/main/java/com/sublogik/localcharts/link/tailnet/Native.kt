package com.sublogik.localcharts.link.tailnet

/** The Go library of android/tailnet. It is loaded only when Tailscale is used. Names and types are bound
 * to `jni.go`. */
internal object Native {
    private val loaded: Boolean by lazy {
        // Debug builds may be without it, and a processor without a build of it has a stub.
        try {
            System.loadLibrary("tailnet")
            available()
        } catch (_: UnsatisfiedLinkError) { false }
    }
    val present: Boolean get() = loaded

    @JvmStatic private external fun available(): Boolean
    @JvmStatic external fun setNetwork(interfaces: String, main: String, gateway: String)
    @JvmStatic external fun start(control: String, dir: String, host: String, key: ByteArray): Int
    /** Waits. Empty once the node has stopped. */
    @JvmStatic external fun nextEvent(): String
    @JvmStatic external fun login(): Int
    @JvmStatic external fun logout(): Int
    @JvmStatic external fun stop()
    /** A handle above zero, or why not: see `conns.go`. */
    @JvmStatic external fun open(ip: String, port: Int, ms: Int): Long
    @JvmStatic external fun read(id: Long, into: ByteArray, at: Int, size: Int): Int
    @JvmStatic external fun write(id: Long, bytes: ByteArray, at: Int, size: Int): Boolean
    @JvmStatic external fun close(id: Long)
    @JvmStatic external fun dropStreams()
}
