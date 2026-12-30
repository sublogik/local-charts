package com.sublogik.localcharts.ui

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.ImageFormat
import android.graphics.Matrix
import android.graphics.RectF
import android.graphics.SurfaceTexture
import android.hardware.camera2.CameraAccessException
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.StreamConfigurationMap
import android.media.Image
import android.media.ImageReader
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.util.Size
import android.view.Surface
import android.view.TextureView
import androidx.lifecycle.DefaultLifecycleObserver
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.LifecycleOwner
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.ReaderException
import com.google.zxing.common.HybridBinarizer
import com.google.zxing.qrcode.QRCodeReader

/** A dialog's surface may survive an activity stop. Only use it while both are ready. */
internal class ScanPreview<S : Any>(
    private val lifecycle: Lifecycle,
    private val open: (S, Opening) -> Unit,
    private val stop: () -> Unit,
    private val failed: () -> Unit
) : DefaultLifecycleObserver {
    /** Device callbacks and close run on main. Only the frame reader checks closed off main. */
    class Opening(private val failed: () -> Unit) {
        @Volatile var closed = false
            private set
        private var device: AutoCloseable? = null

        fun attach(camera: AutoCloseable): Boolean {
            if (closed) {
                camera.close()
                return false
            }
            device = camera
            return true
        }

        fun fail() { if (!closed) failed() }

        inline fun configure(work: () -> Unit) {
            if (closed) return
            try { work() }
            catch (_: CameraAccessException) { fail() }
            catch (_: SecurityException) { fail() }
            catch (_: IllegalStateException) { fail() }
            catch (_: IllegalArgumentException) { fail() }
        }

        fun close() {
            if (closed) return
            closed = true
            device?.close()
            device = null
        }
    }

    private var surface: S? = null
    private var opening: Opening? = null
    private var started = false

    init { lifecycle.addObserver(this) }

    override fun onStart(owner: LifecycleOwner) {
        started = true
        surface?.let(::available)
    }

    override fun onStop(owner: LifecycleOwner) {
        started = false
        pause()
    }

    override fun onDestroy(owner: LifecycleOwner) = close()

    fun available(surface: S) {
        if (this.surface !== surface) pause()
        this.surface = surface
        if (started && opening == null) {
            val next = Opening {
                close()
                failed()
            }
            opening = next
            open(surface, next)
        }
    }

    private fun pause() {
        opening?.close() ?: return
        opening = null
        stop()
    }

    fun destroyed() {
        surface = null
        pause()
    }

    fun close() {
        lifecycle.removeObserver(this)
        started = false
        destroyed()
    }
}

/** The camera's picture, read for QR codes on the phone itself. Nothing is saved or sent. */
@android.annotation.SuppressLint("ViewConstructor")
internal class ScanView(
    context: Context,
    /** On the main thread, for every code that is read. */
    private val found: (String) -> Unit,
    /** There is no camera, or another app has it. */
    failed: () -> Unit
) : TextureView(context), TextureView.SurfaceTextureListener {
    private val manager = context.getSystemService(CameraManager::class.java)
    // This handler outlives a pending open, even when its frame reader has already stopped.
    private val main = Handler(Looper.getMainLooper())
    private var picture: Surface? = null
    private var thread: HandlerThread? = null
    private var reader: ImageReader? = null
    private var size = Size(1280, 720)

    private val preview = ScanPreview((context as LifecycleOwner).lifecycle, ::open, ::stop, failed)

    init { surfaceTextureListener = this }

    override fun onSurfaceTextureAvailable(surface: SurfaceTexture, width: Int, height: Int) = preview.available(surface)
    override fun onSurfaceTextureSizeChanged(surface: SurfaceTexture, width: Int, height: Int) = fit()
    override fun onSurfaceTextureUpdated(surface: SurfaceTexture) {}
    override fun onSurfaceTextureDestroyed(surface: SurfaceTexture): Boolean {
        preview.destroyed()
        return true
    }

    @SuppressLint("MissingPermission") // The panel shows this view only after the user allowed the camera.
    private fun open(surface: SurfaceTexture, opening: ScanPreview.Opening) = opening.configure {
        val ids = manager.cameraIdList
        val id = ids.firstOrNull {
            manager.getCameraCharacteristics(it)[CameraCharacteristics.LENS_FACING] == CameraCharacteristics.LENS_FACING_BACK
        } ?: ids.firstOrNull() ?: return@configure opening.fail()
        val traits = manager.getCameraCharacteristics(id)
        val map: StreamConfigurationMap = traits[CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP]
            ?: return@configure opening.fail()
        // Enough for a code across half the picture, and no more work than that.
        val sizes = map.getOutputSizes(ImageFormat.YUV_420_888).orEmpty()
        size = sizes.filter { it.width in 960..1920 && it.height <= 1200 }.maxByOrNull { it.width * it.height }
            ?: sizes.maxByOrNull { it.width * it.height } ?: return@configure opening.fail()
        surface.setDefaultBufferSize(size.width, size.height)
        fit()
        val display = Surface(surface).also { picture = it }
        val worker = HandlerThread("scan").apply { start() }
        thread = worker
        val frames = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
        reader = frames
        val codes = CodeReader()
        frames.setOnImageAvailableListener({ from ->
            if (!opening.closed) try {
                val text = from.acquireLatestImage()?.use { read(it, codes) }
                if (text != null) main.post { if (!opening.closed) found(text) }
            } catch (_: IllegalStateException) {
                main.post { opening.fail() }
            }
        }, Handler(worker.looper))
        val focus = traits[CameraCharacteristics.CONTROL_AF_AVAILABLE_MODES]
            ?.contains(CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE) == true
        manager.openCamera(id, object : CameraDevice.StateCallback() {
            override fun onOpened(device: CameraDevice) {
                if (opening.attach(device)) opening.configure {
                    start(device, display, frames.surface, focus, opening)
                }
            }

            // Android can report either of these before onOpened.
            override fun onDisconnected(device: CameraDevice) {
                if (opening.attach(device)) opening.fail()
            }
            override fun onError(device: CameraDevice, error: Int) = onDisconnected(device)
        }, main)
    }

    @Suppress("DEPRECATION") // The replacement needs Android 9.
    private fun start(device: CameraDevice, picture: Surface, frames: Surface, focus: Boolean, opening: ScanPreview.Opening) {
        device.createCaptureSession(listOf(picture, frames), object : CameraCaptureSession.StateCallback() {
            override fun onConfigured(session: CameraCaptureSession) {
                if (opening.closed) return session.close()
                opening.configure {
                    val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
                        addTarget(picture)
                        addTarget(frames)
                        if (focus) set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
                    }.build()
                    session.setRepeatingRequest(request, null, main)
                }
            }
            override fun onConfigureFailed(session: CameraCaptureSession) = opening.fail()
        }, main)
    }

    private fun read(image: Image, codes: CodeReader): String? {
        val plane = image.planes[0]
        val row = plane.rowStride
        val bytes = ByteArray(row * image.height)
        plane.buffer.run { get(bytes, 0, minOf(remaining(), bytes.size)) }
        return codes.read(bytes, row, image.width, image.height)
    }

    /** Fills the view without stretching the picture, however the phone is held. */
    private fun fit() {
        if (width == 0 || height == 0) return
        @Suppress("DEPRECATION")
        val turn = when (display?.rotation) {
            Surface.ROTATION_90 -> 90
            Surface.ROTATION_180 -> 180
            Surface.ROTATION_270 -> 270
            else -> 0
        }
        val view = RectF(0f, 0f, width.toFloat(), height.toFloat())
        val matrix = Matrix()
        // The picture stands upright in a phone held upright, so its sides are swapped there.
        val across = turn % 180 == 0
        val wide = (if (across) size.height else size.width).toFloat()
        val high = (if (across) size.width else size.height).toFloat()
        val fill = maxOf(view.width() / wide, view.height() / high)
        if (across) matrix.setScale(wide * fill / view.width(), high * fill / view.height(), view.centerX(), view.centerY())
        else {
            matrix.setScale(high * fill / view.width(), wide * fill / view.height(), view.centerX(), view.centerY())
            matrix.postRotate(if (turn == 90) -90f else 90f, view.centerX(), view.centerY())
        }
        if (turn == 180) matrix.postRotate(180f, view.centerX(), view.centerY())
        setTransform(matrix)
    }

    fun close() = preview.close()

    private fun stop() {
        picture?.release()
        picture = null
        val frames = reader
        reader = null
        val worker = thread ?: return
        thread = null
        // On its own thread, which may be reading a picture out of it.
        if (frames != null) Handler(worker.looper).post { frames.close() }
        worker.quitSafely()
    }
}

/** Finds a QR code in a grey picture. */
internal class CodeReader {
    private val decoder = QRCodeReader()
    private val hints = mapOf(DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE), DecodeHintType.TRY_HARDER to true)

    /** Null without one. A code can be made to break the decoder in ways it does not announce, so whatever it throws
     * says the same: there is none here. */
    fun read(bytes: ByteArray, row: Int, width: Int, height: Int): String? = try {
        decoder.decode(BinaryBitmap(HybridBinarizer(PlanarYUVLuminanceSource(bytes, row, height, 0, 0, width, height, false))), hints).text
    } catch (_: ReaderException) { null } catch (_: RuntimeException) { null } finally { decoder.reset() }
}
