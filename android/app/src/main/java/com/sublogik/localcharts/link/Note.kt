package com.sublogik.localcharts.link

/** What there is to say about an IBKR chart: how it reaches this phone, or why it does not.
 * The words are in `ui/LinkText.kt`. */
enum class Say {
    UNPAIRED, REFUSED, UPDATE, LOCKED, NO_NETWORK, CONNECTING, APP_CLOSED, PC_OFFLINE, UNREACHABLE, FULL,
    /** This phone's key is in use by another connection. */
    ELSEWHERE,
    GATEWAY_CLOSED, GATEWAY_SIGNED_OUT, TAKEN, UPDATING,
    /** The only one that may be shown as live. */
    LIVE, DELAYED, SHUT, SILENT, LAST,
    UNKNOWN_SYMBOL, NO_INTERVAL, NO_PERMISSION, NO_NIGHT, NO_DATA, PAUSED, BUSY, TOO_MANY, TIMEOUT, FAILED;

    val saved: Boolean get() = this in NO_NETWORK..UNREACHABLE || this == UPDATING
}

/** [at] by this phone's clock, in milliseconds: when the prices were saved, or of when the last one is. */
data class Note(val say: Say, val at: Long? = null, val minutes: Int = 0)

internal fun Code.say(): Say = when (this) {
    Code.UNKNOWN_SYMBOL, Code.UNSUPPORTED_FEED -> Say.UNKNOWN_SYMBOL
    Code.UNSUPPORTED_INTERVAL -> Say.NO_INTERVAL
    Code.NOT_SUBSCRIBED -> Say.NO_PERMISSION
    Code.OVERNIGHT_UNAVAILABLE -> Say.NO_NIGHT
    Code.NO_DATA -> Say.NO_DATA
    Code.GATEWAY_CLOSED -> Say.GATEWAY_CLOSED
    Code.GATEWAY_SIGNED_OUT -> Say.GATEWAY_SIGNED_OUT
    Code.DATA_TAKEN -> Say.TAKEN
    Code.RATE_LIMITED -> Say.PAUSED
    Code.BUSY -> Say.BUSY
    Code.TOO_MANY -> Say.TOO_MANY
    Code.TIMEOUT -> Say.TIMEOUT
    Code.SUPERSEDED, Code.BAD_REQUEST, Code.UNKNOWN_TYPE, Code.FAILED -> Say.FAILED
}
