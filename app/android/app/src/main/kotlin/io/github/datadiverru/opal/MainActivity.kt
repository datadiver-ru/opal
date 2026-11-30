package io.github.datadiverru.opal

import android.Manifest
import android.app.ActivityManager
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.SoundPool
import android.os.Build
import android.os.Bundle
import android.provider.OpenableColumns
import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import android.security.keystore.StrongBoxUnavailableException
import android.view.WindowManager
import io.flutter.FlutterInjector
import io.flutter.embedding.android.FlutterActivity
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.plugin.common.MethodChannel
import java.io.File
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

class MainActivity : FlutterActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        // Ни скриншотов, ни записи экрана, ни превью переписки в списке недавних.
        window.setFlags(WindowManager.LayoutParams.FLAG_SECURE, WindowManager.LayoutParams.FLAG_SECURE)
    }

    override fun onResume() {
        super.onResume()
        // В списке недавних — то же имя, что на значке (под маскировкой — «Калькулятор»).
        @Suppress("DEPRECATION")
        setTaskDescription(ActivityManager.TaskDescription(Disguise.label(this)))
    }

    // Окно подключается к движку приложения (OpalApp) и не гасит его, закрываясь.
    override fun provideFlutterEngine(context: Context): FlutterEngine = OpalApp.engine(context)

    override fun shouldDestroyEngineWithHost(): Boolean = false

    override fun configureFlutterEngine(flutterEngine: FlutterEngine) {
        super.configureFlutterEngine(flutterEngine)
        // Разрешение на уведомления можно спросить только из окна.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "opal/window").setMethodCallHandler { call, result ->
            when (call.method) {
                "askNotifications" -> {
                    if (Build.VERSION.SDK_INT >= 33 && !Notifier.allowed(this)) {
                        requestPermissions(arrayOf(Manifest.permission.POST_NOTIFICATIONS), 1)
                    }
                    result.success(null)
                }
                // Сканер QR: ответ — текст кода или null (закрыли), ошибка — если камеры нет.
                "scanQr" -> {
                    if (scan != null) {
                        result.error("busy", "сканер уже открыт", null)
                    } else {
                        scan = result
                        @Suppress("DEPRECATION")
                        startActivityForResult(Intent(this, ScanActivity::class.java), REQUEST_SCAN)
                    }
                }
                // Фото или видео из галереи: ответ — Map (см. Media.load) или null (закрыли).
                "pickMedia" -> {
                    if (pick != null) {
                        result.error("busy", "выбор уже открыт", null)
                    } else {
                        pick = result
                        @Suppress("DEPRECATION")
                        startActivityForResult(Media.pickIntent(), REQUEST_PICK)
                    }
                }
                // Любой файл (системное окно «Открыть»): ответ — {name, data}, {error} или null.
                "pickFile" -> {
                    if (pickFile != null) {
                        result.error("busy", "выбор уже открыт", null)
                    } else {
                        pickFile = result
                        val intent = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
                        @Suppress("DEPRECATION")
                        startActivityForResult(intent, REQUEST_PICK_FILE)
                    }
                }
                // Сохранить файл (системное окно «Сохранить как»): ответ — true, если сохранили.
                "saveFile" -> {
                    val name = call.argument<String>("name") ?: "file"
                    val bytes = call.argument<ByteArray>("data")
                    if (saveFile != null || bytes == null) {
                        result.error("busy", "сохранение уже идёт", null)
                    } else {
                        saveFile = result
                        saveBytes = bytes
                        val intent = Intent(Intent.ACTION_CREATE_DOCUMENT)
                            .addCategory(Intent.CATEGORY_OPENABLE)
                            .setType("application/octet-stream")
                            .putExtra(Intent.EXTRA_TITLE, name)
                        @Suppress("DEPRECATION")
                        startActivityForResult(intent, REQUEST_SAVE_FILE)
                    }
                }
                // Голосовые. micStart: true — пишем, false — микрофона нет или не разрешили.
                "micStart" -> {
                    when {
                        checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED ->
                            result.success(Voice.start())
                        mic != null -> result.error("busy", "разрешение уже спрашиваем", null)
                        else -> {
                            mic = result
                            requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), REQUEST_MIC)
                        }
                    }
                }
                "micLevel" -> result.success(Voice.level())
                "micStop" -> result.success(Voice.stop())
                "micCancel" -> {
                    Voice.cancel()
                    result.success(null)
                }
                "voicePlay" -> result.success((call.arguments as? ByteArray)?.let { Voice.play(it) } ?: false)
                "voiceStop" -> {
                    Voice.stopPlaying()
                    result.success(null)
                }
                // Видео из памяти — в свой плеер.
                "playVideo" -> {
                    PlayerActivity.pending = call.arguments as? ByteArray
                    startActivity(Intent(this, PlayerActivity::class.java))
                    result.success(null)
                }
                else -> result.notImplemented()
            }
        }
    }

    private var mic: MethodChannel.Result? = null
    private var scan: MethodChannel.Result? = null
    private var pick: MethodChannel.Result? = null
    private var pickFile: MethodChannel.Result? = null
    private var saveFile: MethodChannel.Result? = null
    private var saveBytes: ByteArray? = null

    /** Выбранный файл целиком (до 20 МБ) и его имя. Не в главном потоке. */
    private fun readPicked(uri: android.net.Uri): Map<String, Any?> {
        var name = "file"
        var size = -1L
        contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst()) {
                c.getString(0)?.let { name = it }
                if (!c.isNull(1)) size = c.getLong(1)
            }
        }
        if (size > MAX_FILE) return mapOf("error" to "too_large")
        val data = contentResolver.openInputStream(uri)?.use { input ->
            val out = java.io.ByteArrayOutputStream()
            val buf = ByteArray(64 * 1024)
            while (true) {
                val n = input.read(buf)
                if (n < 0) break
                out.write(buf, 0, n)
                if (out.size() > MAX_FILE) return mapOf("error" to "too_large")
            }
            out.toByteArray()
        } ?: return mapOf("error" to "read")
        return mapOf("name" to name, "data" to data)
    }

    override fun onRequestPermissionsResult(requestCode: Int, permissions: Array<out String>, grantResults: IntArray) {
        super.onRequestPermissionsResult(requestCode, permissions, grantResults)
        if (requestCode != REQUEST_MIC) return
        val result = mic ?: return
        mic = null
        // Разрешили — запись не начинаем сразу: человек мог уже отпустить кнопку.
        result.success(if (grantResults.firstOrNull() == PackageManager.PERMISSION_GRANTED) "granted" else "denied")
    }

    @Deprecated("startActivityForResult — без библиотек AndroidX")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        @Suppress("DEPRECATION")
        super.onActivityResult(requestCode, resultCode, data)
        if (requestCode == REQUEST_PICK_FILE) {
            val result = pickFile ?: return
            pickFile = null
            val uri = data?.data
            if (resultCode != RESULT_OK || uri == null) {
                result.success(null)
                return
            }
            Thread {
                val loaded = try {
                    readPicked(uri)
                } catch (e: Exception) {
                    mapOf("error" to "read")
                }
                runOnUiThread { result.success(loaded) }
            }.start()
            return
        }
        if (requestCode == REQUEST_SAVE_FILE) {
            val result = saveFile ?: return
            val bytes = saveBytes
            saveFile = null
            saveBytes = null
            val uri = data?.data
            if (resultCode != RESULT_OK || uri == null || bytes == null) {
                result.success(false)
                return
            }
            Thread {
                val ok = try {
                    contentResolver.openOutputStream(uri, "wt")?.use { it.write(bytes) } != null
                } catch (e: Exception) {
                    false
                }
                bytes.fill(0)
                runOnUiThread { result.success(ok) }
            }.start()
            return
        }
        if (requestCode == REQUEST_PICK) {
            val result = pick ?: return
            pick = null
            val uri = data?.data
            if (resultCode != RESULT_OK || uri == null) {
                result.success(null)
                return
            }
            // Раскодировать большое фото — сотни миллисекунд: не в главном потоке.
            Thread {
                val loaded = try {
                    Media.load(applicationContext, uri)
                } catch (e: Exception) {
                    null.also { runOnUiThread { result.error("media", e.message ?: "не удалось открыть файл", null) } }
                }
                if (loaded != null) runOnUiThread { result.success(loaded) }
            }.start()
            return
        }
        if (requestCode != REQUEST_SCAN) return
        val result = scan ?: return
        scan = null
        when {
            resultCode == RESULT_OK -> result.success(data?.getStringExtra(ScanActivity.EXTRA_TEXT))
            data?.getBooleanExtra(ScanActivity.EXTRA_DENIED, false) == true ->
                result.error("camera_denied", "нет разрешения на камеру", null)
            data?.getStringExtra(ScanActivity.EXTRA_ERROR) != null ->
                result.error("camera", data.getStringExtra(ScanActivity.EXTRA_ERROR), null)
            else -> result.success(null)
        }
    }

    override fun cleanUpFlutterEngine(flutterEngine: FlutterEngine) {
        // Движок переживает окно — не оставляем ему ссылку на закрытое окно.
        MethodChannel(flutterEngine.dartExecutor.binaryMessenger, "opal/window").setMethodCallHandler(null)
        mic?.success(false)
        mic = null
        Voice.cancel()
        Voice.stopPlaying()
        scan?.success(null)
        scan = null
        pick?.success(null)
        pick = null
        pickFile?.success(null)
        pickFile = null
        saveFile?.success(false)
        saveFile = null
        saveBytes?.fill(0)
        saveBytes = null
        super.cleanUpFlutterEngine(flutterEngine)
    }

    private companion object {
        const val REQUEST_SCAN = 7
        const val REQUEST_PICK = 8
        const val REQUEST_PICK_FILE = 9
        const val REQUEST_SAVE_FILE = 10
        const val REQUEST_MIC = 11
        /** Как в движке (MAX_MEDIA): больше файл не отправить. */
        const val MAX_FILE = 20L * 1024 * 1024
    }
}

/**
 * Мосты Tor: lyrebird из Tor Expert Bundle лежит среди нативных библиотек как
 * liblyrebird.so — только оттуда Android разрешает запускать программы. Каталог
 * библиотек меняется с каждым обновлением, поэтому pt_config.json (из assets)
 * переписываем при каждом запуске, подставляя настоящий путь к программе.
 */
internal object Bridges {
    fun prepare(context: Context): String? = try {
        val program = File(context.applicationInfo.nativeLibraryDir, "liblyrebird.so")
        if (!program.exists()) {
            null
        } else {
            val config = context.assets.open("pt_config.json").use { it.readBytes().toString(Charsets.UTF_8) }
            val dir = File(context.noBackupFilesDir, "pt").apply { mkdirs() }
            File(dir, "pt_config.json").writeText(config.replace("\${pt_path}lyrebird", program.absolutePath))
            dir.absolutePath
        }
    } catch (_: Exception) {
        null // без мостов: Tor напрямую
    }
}

/**
 * Ключ устройства (32 байта): им ядро шифрует базу вместе с PIN.
 *
 * Сам ключ лежит в файле зашифрованным (AES-256-GCM) ключом-обёрткой из Android Keystore.
 * Обёртка не покидает защищённое железо — по возможности StrongBox (на Pixel — Titan M2),
 * иначе TEE. Скопировать файл на другой телефон бесполезно: без этой обёртки он — шум.
 */
internal object DeviceKey {
    private const val ALIAS = "opal-device-wrap-v1"
    private const val FILE = "device.key.wrapped"

    fun load(context: Context): String {
        val file = File(context.noBackupFilesDir, FILE)
        val wrap = wrapKey()
        val key = if (file.exists()) {
            val blob = file.readBytes()
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.DECRYPT_MODE, wrap, GCMParameterSpec(128, blob, 0, 12))
            cipher.doFinal(blob, 12, blob.size - 12)
        } else {
            val fresh = ByteArray(32).also { SecureRandom().nextBytes(it) }
            val cipher = Cipher.getInstance("AES/GCM/NoPadding")
            cipher.init(Cipher.ENCRYPT_MODE, wrap)
            val blob = cipher.iv + cipher.doFinal(fresh)
            // Сначала во временный файл, потом переименование: обрыв не оставит половину ключа.
            val tmp = File(context.noBackupFilesDir, "$FILE.tmp")
            tmp.writeBytes(blob)
            check(tmp.renameTo(file)) { "не удалось сохранить ключ устройства" }
            fresh
        }
        check(key.size == 32) { "ключ устройства повреждён" }
        return key.joinToString("") { "%02x".format(it) }.also { key.fill(0) }
    }

    private fun wrapKey(): SecretKey {
        val store = KeyStore.getInstance("AndroidKeyStore").apply { load(null) }
        (store.getKey(ALIAS, null) as? SecretKey)?.let { return it }
        return try {
            generate(strongBox = true)
        } catch (_: StrongBoxUnavailableException) {
            generate(strongBox = false)
        }
    }

    private fun generate(strongBox: Boolean): SecretKey {
        val spec = KeyGenParameterSpec.Builder(ALIAS, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
            .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
            .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
            .setKeySize(256)
            .setIsStrongBoxBacked(strongBox)
            .build()
        return KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, "AndroidKeyStore").run {
            init(spec)
            generateKey()
        }
    }
}

/**
 * Короткие звуки из assets/sounds приложения. Громкость и «не беспокоить» — как у
 * уведомлений: беззвучный режим телефона глушит и Опал.
 */
internal class Sounds(private val context: Context) {
    private val pool = SoundPool.Builder()
        .setMaxStreams(2)
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_NOTIFICATION_COMMUNICATION_INSTANT)
                .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                .build(),
        )
        .build()
    private val ids = mutableMapOf<String, Int>()
    private val ready = mutableSetOf<Int>()
    private val waiting = mutableSetOf<Int>()

    init {
        pool.setOnLoadCompleteListener { p, id, status ->
            if (status != 0) return@setOnLoadCompleteListener
            ready += id
            if (waiting.remove(id)) p.play(id, 1f, 1f, 1, 0, 1f)
        }
    }

    fun play(name: String) {
        if (!name.matches(Regex("[a-z0-9-]+"))) return
        val id = ids[name] ?: run {
            val key = FlutterInjector.instance().flutterLoader().getLookupKeyForAsset("assets/sounds/$name.wav")
            val loaded = try {
                context.assets.openFd(key).use { pool.load(it, 1) }
            } catch (_: Exception) {
                return
            }
            loaded.also { ids[name] = it }
        }
        if (id in ready) pool.play(id, 1f, 1f, 1, 0, 1f) else waiting += id
    }

    fun release() = pool.release()
}
