package io.github.datadiverru.opal

import android.content.Context
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.ImageDecoder
import android.media.MediaDataSource
import android.media.MediaMetadataRetriever
import android.net.Uri
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.provider.MediaStore
import android.provider.OpenableColumns
import androidx.media3.common.MediaItem
import androidx.media3.common.MimeTypes
import androidx.media3.effect.Presentation
import androidx.media3.transformer.Composition
import androidx.media3.transformer.DefaultEncoderFactory
import androidx.media3.transformer.EditedMediaItem
import androidx.media3.transformer.EditedMediaItemSequence
import androidx.media3.transformer.Effects
import androidx.media3.transformer.ExportException
import androidx.media3.transformer.ExportResult
import androidx.media3.transformer.Transformer
import androidx.media3.transformer.VideoEncoderSettings
import java.io.File
import java.io.RandomAccessFile
import java.nio.ByteBuffer
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlin.math.max
import kotlin.math.roundToInt

/**
 * Фото и видео из галереи.
 *
 * Выбор — системным окном выбора фото: разрешение на всю галерею Опалу не нужно,
 * он видит только тот файл, который выбрали.
 *
 * Фото не отправляется файлом: здесь оно раскодируется в пиксели (с поворотом из
 * EXIF), а новый JPEG без метаданных собирает ядро.
 *
 * Видео пережимается здесь же (Media3 Transformer, аппаратный кодек телефона) до
 * 720p и ~1,6 Мбит/с: 10 секунд с камеры Pixel весят 25–60 МБ, после сжатия —
 * около 2 МБ, и через Tor это минуты вместо часа. Пережатый файл ядро ещё раз
 * чистит от метаданных MP4. Временный файл лежит в личном кэше Опала секунды и
 * затирается нулями перед удалением.
 */
internal object Media {
    /** Как в ядре (opal_media::PHOTO_SIDE, MAX_VIDEO, VIDEO_THUMB_SIDE). */
    private const val PHOTO_SIDE = 1600
    private const val THUMB_SIDE = 320
    const val MAX_VIDEO = 20L * 1024 * 1024

    /** Короткая сторона видео после сжатия (720p) и битрейт: 20 МБ ≈ 1,5 минуты. */
    private const val VIDEO_SHORT_SIDE = 720
    private const val VIDEO_BITRATE = 1_600_000
    private const val MAX_DURATION_MS = 95_000L
    private const val TEMP_PREFIX = "opal-video-"

    fun pickIntent(): Intent =
        if (Build.VERSION.SDK_INT >= 33) {
            Intent(MediaStore.ACTION_PICK_IMAGES)
        } else {
            Intent(Intent.ACTION_OPEN_DOCUMENT).apply {
                addCategory(Intent.CATEGORY_OPENABLE)
                type = "*/*"
                putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("image/*", "video/*"))
            }
        }

    /** Выбранный файл → то, что ждёт Dart (`Device.pickMedia`). Вызывать не в главном потоке. */
    fun load(context: Context, uri: Uri): Map<String, Any?> {
        val mime = context.contentResolver.getType(uri) ?: ""
        return if (mime.startsWith("video/")) video(context, uri) else photo(context, uri)
    }

    private fun photo(context: Context, uri: Uri): Map<String, Any?> {
        val source = ImageDecoder.createSource(context.contentResolver, uri)
        val decoded = ImageDecoder.decodeBitmap(source) { decoder, info, _ ->
            decoder.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            // Сначала грубо (степенью двойки), чтобы 50-мегапиксельный снимок не съел память.
            val side = max(info.size.width, info.size.height)
            var sample = 1
            while (side / (sample * 2) >= PHOTO_SIDE) sample *= 2
            decoder.setTargetSampleSize(sample)
        }
        val bitmap = fit(argb(decoded), PHOTO_SIDE)
        return mapOf("kind" to "photo", "width" to bitmap.width, "height" to bitmap.height, "rgba" to rgba(bitmap)).also { bitmap.recycle() }
    }

    private fun video(context: Context, uri: Uri): Map<String, Any?> {
        // Длительность и размер кадра на экране (с учётом поворота).
        var duration: Long? = null
        var shown = 0 to 0
        MediaMetadataRetriever().let { r ->
            try {
                r.setDataSource(context, uri)
                duration = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull()
                val w = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
                val h = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
                val rotation = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
                shown = if (rotation == 90 || rotation == 270) h to w else w to h
            } catch (_: Exception) {
            } finally {
                r.release()
            }
        }
        if ((duration ?: 0) > MAX_DURATION_MS) return mapOf("kind" to "video", "error" to "too_long")
        // Не вышло пережать (редкий кодек) — отправляем как есть, если влезает.
        val data = transcode(context, uri, shown.first, shown.second) ?: readAll(context, uri)
            ?: return mapOf("kind" to "video", "error" to "too_large")
        if (data.size > MAX_VIDEO) return mapOf("kind" to "video", "error" to "too_large")

        val r = MediaMetadataRetriever()
        try {
            r.setDataSource(BytesSource(data))
            val w = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_WIDTH)?.toIntOrNull() ?: 0
            val h = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_HEIGHT)?.toIntOrNull() ?: 0
            val rotation = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_VIDEO_ROTATION)?.toIntOrNull() ?: 0
            val duration = r.extractMetadata(MediaMetadataRetriever.METADATA_KEY_DURATION)?.toLongOrNull() ?: 0
            val (vw, vh) = if (rotation == 90 || rotation == 270) h to w else w to h
            val frame = r.getFrameAtTime(0, MediaMetadataRetriever.OPTION_CLOSEST_SYNC)?.let { fit(argb(it), THUMB_SIDE) }
            return mapOf(
                "kind" to "video", "data" to data, "width" to vw, "height" to vh, "duration_ms" to duration.toInt(),
                "thumb" to frame?.let { rgba(it) }, "thumb_width" to (frame?.width ?: 0), "thumb_height" to (frame?.height ?: 0),
            ).also { frame?.recycle() }
        } catch (_: Exception) {
            // Не разобрали — пусть ядро решит, MP4 ли это; без обложки.
            return mapOf("kind" to "video", "data" to data, "width" to 0, "height" to 0, "duration_ms" to 0)
        } finally {
            r.release()
        }
    }

    /** Исходный файл целиком или null, если он больше [MAX_VIDEO]. */
    private fun readAll(context: Context, uri: Uri): ByteArray? {
        val size = context.contentResolver.query(uri, arrayOf(OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst() && !c.isNull(0)) c.getLong(0) else null
        }
        if (size != null && size > MAX_VIDEO) return null
        return context.contentResolver.openInputStream(uri)?.use { input ->
            val out = java.io.ByteArrayOutputStream()
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                out.write(buf, 0, n)
                if (out.size() > MAX_VIDEO) return null
            }
            out.toByteArray()
        }
    }

    /**
     * Пережимает видео в H.264 720p + AAC. Ждёт до 5 минут; null — не получилось.
     * Вызывать не в главном потоке: Transformer работает в главном, а этот ждёт.
     */
    private fun transcode(context: Context, uri: Uri, width: Int, height: Int): ByteArray? {
        // Высота кадра после сжатия: короткая сторона — 720 (меньшее не растягиваем).
        // Presentation работает с кадром уже в экранной ориентации.
        val short = minOf(width, height)
        val target = when {
            short <= 0 -> VIDEO_SHORT_SIDE
            short <= VIDEO_SHORT_SIDE -> height
            else -> ((height.toLong() * VIDEO_SHORT_SIDE / short).toInt() + 1) / 2 * 2
        }
        // Остатки прошлых попыток (если Опал закрыли посреди сжатия).
        context.cacheDir.listFiles { f -> f.name.startsWith(TEMP_PREFIX) }?.forEach { wipe(it) }
        val out = File(context.cacheDir, TEMP_PREFIX + System.nanoTime() + ".mp4")
        val done = CountDownLatch(1)
        var ok = false
        var transformer: Transformer? = null
        Handler(Looper.getMainLooper()).post {
            try {
                val item = EditedMediaItem.Builder(MediaItem.fromUri(uri))
                    .setEffects(Effects(listOf(), listOf(Presentation.createForHeight(target))))
                    .build()
                val composition = Composition.Builder(EditedMediaItemSequence.Builder(item).build())
                    // HDR (10 бит) с камеры → обычное видео: так его покажет любой телефон.
                    .setHdrMode(Composition.HDR_MODE_TONE_MAP_HDR_TO_SDR_USING_OPEN_GL)
                    .build()
                val encoder = DefaultEncoderFactory.Builder(context)
                    .setRequestedVideoEncoderSettings(VideoEncoderSettings.Builder().setBitrate(VIDEO_BITRATE).build())
                    .build()
                transformer = Transformer.Builder(context)
                    .setVideoMimeType(MimeTypes.VIDEO_H264)
                    .setAudioMimeType(MimeTypes.AUDIO_AAC)
                    .setEncoderFactory(encoder)
                    .addListener(object : Transformer.Listener {
                        override fun onCompleted(composition: Composition, result: ExportResult) {
                            ok = true
                            done.countDown()
                        }

                        override fun onError(composition: Composition, result: ExportResult, exception: ExportException) {
                            done.countDown()
                        }
                    })
                    .build()
                transformer?.start(composition, out.path)
            } catch (_: Exception) {
                done.countDown()
            }
        }
        try {
            if (!done.await(5, TimeUnit.MINUTES)) {
                Handler(Looper.getMainLooper()).post { transformer?.cancel() }
                return null
            }
            if (!ok || out.length() > MAX_VIDEO) return null
            return out.readBytes()
        } finally {
            wipe(out)
        }
    }

    /** Затирает файл нулями и удаляет. */
    private fun wipe(f: File) {
        try {
            if (f.exists()) {
                RandomAccessFile(f, "rw").use { raf ->
                    val zeros = ByteArray(64 * 1024)
                    var left = raf.length()
                    while (left > 0) {
                        val n = minOf(left, zeros.size.toLong()).toInt()
                        raf.write(zeros, 0, n)
                        left -= n
                    }
                    raf.fd.sync()
                }
            }
        } catch (_: Exception) {
        } finally {
            f.delete()
        }
    }

    private fun argb(b: Bitmap): Bitmap =
        if (b.config == Bitmap.Config.ARGB_8888) b else b.copy(Bitmap.Config.ARGB_8888, false).also { b.recycle() }

    private fun fit(b: Bitmap, maxSide: Int): Bitmap {
        val side = max(b.width, b.height)
        if (side <= maxSide) return b
        val k = maxSide.toDouble() / side
        return Bitmap.createScaledBitmap(b, (b.width * k).roundToInt().coerceAtLeast(1), (b.height * k).roundToInt().coerceAtLeast(1), true)
            .also { if (it !== b) b.recycle() }
    }

    /** ARGB_8888 в памяти лежит как R, G, B, A — ровно то, что ждёт ядро. */
    private fun rgba(b: Bitmap): ByteArray {
        val buf = ByteBuffer.allocate(b.byteCount)
        b.copyPixelsToBuffer(buf)
        return buf.array()
    }
}

/** Видео из памяти — для плеера и разбора, без временных файлов. */
internal class BytesSource(private val data: ByteArray) : MediaDataSource() {
    override fun readAt(position: Long, buffer: ByteArray, offset: Int, size: Int): Int {
        if (position >= data.size) return -1
        val n = minOf(size.toLong(), data.size - position).toInt()
        System.arraycopy(data, position.toInt(), buffer, offset, n)
        return n
    }

    override fun getSize(): Long = data.size.toLong()

    override fun close() {}
}
