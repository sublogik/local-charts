package com.sublogik.localcharts.ui

import android.Manifest
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.PackageManager
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import androidx.lifecycle.LifecycleRegistry
import androidx.test.platform.app.InstrumentationRegistry
import org.junit.Assert.*
import org.junit.Assume.assumeTrue
import org.junit.Test
import java.util.concurrent.LinkedBlockingQueue
import java.util.concurrent.TimeUnit

/** Only on an emulator with a virtual camera and the camera permission granted. */
class ScanCameraTest {
    private class Screen(context: Context) : ContextWrapper(context), LifecycleOwner {
        override val lifecycle = LifecycleRegistry(this)
    }

    @Test fun stoppingAndRestartingWithTheSamePreviewSurface() {
        val runner = InstrumentationRegistry.getInstrumentation()
        val app = runner.targetContext
        assumeTrue(Build.HARDWARE == "ranchu" || Build.HARDWARE == "goldfish")
        assumeTrue(app.checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED)
        val manager = app.getSystemService(CameraManager::class.java)
        val back = manager.cameraIdList.firstOrNull {
            manager.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK
        }
        assumeTrue(back != null)
        val events = LinkedBlockingQueue<String>()
        val watch = object : CameraManager.AvailabilityCallback() {
            override fun onCameraAvailable(id: String) { if (id == back) events.add("free") }
            override fun onCameraUnavailable(id: String) { if (id == back) events.add("busy") }
        }
        manager.registerAvailabilityCallback(watch, Handler(Looper.getMainLooper()))
        val texture = SurfaceTexture(false)
        lateinit var screen: Screen
        var view: ScanView? = null
        fun expect(event: String) = assertEquals(event, events.poll(20, TimeUnit.SECONDS))
        try {
            expect("free")
            runner.runOnMainSync {
                screen = Screen(app)
                screen.lifecycle.currentState = Lifecycle.State.STARTED
                view = ScanView(screen, {}, { events.add("failed") })
                view!!.onSurfaceTextureAvailable(texture, 480, 480)
            }
            expect("busy")
            runner.runOnMainSync { screen.lifecycle.currentState = Lifecycle.State.CREATED }
            expect("free")
            runner.runOnMainSync { screen.lifecycle.currentState = Lifecycle.State.STARTED }
            expect("busy")
            runner.runOnMainSync { view!!.close() }
            expect("free")
            assertTrue(events.isEmpty())
        } finally {
            runner.runOnMainSync { view?.close() }
            manager.unregisterAvailabilityCallback(watch)
            texture.release()
        }
    }
}
