package com.sublogik.localcharts.ui

import androidx.lifecycle.Lifecycle.State
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import org.junit.Assert.*
import org.junit.Test

class ScanPreviewTest : LifecycleOwner {
    override val lifecycle = LifecycleRegistry.createUnsafe(this)
    private val opened = mutableListOf<Int>()
    private var live: Int? = null
    private var failures = 0
    private val openings = mutableListOf<ScanPreview.Opening>()
    private val preview = ScanPreview<Int>(lifecycle, { surface, opening ->
        openings.add(opening)
        assertNull("only one camera", live)
        opened.add(surface)
        live = surface
    }, { live = null }, { failures++ })

    @Test fun aConfigurationFailureReleasesTheCameraAndIsReportedOnce() {
        lifecycle.currentState = State.STARTED
        preview.available(1)
        var closed = 0
        val opening = openings.single()
        assertTrue(opening.attach { closed++ })
        opening.configure { throw IllegalStateException("camera disconnected") }
        assertEquals(1, closed)
        assertNull(live)
        assertEquals(1, failures)
        opening.configure { fail("no late capture request") }
        opening.fail()
        assertEquals(1, failures)
    }

    @Test fun aCameraThatOpensLateBelongsToThePreviewThatAskedForIt() {
        lifecycle.currentState = State.STARTED
        preview.available(1)
        preview.destroyed()
        preview.available(2)
        var closed = 0
        assertFalse(openings.first().attach { closed++ })
        assertTrue(openings.first().closed)
        assertEquals(1, closed)
        assertTrue(openings.last().attach { closed++ })
        lifecycle.currentState = State.CREATED
        preview.close()
        assertEquals(2, closed)
    }

    @Test fun leavingAndReturningWithTheSameSurface() {
        lifecycle.currentState = State.STARTED
        preview.available(1)
        assertEquals(1, live)
        lifecycle.currentState = State.CREATED
        assertNull("a surviving dialog surface must not keep the camera", live)
        lifecycle.currentState = State.STARTED
        assertEquals(listOf(1, 1), opened)
        preview.close()
        assertNull(live)
        lifecycle.currentState = State.CREATED
        lifecycle.currentState = State.STARTED
        preview.available(2)
        assertNull("closing the scanner is permanent", live)
    }

    @Test fun onlyTheCurrentSurfaceOpensAndOnlyWhileStarted() {
        lifecycle.currentState = State.CREATED
        preview.available(1)
        assertNull(live)
        preview.destroyed()
        lifecycle.currentState = State.STARTED
        assertTrue(opened.isEmpty())
        preview.available(2)
        preview.destroyed()
        assertNull(live)
        preview.available(3)
        assertEquals(listOf(2, 3), opened)
        lifecycle.currentState = State.DESTROYED
        assertNull(live)
    }
}
