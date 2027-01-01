package com.sublogik.localcharts.link

import com.sublogik.localcharts.link.tailnet.TailnetNode

internal enum class ConnectionStage {
    UNPAIRED,
    STANDBY,
    CHECKING_REACHABILITY,
    VERIFYING_IDENTITY,
    CONNECTED_LOCAL,
    CONNECTED_REMOTE,
    CONNECTED_GATEWAY_ISSUE,
    OFFLINE,
    IDENTITY_MISMATCH,
    REVOKED,
    RECOVERY_REQUIRED
}

internal enum class TransportKind { NONE, LOCAL_LAN, REMOTE_TAILSCALE }

internal enum class StepKind { REACHABILITY, IDENTITY, FEED }

internal enum class StepState { IDLE, ACTIVE, DONE, WARN, ERROR }

internal data class ConnectionStep(val kind: StepKind, val state: StepState)

internal enum class RecoveryAction {
    NONE,
    RETRY,
    REPAIR,
    SETUP_REMOTE,
    FIX_REMOTE_ACCOUNT,
    OPEN_GATEWAY,
    UNLOCK_DEVICE,
    UPDATE_APPS
}

/** Deterministic stage & recovery view derived from [LinkView] and optional [TailnetNode.State].
 * Keeps account-free local LAN pairing as the primary path and never suggests re-pairing when
 * the PC is simply asleep, closed, or temporarily unreachable. */
internal data class LinkDiagnosis(
    val stage: ConnectionStage,
    val transport: TransportKind,
    val steps: List<ConnectionStep>,
    val recovery: RecoveryAction,
    val shouldRepair: Boolean,
    val remoteConfigured: Boolean,
    val remoteAvailable: Boolean,
    val ibkrDesktopRequired: Boolean = true
)

internal object LinkDiagnostics {
    fun evaluate(view: LinkView, tailnet: TailnetNode.State): LinkDiagnosis {
        val remoteAvailable = tailnet != TailnetNode.State.ABSENT
        val remoteConfigured = tailnet == TailnetNode.State.READY ||
            tailnet == TailnetNode.State.RESTING ||
            tailnet == TailnetNode.State.STARTING ||
            tailnet == TailnetNode.State.SILENT ||
            tailnet == TailnetNode.State.PAUSED ||
            tailnet == TailnetNode.State.EXPIRED ||
            tailnet == TailnetNode.State.APPROVAL
        val remoteProblem = when {
            view.otherAccount -> true
            tailnet == TailnetNode.State.EXPIRED || tailnet == TailnetNode.State.APPROVAL ||
                tailnet == TailnetNode.State.PAUSED || tailnet == TailnetNode.State.LOCKED -> true
            else -> false
        }

        val pairing = view.pairing
        if (pairing != null) {
            return when (pairing.result) {
                null -> if (pairing.sent || view.verifying) {
                    LinkDiagnosis(
                        stage = ConnectionStage.VERIFYING_IDENTITY,
                        transport = TransportKind.NONE,
                        steps = listOf(
                            ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                            ConnectionStep(StepKind.IDENTITY, StepState.ACTIVE),
                            ConnectionStep(StepKind.FEED, StepState.IDLE)
                        ),
                        recovery = RecoveryAction.NONE,
                        shouldRepair = false,
                        remoteConfigured = remoteConfigured,
                        remoteAvailable = remoteAvailable
                    )
                } else {
                    LinkDiagnosis(
                        stage = ConnectionStage.CHECKING_REACHABILITY,
                        transport = TransportKind.NONE,
                        steps = listOf(
                            ConnectionStep(StepKind.REACHABILITY, StepState.ACTIVE),
                            ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                            ConnectionStep(StepKind.FEED, StepState.IDLE)
                        ),
                        recovery = RecoveryAction.NONE,
                        shouldRepair = false,
                        remoteConfigured = remoteConfigured,
                        remoteAvailable = remoteAvailable
                    )
                }
                Pairing.Result.DONE -> connected(view, remoteConfigured, remoteAvailable)
                Pairing.Result.OTHER -> LinkDiagnosis(
                    stage = ConnectionStage.IDENTITY_MISMATCH,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.RETRY,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                Pairing.Result.UNREACHABLE -> LinkDiagnosis(
                    stage = ConnectionStage.OFFLINE,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.ERROR),
                        ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = when {
                        remoteProblem -> RecoveryAction.FIX_REMOTE_ACCOUNT
                        remoteAvailable && !remoteConfigured -> RecoveryAction.SETUP_REMOTE
                        else -> RecoveryAction.RETRY
                    },
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                Pairing.Result.DEAD, Pairing.Result.EXPIRED, Pairing.Result.NOT_ALLOWED -> LinkDiagnosis(
                    stage = ConnectionStage.RECOVERY_REQUIRED,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.REPAIR,
                    shouldRepair = true,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                Pairing.Result.UNSAVED -> LinkDiagnosis(
                    stage = ConnectionStage.RECOVERY_REQUIRED,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.UNLOCK_DEVICE,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
            }
        }

        if (!view.paired || view.phase == Phase.UNPAIRED) {
            return LinkDiagnosis(
                stage = ConnectionStage.UNPAIRED,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.IDLE),
                    ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                    ConnectionStep(StepKind.FEED, StepState.IDLE)
                ),
                recovery = RecoveryAction.NONE,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
        }

        return when (view.phase) {
            Phase.OPEN -> connected(view, remoteConfigured, remoteAvailable)
            Phase.REFUSED -> LinkDiagnosis(
                stage = ConnectionStage.REVOKED,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                    ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                    ConnectionStep(StepKind.FEED, StepState.ERROR)
                ),
                recovery = RecoveryAction.REPAIR,
                shouldRepair = true,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
            Phase.LOCKED -> LinkDiagnosis(
                stage = ConnectionStage.RECOVERY_REQUIRED,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.IDLE),
                    ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                    ConnectionStep(StepKind.FEED, StepState.IDLE)
                ),
                recovery = RecoveryAction.UNLOCK_DEVICE,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
            Phase.UPDATE -> LinkDiagnosis(
                stage = ConnectionStage.RECOVERY_REQUIRED,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                    ConnectionStep(StepKind.IDENTITY, StepState.DONE),
                    ConnectionStep(StepKind.FEED, StepState.ERROR)
                ),
                recovery = RecoveryAction.UPDATE_APPS,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
            Phase.NO_NETWORK -> LinkDiagnosis(
                stage = ConnectionStage.OFFLINE,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.ERROR),
                    ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                    ConnectionStep(StepKind.FEED, StepState.IDLE)
                ),
                recovery = RecoveryAction.RETRY,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
            Phase.DIALING -> when {
                view.identityMismatch -> LinkDiagnosis(
                    stage = ConnectionStage.IDENTITY_MISMATCH,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.RETRY,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                view.verifying -> LinkDiagnosis(
                    stage = ConnectionStage.VERIFYING_IDENTITY,
                    transport = if (view.tailscale) TransportKind.REMOTE_TAILSCALE else TransportKind.LOCAL_LAN,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.ACTIVE),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.NONE,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                else -> LinkDiagnosis(
                    stage = ConnectionStage.CHECKING_REACHABILITY,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.ACTIVE),
                        ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.NONE,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
            }
            Phase.WAITING -> when {
                view.identityMismatch -> LinkDiagnosis(
                    stage = ConnectionStage.IDENTITY_MISMATCH,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.ERROR),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.RETRY,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                remoteProblem -> LinkDiagnosis(
                    stage = ConnectionStage.RECOVERY_REQUIRED,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.ERROR),
                        ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = RecoveryAction.FIX_REMOTE_ACCOUNT,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                view.trouble == Say.FULL || view.trouble == Say.ELSEWHERE -> LinkDiagnosis(
                    stage = ConnectionStage.RECOVERY_REQUIRED,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                        ConnectionStep(StepKind.IDENTITY, StepState.DONE),
                        ConnectionStep(StepKind.FEED, StepState.WARN)
                    ),
                    recovery = RecoveryAction.RETRY,
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
                else -> LinkDiagnosis(
                    stage = ConnectionStage.OFFLINE,
                    transport = TransportKind.NONE,
                    steps = listOf(
                        ConnectionStep(StepKind.REACHABILITY, StepState.ERROR),
                        ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                        ConnectionStep(StepKind.FEED, StepState.IDLE)
                    ),
                    recovery = if (view.trouble == Say.UNREACHABLE && remoteAvailable && !remoteConfigured) {
                        RecoveryAction.SETUP_REMOTE
                    } else {
                        RecoveryAction.RETRY
                    },
                    shouldRepair = false,
                    remoteConfigured = remoteConfigured,
                    remoteAvailable = remoteAvailable
                )
            }
            Phase.ASLEEP, Phase.LOADING -> LinkDiagnosis(
                stage = ConnectionStage.STANDBY,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.IDLE),
                    ConnectionStep(StepKind.IDENTITY, StepState.DONE),
                    ConnectionStep(StepKind.FEED, StepState.IDLE)
                ),
                recovery = RecoveryAction.NONE,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
            Phase.UNPAIRED -> LinkDiagnosis(
                stage = ConnectionStage.UNPAIRED,
                transport = TransportKind.NONE,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.IDLE),
                    ConnectionStep(StepKind.IDENTITY, StepState.IDLE),
                    ConnectionStep(StepKind.FEED, StepState.IDLE)
                ),
                recovery = RecoveryAction.NONE,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
        }
    }

    private fun connected(
        view: LinkView,
        remoteConfigured: Boolean,
        remoteAvailable: Boolean
    ): LinkDiagnosis {
        val transport = if (view.tailscale) TransportKind.REMOTE_TAILSCALE else TransportKind.LOCAL_LAN
        val gatewayIssue = view.trouble == Say.GATEWAY_CLOSED || view.trouble == Say.GATEWAY_SIGNED_OUT
        return if (gatewayIssue) {
            LinkDiagnosis(
                stage = ConnectionStage.CONNECTED_GATEWAY_ISSUE,
                transport = transport,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                    ConnectionStep(StepKind.IDENTITY, StepState.DONE),
                    ConnectionStep(StepKind.FEED, StepState.WARN)
                ),
                recovery = RecoveryAction.OPEN_GATEWAY,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
        } else {
            LinkDiagnosis(
                stage = if (view.tailscale) ConnectionStage.CONNECTED_REMOTE else ConnectionStage.CONNECTED_LOCAL,
                transport = transport,
                steps = listOf(
                    ConnectionStep(StepKind.REACHABILITY, StepState.DONE),
                    ConnectionStep(StepKind.IDENTITY, StepState.DONE),
                    ConnectionStep(StepKind.FEED, StepState.DONE)
                ),
                recovery = RecoveryAction.NONE,
                shouldRepair = false,
                remoteConfigured = remoteConfigured,
                remoteAvailable = remoteAvailable
            )
        }
    }
}
