package io.github.datadiverru.opal

import android.Manifest
import android.app.Activity
import android.content.Intent
import android.content.pm.PackageManager
import android.graphics.Color
import android.graphics.ImageFormat
import android.graphics.SurfaceTexture
import android.graphics.drawable.GradientDrawable
import android.hardware.camera2.CameraCaptureSession
import android.hardware.camera2.CameraCharacteristics
import android.hardware.camera2.CameraDevice
import android.hardware.camera2.CameraManager
import android.hardware.camera2.CaptureRequest
import android.hardware.camera2.params.OutputConfiguration
import android.hardware.camera2.params.SessionConfiguration
import android.media.ImageReader
import android.os.Bundle
import android.os.Handler
import android.os.HandlerThread
import android.util.Size
import android.view.Gravity
import android.view.Surface
import android.view.TextureView
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.TextView
import com.google.zxing.BarcodeFormat
import com.google.zxing.BinaryBitmap
import com.google.zxing.DecodeHintType
import com.google.zxing.MultiFormatReader
import com.google.zxing.NotFoundException
import com.google.zxing.PlanarYUVLuminanceSource
import com.google.zxing.common.HybridBinarizer
import java.util.concurrent.Executor
import kotlin.math.abs

/**
 * Сканер QR-приглашений. Камера (Camera2) и распознавание (ZXing) — прямо в
 * телефоне, без сети и без сервисов Google. Кадры нигде не сохраняются: каждый
 * сразу разбирается и выбрасывается. Окно закрывается, как только код прочитан,
 * и возвращает его текст ([EXTRA_TEXT]); проверяет его уже ядро Опала.
 */
class ScanActivity : Activity() {
    /** Текст на языке интерфейса (Lang.kt). */
    private fun t(ru: String, en: String) = Lang.t(this, ru, en)

    private lateinit var preview: TextureView
    private var thread: HandlerThread? = null
    private var handler: Handler? = null
    private var camera: CameraDevice? = null
    private var session: CameraCaptureSession? = null
    private var reader: ImageReader? = null
    private val decoder = MultiFormatReader().apply {
        setHints(
            mapOf(
                DecodeHintType.POSSIBLE_FORMATS to listOf(BarcodeFormat.QR_CODE),
                DecodeHintType.TRY_HARDER to true,
            ),
        )
    }
    @Volatile private var done = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        setContentView(layout())
    }

    override fun onResume() {
        super.onResume()
        if (checkSelfPermission(Manifest.permission.CAMERA) == PackageManager.PERMISSION_GRANTED) {
            start()
        } else {
            requestPermissions(arrayOf(Manifest.permission.CAMERA), REQUEST_CAMERA)
        }
    }

    override fun onPause() {
        stop()
        super.onPause()
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        if (requestCode != REQUEST_CAMERA) return
        if (grantResults.firstOrNull() != PackageManager.PERMISSION_GRANTED) {
            setResult(RESULT_CANCELED, Intent().putExtra(EXTRA_DENIED, true))
            finish()
        }
        // Разрешили — камеру запустит onResume, он придёт следом.
    }

    private fun layout(): FrameLayout {
        val root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        val metrics = resources.displayMetrics
        val (w, h) = coverSize(metrics.widthPixels, metrics.heightPixels)
        preview = TextureView(this)
        root.addView(preview, FrameLayout.LayoutParams(w, h, Gravity.CENTER))

        val side = (minOf(metrics.widthPixels, metrics.heightPixels) * 0.7f).toInt()
        val frame = FrameLayout(this).apply {
            background = GradientDrawable().apply {
                cornerRadius = 28f * metrics.density
                setStroke((3 * metrics.density).toInt(), Color.argb(230, 0xE8, 0xF1, 0xF8))
            }
        }
        root.addView(frame, FrameLayout.LayoutParams(side, side, Gravity.CENTER))

        val pad = (24 * metrics.density).toInt()
        val hint = TextView(this).apply {
            text = t("Наведите камеру на QR-приглашение", "Point the camera at the QR invite")
            setTextColor(Color.WHITE)
            textSize = 16f
            gravity = Gravity.CENTER
            setPadding(pad, pad, pad, pad)
            setShadowLayer(8f, 0f, 0f, Color.BLACK)
        }
        root.addView(
            hint,
            FrameLayout.LayoutParams(FrameLayout.LayoutParams.MATCH_PARENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM).apply {
                bottomMargin = (64 * metrics.density).toInt()
            },
        )

        val close = TextView(this).apply {
            text = "✕"
            setTextColor(Color.WHITE)
            textSize = 24f
            setPadding(pad, pad, pad, pad)
            contentDescription = t("Закрыть", "Close")
            setOnClickListener {
                setResult(RESULT_CANCELED)
                finish()
            }
        }
        root.addView(
            close,
            FrameLayout.LayoutParams(FrameLayout.LayoutParams.WRAP_CONTENT, FrameLayout.LayoutParams.WRAP_CONTENT, Gravity.TOP or Gravity.END).apply {
                topMargin = (24 * metrics.density).toInt()
            },
        )
        return root
    }

    /** Превью 16:9 (в портрете — 9:16) на весь экран без искажений: лишнее обрезается по краям. */
    private fun coverSize(screenW: Int, screenH: Int): Pair<Int, Int> {
        val ratio = PREVIEW.width.toFloat() / PREVIEW.height // > 1: длинная сторона кадра
        return if (screenW * ratio >= screenH) {
            screenW to (screenW * ratio).toInt()
        } else {
            (screenH / ratio).toInt() to screenH
        }
    }

    private fun start() {
        if (camera != null || done) return
        val t = HandlerThread("opal-scan").apply { start() }
        thread = t
        handler = Handler(t.looper)
        if (preview.isAvailable) {
            openCamera()
        } else {
            preview.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
                override fun onSurfaceTextureAvailable(st: SurfaceTexture, width: Int, height: Int) = openCamera()
                override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, width: Int, height: Int) {}
                override fun onSurfaceTextureDestroyed(st: SurfaceTexture) = true
                override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
            }
        }
    }

    private fun openCamera() {
        val h = handler ?: return
        val manager = getSystemService(CameraManager::class.java)
        val id = manager.cameraIdList.firstOrNull {
            manager.getCameraCharacteristics(it).get(CameraCharacteristics.LENS_FACING) == CameraCharacteristics.LENS_FACING_BACK
        } ?: manager.cameraIdList.firstOrNull()
        if (id == null) {
            hintError(t("Камера не найдена", "No camera found"))
            return
        }
        val map = manager.getCameraCharacteristics(id).get(CameraCharacteristics.SCALER_STREAM_CONFIGURATION_MAP)
        val size = map?.getOutputSizes(ImageFormat.YUV_420_888)?.minByOrNull {
            abs(it.width * it.height - PREVIEW.width * PREVIEW.height) + if (it.width * 9 == it.height * 16) 0 else 1_000_000
        } ?: PREVIEW
        val r = ImageReader.newInstance(size.width, size.height, ImageFormat.YUV_420_888, 2)
        r.setOnImageAvailableListener({ decode(it) }, h)
        reader = r
        try {
            manager.openCamera(id, object : CameraDevice.StateCallback() {
                override fun onOpened(device: CameraDevice) {
                    camera = device
                    startSession(device, size, r)
                }
                override fun onDisconnected(device: CameraDevice) {
                    device.close()
                    camera = null
                }
                override fun onError(device: CameraDevice, error: Int) {
                    device.close()
                    camera = null
                    hintError(t("Камера недоступна", "Camera unavailable"))
                }
            }, h)
        } catch (_: SecurityException) {
            hintError(t("Нет доступа к камере", "No camera access"))
        }
    }

    private fun startSession(device: CameraDevice, size: Size, r: ImageReader) {
        val st = preview.surfaceTexture ?: return
        st.setDefaultBufferSize(size.width, size.height)
        val shown = Surface(st)
        val request = device.createCaptureRequest(CameraDevice.TEMPLATE_PREVIEW).apply {
            addTarget(shown)
            addTarget(r.surface)
            set(CaptureRequest.CONTROL_AF_MODE, CaptureRequest.CONTROL_AF_MODE_CONTINUOUS_PICTURE)
        }
        val h = handler ?: return
        val executor = Executor { h.post(it) }
        val config = SessionConfiguration(
            SessionConfiguration.SESSION_REGULAR,
            listOf(OutputConfiguration(shown), OutputConfiguration(r.surface)),
            executor,
            object : CameraCaptureSession.StateCallback() {
                override fun onConfigured(s: CameraCaptureSession) {
                    if (camera == null) return
                    session = s
                    try {
                        s.setRepeatingRequest(request.build(), null, h)
                    } catch (_: Exception) {
                        hintError(t("Камера недоступна", "Camera unavailable"))
                    }
                }
                override fun onConfigureFailed(s: CameraCaptureSession) = hintError(t("Камера недоступна", "Camera unavailable"))
            },
        )
        device.createCaptureSession(config)
    }

    /** Разбирает яркость (плоскость Y) кадра; цвет для QR не нужен. */
    private fun decode(r: ImageReader) {
        val image = r.acquireLatestImage() ?: return
        if (done) {
            image.close()
            return
        }
        val text = try {
            val plane = image.planes[0]
            val w = image.width
            val h = image.height
            val stride = plane.rowStride
            val buf = plane.buffer
            val data = ByteArray(stride * (h - 1) + w)
            buf.get(data, 0, minOf(data.size, buf.remaining()))
            val source = PlanarYUVLuminanceSource(data, stride, h, 0, 0, w, h, false)
            try {
                decoder.decodeWithState(BinaryBitmap(HybridBinarizer(source))).text
            } catch (_: NotFoundException) {
                null
            } finally {
                decoder.reset()
            }
        } catch (_: Exception) {
            null
        } finally {
            image.close()
        }
        if (text.isNullOrBlank()) return
        done = true
        runOnUiThread {
            setResult(RESULT_OK, Intent().putExtra(EXTRA_TEXT, text))
            finish()
        }
    }

    private fun hintError(message: String) = runOnUiThread {
        setResult(RESULT_CANCELED, Intent().putExtra(EXTRA_ERROR, message))
        finish()
    }

    private fun stop() {
        try {
            session?.close()
        } catch (_: Exception) {}
        session = null
        camera?.close()
        camera = null
        reader?.close()
        reader = null
        thread?.quitSafely()
        thread = null
        handler = null
    }

    companion object {
        const val EXTRA_TEXT = "text"
        const val EXTRA_DENIED = "denied"
        const val EXTRA_ERROR = "error"
        private const val REQUEST_CAMERA = 1
        private val PREVIEW = Size(1280, 720)
    }
}
