package io.github.datadiverru.opal

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import java.io.ByteArrayOutputStream

/**
 * Голосовые: запись с микрофона (PCM 16 бит, 16 кГц, моно) и проигрывание из памяти.
 * Сжимает ядро (IMA ADPCM), сюда приходит уже готовый WAV. Ничего не пишется на диск.
 */
internal object Voice {
    private const val RATE = 16_000

    /** Пять минут — как предел в ядре. */
    private const val MAX_BYTES = RATE * 2 * 5 * 60

    @Volatile private var recording = false
    @Volatile private var level = 0
    private var thread: Thread? = null
    private var buffer: ByteArrayOutputStream? = null
    private var track: AudioTrack? = null

    /** Начать запись. Разрешение на микрофон уже должно быть. false — микрофон недоступен. */
    @SuppressLint("MissingPermission")
    fun start(): Boolean {
        if (recording) return false
        val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (min <= 0) return false
        val rec = try {
            AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, min * 4)
        } catch (_: Exception) {
            return false
        }
        if (rec.state != AudioRecord.STATE_INITIALIZED) {
            rec.release()
            return false
        }
        val out = ByteArrayOutputStream(RATE * 2 * 10)
        buffer = out
        level = 0
        recording = true
        try {
            rec.startRecording()
        } catch (_: Exception) {
            recording = false
            rec.release()
            return false
        }
        thread = Thread {
            val chunk = ByteArray(min)
            try {
                while (recording) {
                    val n = rec.read(chunk, 0, chunk.size)
                    if (n <= 0) continue
                    synchronized(out) {
                        if (out.size() + n <= MAX_BYTES) out.write(chunk, 0, n)
                    }
                    var peak = 0
                    var i = 0
                    while (i + 1 < n) {
                        val s = (chunk[i].toInt() and 0xFF) or (chunk[i + 1].toInt() shl 8)
                        peak = maxOf(peak, kotlin.math.abs(s.toShort().toInt()))
                        i += 2
                    }
                    level = peak
                }
            } finally {
                chunk.fill(0)
                try {
                    rec.stop()
                } catch (_: Exception) {
                }
                rec.release()
            }
        }.apply { start() }
        return true
    }

    /** Громкость последнего кусочка, 0..32767 — для индикатора. */
    fun level(): Int = level

    /** Закончить запись: PCM целиком (или null, если записи не было). */
    fun stop(): ByteArray? {
        val out = buffer ?: return null
        recording = false
        thread?.join(1000)
        thread = null
        buffer = null
        return synchronized(out) { out.toByteArray().also { wipe(out) } }
    }

    fun cancel() {
        stop()?.fill(0)
    }

    /** Затереть внутренний массив потока (toByteArray делает копию). */
    private fun wipe(out: ByteArrayOutputStream) {
        val size = out.size()
        out.reset()
        out.write(ByteArray(size))
        out.reset()
    }

    /** Проиграть WAV из ядра (PCM 16 бит моно). */
    fun play(wav: ByteArray): Boolean {
        stopPlaying()
        if (wav.size <= 44) return false
        val rate = (wav[24].toInt() and 0xFF) or ((wav[25].toInt() and 0xFF) shl 8) or
            ((wav[26].toInt() and 0xFF) shl 16) or ((wav[27].toInt() and 0xFF) shl 24)
        val pcm = wav.copyOfRange(44, wav.size)
        wav.fill(0)
        val t = try {
            AudioTrack.Builder()
                .setAudioAttributes(
                    AudioAttributes.Builder()
                        .setUsage(AudioAttributes.USAGE_MEDIA)
                        .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                        .build(),
                )
                .setAudioFormat(
                    AudioFormat.Builder()
                        .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                        .setSampleRate(rate)
                        .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                        .build(),
                )
                .setTransferMode(AudioTrack.MODE_STATIC)
                .setBufferSizeInBytes(pcm.size)
                .build()
        } catch (_: Exception) {
            pcm.fill(0)
            return false
        }
        t.write(pcm, 0, pcm.size)
        pcm.fill(0)
        t.play()
        track = t
        return true
    }

    fun stopPlaying() {
        track?.let {
            try {
                it.stop()
            } catch (_: Exception) {
            }
            it.release()
        }
        track = null
    }
}
