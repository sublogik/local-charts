package com.sublogik.localcharts.link

import com.sublogik.localcharts.link.tailnet.TailnetNode
import org.junit.Assert.*
import org.junit.Test

class LinkStageTest {
    @Test fun unpairedAndLocalLanRemainAccountFreePrimaryPath() {
        val unpaired = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.UNPAIRED, paired = false),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.UNPAIRED, unpaired.stage)
        assertEquals(TransportKind.NONE, unpaired.transport)
        assertFalse(unpaired.shouldRepair)
        assertFalse(unpaired.remoteConfigured)
        assertTrue(unpaired.ibkrDesktopRequired)

        val local = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.OPEN, paired = true, tailscale = false, hasLocalRoute = true),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.CONNECTED_LOCAL, local.stage)
        assertEquals(TransportKind.LOCAL_LAN, local.transport)
        assertEquals(RecoveryAction.NONE, local.recovery)
        assertTrue(local.steps.all { it.state == StepState.DONE })
        assertFalse(local.remoteConfigured)
    }

    @Test fun dialingTransitionsThroughReachabilityThenVerifyingIdentity() {
        val checking = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.DIALING, paired = true, verifying = false),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.CHECKING_REACHABILITY, checking.stage)
        assertEquals(
            listOf(StepState.ACTIVE, StepState.IDLE, StepState.IDLE),
            checking.steps.map { it.state }
        )

        val verifying = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.DIALING, paired = true, verifying = true, tailscale = true),
            TailnetNode.State.READY
        )
        assertEquals(ConnectionStage.VERIFYING_IDENTITY, verifying.stage)
        assertEquals(TransportKind.REMOTE_TAILSCALE, verifying.transport)
        assertEquals(
            listOf(StepState.DONE, StepState.ACTIVE, StepState.IDLE),
            verifying.steps.map { it.state }
        )
    }

    @Test fun remoteTailscaleConnectedAndRecoveryStatesAreExplicit() {
        val remoteOk = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.OPEN, paired = true, tailscale = true, hasRemoteRoute = true),
            TailnetNode.State.READY
        )
        assertEquals(ConnectionStage.CONNECTED_REMOTE, remoteOk.stage)
        assertEquals(TransportKind.REMOTE_TAILSCALE, remoteOk.transport)
        assertTrue(remoteOk.remoteConfigured)
        assertTrue(remoteOk.steps.all { it.state == StepState.DONE })

        // Unreachable while away with optional Tailscale not signed in -> suggests optional remote setup, NEVER re-pair.
        val awayNoTailscale = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.WAITING, paired = true, trouble = Say.UNREACHABLE),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.OFFLINE, awayNoTailscale.stage)
        assertEquals(RecoveryAction.SETUP_REMOTE, awayNoTailscale.recovery)
        assertFalse(awayNoTailscale.shouldRepair)

        // PC asleep / app closed -> OFFLINE + RETRY, NEVER re-pair.
        for (reason in listOf(Say.PC_OFFLINE, Say.APP_CLOSED)) {
            val asleep = LinkDiagnostics.evaluate(
                LinkView(phase = Phase.WAITING, paired = true, trouble = reason),
                TailnetNode.State.READY
            )
            assertEquals(ConnectionStage.OFFLINE, asleep.stage)
            assertEquals(RecoveryAction.RETRY, asleep.recovery)
            assertFalse(asleep.shouldRepair)
        }

        // Tailscale expired / needs approval / wrong account -> FIX_REMOTE_ACCOUNT, NEVER re-pair.
        for (state in listOf(TailnetNode.State.EXPIRED, TailnetNode.State.APPROVAL, TailnetNode.State.PAUSED)) {
            val badTailnet = LinkDiagnostics.evaluate(
                LinkView(phase = Phase.WAITING, paired = true, trouble = Say.UNREACHABLE),
                state
            )
            assertEquals(ConnectionStage.RECOVERY_REQUIRED, badTailnet.stage)
            assertEquals(RecoveryAction.FIX_REMOTE_ACCOUNT, badTailnet.recovery)
            assertFalse(badTailnet.shouldRepair)
        }
        val wrongAccount = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.WAITING, paired = true, trouble = Say.UNREACHABLE, otherAccount = true),
            TailnetNode.State.READY
        )
        assertEquals(ConnectionStage.RECOVERY_REQUIRED, wrongAccount.stage)
        assertEquals(RecoveryAction.FIX_REMOTE_ACCOUNT, wrongAccount.recovery)
        assertFalse(wrongAccount.shouldRepair)
    }

    @Test fun identityMismatchBlocksConnectionAndOnlyRevokedRequestsRepair() {
        val mismatch = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.WAITING, paired = true, trouble = Say.UNREACHABLE, identityMismatch = true),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.IDENTITY_MISMATCH, mismatch.stage)
        assertEquals(listOf(StepState.DONE, StepState.ERROR, StepState.IDLE), mismatch.steps.map { it.state })
        assertEquals(RecoveryAction.RETRY, mismatch.recovery)
        assertFalse(mismatch.shouldRepair)

        val pairingMismatch = LinkDiagnostics.evaluate(
            LinkView(
                phase = Phase.UNPAIRED,
                paired = false,
                pairing = Pairing("123 456", 10_000L, Pairing.Result.OTHER, sent = false),
                identityMismatch = true
            ),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.IDENTITY_MISMATCH, pairingMismatch.stage)
        assertFalse(pairingMismatch.shouldRepair)

        val revoked = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.REFUSED, paired = true),
            TailnetNode.State.READY
        )
        assertEquals(ConnectionStage.REVOKED, revoked.stage)
        assertEquals(listOf(StepState.DONE, StepState.ERROR, StepState.ERROR), revoked.steps.map { it.state })
        assertEquals(RecoveryAction.REPAIR, revoked.recovery)
        assertTrue(revoked.shouldRepair)
    }

    @Test fun gatewayClosedOrSignedOutDisclosesIbkrDesktopRequirement() {
        for (trouble in listOf(Say.GATEWAY_CLOSED, Say.GATEWAY_SIGNED_OUT)) {
            val diag = LinkDiagnostics.evaluate(
                LinkView(phase = Phase.OPEN, paired = true, trouble = trouble, tailscale = false),
                TailnetNode.State.OFF
            )
            assertEquals(ConnectionStage.CONNECTED_GATEWAY_ISSUE, diag.stage)
            assertEquals(listOf(StepState.DONE, StepState.DONE, StepState.WARN), diag.steps.map { it.state })
            assertEquals(RecoveryAction.OPEN_GATEWAY, diag.recovery)
            assertFalse(diag.shouldRepair)
            assertTrue(diag.ibkrDesktopRequired)
        }
    }

    @Test fun lockedKeystoreAndVersionMismatchGiveSpecificRecoveryWithoutRepair() {
        val locked = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.LOCKED, paired = true),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.RECOVERY_REQUIRED, locked.stage)
        assertEquals(RecoveryAction.UNLOCK_DEVICE, locked.recovery)
        assertFalse(locked.shouldRepair)

        val update = LinkDiagnostics.evaluate(
            LinkView(phase = Phase.UPDATE, paired = true),
            TailnetNode.State.OFF
        )
        assertEquals(ConnectionStage.RECOVERY_REQUIRED, update.stage)
        assertEquals(RecoveryAction.UPDATE_APPS, update.recovery)
        assertFalse(update.shouldRepair)
    }
}
