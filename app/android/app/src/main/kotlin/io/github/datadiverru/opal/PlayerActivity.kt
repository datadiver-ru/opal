package io.github.datadiverru.opal

import android.app.Activity
import android.graphics.Color
import android.graphics.SurfaceTexture
import android.graphics.drawable.GradientDrawable
import android.media.AudioAttributes
import android.media.MediaPlayer
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.Gravity
import android.os.Build
import android.view.Surface
import android.view.TextureView
import android.view.ViewGroup
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.FrameLayout
import android.widget.SeekBar
import android.widget.TextView

/**
 * Свой простой плеер: видео играется прямо из памяти (расшифрованные байты),
 * во временный файл не пишется ничего. Касание — пауза/продолжить, полоса — перемотка,
 * крестик слева вверху (или «назад») — закрыть.
 * Байты затираются, когда окно закрывается.
 */
class PlayerActivity : Activity() {
    /** Текст на языке интерфейса (Lang.kt). */
    private fun t(ru: String, en: String) = Lang.t(this, ru, en)

    companion object {
        /** Окну нельзя передать 20 МБ через Intent — кладём сюда перед запуском. */
        @Volatile var pending: ByteArray? = null
    }

    private var data: ByteArray? = null
    private var player: MediaPlayer? = null
    private val ui = Handler(Looper.getMainLooper())
    private lateinit var texture: TextureView
    private lateinit var seek: SeekBar
    private lateinit var hint: TextView
    private var videoW = 0
    private var videoH = 0

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
        data = pending.also { pending = null }
        if (data == null) {
            finish()
            return
        }
        val root = FrameLayout(this).apply { setBackgroundColor(Color.BLACK) }
        texture = TextureView(this)
        root.addView(texture, FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT, Gravity.CENTER))
        hint = TextView(this).apply {
            setTextColor(Color.WHITE)
            textSize = 15f
            gravity = Gravity.CENTER
        }
        root.addView(hint, FrameLayout.LayoutParams(ViewGroup.LayoutParams.WRAP_CONTENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.CENTER))
        seek = SeekBar(this)
        val dp = resources.displayMetrics.density
        val pad = (24 * dp).toInt()
        val seekParams = FrameLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT, Gravity.BOTTOM).apply {
            setMargins(pad, 0, pad, pad * 2)
        }
        root.addView(seek, seekParams)

        val size = (44 * dp).toInt()
        val close = TextView(this).apply {
            text = "✕"
            setTextColor(Color.WHITE)
            textSize = 20f
            gravity = Gravity.CENTER
            contentDescription = t("Закрыть", "Close")
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(0x88000000.toInt())
            }
            setOnClickListener { finish() }
        }
        val closeParams = FrameLayout.LayoutParams(size, size, Gravity.TOP or Gravity.START).apply {
            setMargins((12 * dp).toInt(), (12 * dp).toInt(), 0, 0)
        }
        root.addView(close, closeParams)
        // Окно на весь экран (Android 15+): кнопку и полосу — из-под строки состояния и жестов.
        root.setOnApplyWindowInsetsListener { _, insets ->
            val (top, bottom) = if (Build.VERSION.SDK_INT >= 30) {
                insets.getInsets(WindowInsets.Type.systemBars()).let { it.top to it.bottom }
            } else {
                @Suppress("DEPRECATION")
                insets.systemWindowInsetTop to insets.systemWindowInsetBottom
            }
            closeParams.topMargin = (12 * dp).toInt() + top
            close.layoutParams = closeParams
            seekParams.bottomMargin = pad * 2 + bottom
            seek.layoutParams = seekParams
            insets
        }
        setContentView(root)

        root.setOnClickListener { toggle() }
        seek.setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
            override fun onProgressChanged(bar: SeekBar, progress: Int, fromUser: Boolean) {
                if (fromUser) player?.seekTo(progress.toLong(), MediaPlayer.SEEK_PREVIOUS_SYNC)
            }
            override fun onStartTrackingTouch(bar: SeekBar) {}
            override fun onStopTrackingTouch(bar: SeekBar) {}
        })
        texture.surfaceTextureListener = object : TextureView.SurfaceTextureListener {
            override fun onSurfaceTextureAvailable(st: SurfaceTexture, w: Int, h: Int) = start(Surface(st))
            override fun onSurfaceTextureSizeChanged(st: SurfaceTexture, w: Int, h: Int) = layoutVideo()
            override fun onSurfaceTextureDestroyed(st: SurfaceTexture): Boolean = true
            override fun onSurfaceTextureUpdated(st: SurfaceTexture) {}
        }
    }

    private fun start(surface: Surface) {
        val bytes = data ?: return
        val p = MediaPlayer()
        player = p
        try {
            p.setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).setContentType(AudioAttributes.CONTENT_TYPE_MOVIE).build())
            p.setDataSource(BytesSource(bytes))
            p.setSurface(surface)
            p.setOnVideoSizeChangedListener { _, w, h ->
                videoW = w
                videoH = h
                layoutVideo()
            }
            p.setOnPreparedListener {
                seek.max = it.duration
                it.start()
                tick()
            }
            p.setOnCompletionListener { hint.text = "▶" }
            p.setOnErrorListener { _, _, _ ->
                hint.text = t("Не получается воспроизвести это видео", "Can't play this video")
                true
            }
            p.prepareAsync()
        } catch (_: Exception) {
            hint.text = t("Не получается воспроизвести это видео", "Can't play this video")
        }
    }

    /** Видео целиком на экране, без растяжения. */
    private fun layoutVideo() {
        if (videoW == 0 || videoH == 0) return
        val (vw, vh) = texture.width.toFloat() to texture.height.toFloat()
        val k = minOf(vw / videoW, vh / videoH)
        val m = android.graphics.Matrix()
        m.setScale(videoW * k / vw, videoH * k / vh, vw / 2, vh / 2)
        texture.setTransform(m)
    }

    private fun toggle() {
        val p = player ?: return
        if (p.isPlaying) {
            p.pause()
            hint.text = "▶"
        } else {
            p.start()
            hint.text = ""
            tick()
        }
    }

    private fun tick() {
        val p = player ?: return
        try {
            seek.progress = p.currentPosition
            if (p.isPlaying) {
                hint.text = ""
                ui.postDelayed({ tick() }, 250)
            }
        } catch (_: IllegalStateException) {}
    }

    override fun onPause() {
        super.onPause()
        try {
            player?.pause()
        } catch (_: IllegalStateException) {}
        if (::hint.isInitialized) hint.text = "▶"
    }

    override fun onDestroy() {
        ui.removeCallbacksAndMessages(null)
        player?.release()
        player = null
        data?.fill(0)
        data = null
        super.onDestroy()
    }
}
