package com.sublogik.localcharts.ui

import android.content.Context
import android.text.format.DateUtils
import com.sublogik.localcharts.R
import com.sublogik.localcharts.link.ConnectionStage
import com.sublogik.localcharts.link.ConnectionStep
import com.sublogik.localcharts.link.LinkDiagnosis
import com.sublogik.localcharts.link.LinkView
import com.sublogik.localcharts.link.Note
import com.sublogik.localcharts.link.Phase
import com.sublogik.localcharts.link.RecoveryAction
import com.sublogik.localcharts.link.Say
import com.sublogik.localcharts.link.StepKind
import com.sublogik.localcharts.link.StepState
import com.sublogik.localcharts.model.Hours
import java.text.DateFormat
import java.util.Date

/** Only the time of day for today, otherwise with the date. */
internal fun moment(at: Long): String = (if (DateUtils.isToday(at)) DateFormat.getTimeInstance(DateFormat.SHORT)
    else DateFormat.getDateTimeInstance(DateFormat.SHORT, DateFormat.SHORT)).format(Date(at))
    .replace(' ', '\u00a0') // It stays on one line.

/** What a chart of the PC says about itself. Where its candles are not kept current now, their age comes first:
 * a small chart has no room for the end of a long sentence. */
internal fun Context.words(note: Note): String {
    val at = note.at?.let(::moment)
    fun saved(id: Int) = if (at == null) getString(id) else getString(R.string.say_saved, getString(id), at)
    fun last(id: Int) = if (at == null) getString(id)
        else getString(R.string.format_details, getString(R.string.say_last, at), getString(id))
    return when (note.say) {
        Say.LIVE -> getString(R.string.say_live)
        // The PC says so only while its candles go on. After that it says one of the next three.
        Say.DELAYED -> getString(R.string.say_delayed, note.minutes)
        Say.SHUT -> if (at == null) getString(R.string.say_shut) else getString(R.string.format_details, getString(R.string.say_shut), at)
        Say.SILENT -> getString(if (at == null) R.string.say_updating else R.string.say_quiet, at)
        Say.LAST -> getString(if (at == null) R.string.say_updating else R.string.say_last, at)
        Say.GATEWAY_CLOSED -> last(R.string.say_gateway)
        Say.GATEWAY_SIGNED_OUT -> last(R.string.say_signed_out)
        Say.TAKEN -> last(R.string.say_taken)
        Say.UNPAIRED -> saved(R.string.say_unpaired)
        Say.REFUSED -> saved(R.string.say_refused)
        Say.UPDATE -> saved(R.string.say_update)
        Say.LOCKED -> saved(R.string.say_locked)
        Say.NO_NETWORK -> saved(R.string.say_no_network)
        Say.CONNECTING -> saved(R.string.link_connecting)
        Say.APP_CLOSED -> saved(R.string.say_app_closed)
        Say.PC_OFFLINE -> saved(R.string.say_pc_offline)
        Say.UNREACHABLE -> saved(R.string.say_unreachable)
        Say.FULL -> saved(R.string.say_full)
        Say.ELSEWHERE -> saved(R.string.say_elsewhere)
        Say.UPDATING -> saved(R.string.say_updating)
        Say.UNKNOWN_SYMBOL -> saved(R.string.say_unknown)
        Say.NO_INTERVAL -> saved(R.string.say_no_interval)
        Say.NO_PERMISSION -> saved(R.string.say_no_permission)
        Say.NO_NIGHT -> saved(R.string.say_no_night)
        Say.NO_DATA -> saved(R.string.say_no_data)
        Say.PAUSED -> saved(R.string.say_paused)
        Say.BUSY -> saved(R.string.say_busy)
        Say.TOO_MANY -> saved(R.string.say_too_many)
        Say.TIMEOUT -> saved(R.string.say_timeout)
        Say.FAILED -> saved(R.string.say_failed)
    }
}

internal fun Palette.color(note: Note): Int = when (note.say) {
    Say.LIVE -> success
    Say.UNPAIRED, Say.DELAYED, Say.SHUT, Say.LAST -> muted
    else -> amber
}

/** Fits in the corner of a chart. The rest needs a line of its own. */
internal val Note.brief: Boolean get() = say in Say.UPDATING..Say.LAST

/** The way out that the user has, where there is one. */
internal enum class Way { NONE, RETRY, ADD, SHORTER, OTHER }

internal val Note.way: Way get() = when (say) {
    Say.UNPAIRED, Say.REFUSED -> Way.ADD
    Say.NO_NIGHT -> Way.SHORTER
    Say.UNKNOWN_SYMBOL, Say.NO_PERMISSION -> Way.OTHER
    Say.UPDATE, Say.LOCKED, Say.APP_CLOSED, Say.PC_OFFLINE, Say.UNREACHABLE, Say.FULL, Say.ELSEWHERE, Say.NO_DATA, Say.BUSY, Say.TOO_MANY,
    Say.TIMEOUT, Say.FAILED -> Way.RETRY
    else -> Way.NONE
}

internal val Note.waits: Boolean get() = say == Say.CONNECTING || say == Say.UPDATING || say == Say.PAUSED

/** One line for the settings. */
internal fun Context.summary(view: LinkView): String = getString(when (view.phase) {
    Phase.UNPAIRED, Phase.LOADING -> R.string.link_hint
    Phase.OPEN -> if (view.tailscale) R.string.link_away else R.string.link_home
    Phase.REFUSED -> R.string.link_again
    Phase.UPDATE -> R.string.say_update
    Phase.LOCKED -> R.string.say_locked
    Phase.NO_NETWORK -> R.string.say_no_network
    Phase.ASLEEP -> R.string.link_added
    Phase.DIALING, Phase.WAITING -> if (view.trouble == null || view.trouble == Say.CONNECTING) R.string.link_connecting
        else R.string.link_lost
})

/** On the chart's button. */
internal fun Context.label(hours: Hours): String = getString(when (hours) {
    Hours.REGULAR -> R.string.rth
    Hours.EXTENDED, Hours.EXTENDED_DAYS -> R.string.eth
    Hours.ALL -> R.string.session_all
    Hours.EXCHANGES -> R.string.session_most
})

/** In a list. */
internal fun Context.name(hours: Hours): String = getString(when (hours) {
    Hours.REGULAR -> R.string.rth
    Hours.EXTENDED -> R.string.eth
    Hours.ALL -> R.string.session_all_name
    Hours.EXCHANGES -> R.string.session_most_name
    Hours.EXTENDED_DAYS -> R.string.session_days
})

internal fun Context.stageHeadline(diagnosis: LinkDiagnosis, view: LinkView): String = when (diagnosis.stage) {
    ConnectionStage.UNPAIRED -> getString(R.string.link_hint)
    ConnectionStage.STANDBY -> getString(R.string.link_stage_headline_standby)
    ConnectionStage.CHECKING_REACHABILITY -> getString(R.string.link_stage_headline_checking)
    ConnectionStage.VERIFYING_IDENTITY -> getString(R.string.link_stage_headline_verifying)
    ConnectionStage.CONNECTED_LOCAL -> getString(R.string.link_home)
    ConnectionStage.CONNECTED_REMOTE -> getString(R.string.link_away)
    ConnectionStage.CONNECTED_GATEWAY_ISSUE ->
        if (view.tailscale) getString(R.string.link_away) else getString(R.string.link_home)
    ConnectionStage.IDENTITY_MISMATCH -> getString(R.string.link_stage_headline_mismatch)
    ConnectionStage.REVOKED -> getString(R.string.link_stage_headline_revoked)
    ConnectionStage.OFFLINE -> view.trouble?.takeIf { it != Say.CONNECTING }?.let { words(Note(it)) }
        ?: getString(R.string.link_lost)
    ConnectionStage.RECOVERY_REQUIRED -> when {
        view.phase == Phase.LOCKED -> getString(R.string.say_locked)
        view.phase == Phase.UPDATE -> getString(R.string.say_update)
        view.trouble != null && view.trouble != Say.CONNECTING -> words(Note(view.trouble))
        else -> summary(view)
    }
}

internal fun Context.stepLabel(kind: StepKind): String = getString(when (kind) {
    StepKind.REACHABILITY -> R.string.link_stage_reachability
    StepKind.IDENTITY -> R.string.link_stage_identity
    StepKind.FEED -> R.string.link_stage_feed
})

internal fun Context.stepStatus(step: ConnectionStep, diagnosis: LinkDiagnosis): String = getString(when (step.kind) {
    StepKind.REACHABILITY -> when (step.state) {
        StepState.ACTIVE -> R.string.link_step_checking
        StepState.DONE -> R.string.link_step_done
        StepState.ERROR, StepState.WARN -> R.string.link_step_failed
        StepState.IDLE -> R.string.link_step_idle
    }
    StepKind.IDENTITY -> when (step.state) {
        StepState.ACTIVE -> R.string.link_step_verifying
        StepState.DONE -> R.string.link_step_verified
        StepState.ERROR -> when (diagnosis.stage) {
            ConnectionStage.IDENTITY_MISMATCH -> R.string.link_step_mismatch
            ConnectionStage.REVOKED -> R.string.link_step_revoked
            else -> R.string.link_step_failed
        }
        StepState.WARN -> R.string.link_step_failed
        StepState.IDLE -> R.string.link_step_idle
    }
    StepKind.FEED -> when (step.state) {
        StepState.DONE -> if (diagnosis.stage == ConnectionStage.CONNECTED_REMOTE) {
            R.string.link_step_connected_remote
        } else {
            R.string.link_step_connected_local
        }
        StepState.WARN -> if (diagnosis.stage == ConnectionStage.CONNECTED_GATEWAY_ISSUE) {
            R.string.link_step_gateway_needed
        } else {
            R.string.link_step_offline
        }
        StepState.ERROR -> if (diagnosis.stage == ConnectionStage.REVOKED) {
            R.string.link_step_revoked
        } else {
            R.string.link_step_offline
        }
        StepState.ACTIVE -> R.string.link_step_checking
        StepState.IDLE -> R.string.link_step_idle
    }
})

internal fun Context.recoveryHint(diagnosis: LinkDiagnosis, view: LinkView): String? = when (diagnosis.stage) {
    ConnectionStage.IDENTITY_MISMATCH -> getString(R.string.link_recovery_mismatch)
    ConnectionStage.REVOKED -> getString(R.string.link_recovery_revoked)
    ConnectionStage.CONNECTED_GATEWAY_ISSUE -> getString(R.string.link_recovery_gateway)
    ConnectionStage.OFFLINE -> when (view.trouble) {
        Say.APP_CLOSED -> getString(R.string.link_recovery_app_closed)
        else -> getString(R.string.link_recovery_offline)
    }
    ConnectionStage.RECOVERY_REQUIRED -> when (diagnosis.recovery) {
        RecoveryAction.FIX_REMOTE_ACCOUNT -> getString(R.string.link_recovery_remote_account)
        RecoveryAction.UNLOCK_DEVICE -> getString(R.string.link_recovery_unlock)
        RecoveryAction.UPDATE_APPS -> getString(R.string.link_recovery_update)
        RecoveryAction.REPAIR -> getString(R.string.link_recovery_revoked)
        else -> getString(R.string.link_recovery_offline)
    }
    else -> null
}
