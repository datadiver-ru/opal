package io.github.datadiverru.opal

import android.app.Application
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.os.PersistableBundle
import android.net.ConnectivityManager
import android.net.NetworkCapabilities
import io.flutter.embedding.engine.FlutterEngine
import io.flutter.embedding.engine.FlutterEngineCache
import io.flutter.embedding.engine.dart.DartExecutor
import io.flutter.plugin.common.MethodChannel

/**
 * Движок Flutter живёт на уровне приложения, а не окна: закрыли окно — Опал
 * (и Tor внутри него) продолжает работать, пока жив процесс. Процесс держит
 * [OpalService], если включён приём в фоне. Окно ([MainActivity]) лишь
 * подключается к уже запущенному движку.
 */
class OpalApp : Application() {
    override fun onCreate() {
        super.onCreate()
        engine(this)
    }

    companion object {
        const val ENGINE_ID = "opal"

        /** Запускает движок один раз на процесс (окно, служба и загрузка зовут его же). */
        @Synchronized
        fun engine(app: Context): FlutterEngine {
            FlutterEngineCache.getInstance().get(ENGINE_ID)?.let { return it }
            val context = app.applicationContext
            val engine = FlutterEngine(context)
            channels(context, engine)
            engine.dartExecutor.executeDartEntrypoint(DartExecutor.DartEntrypoint.createDefault())
            FlutterEngineCache.getInstance().put(ENGINE_ID, engine)
            return engine
        }

        private fun channels(context: Context, engine: FlutterEngine) {
            val messenger = engine.dartExecutor.binaryMessenger

            MethodChannel(messenger, "opal/device").setMethodCallHandler { call, result ->
                when (call.method) {
                    // noBackupFilesDir не попадает ни в облачную копию, ни в перенос на новый телефон.
                    "paths" -> result.success(
                        mapOf("data" to context.noBackupFilesDir.absolutePath, "pt" to Bridges.prepare(context), "country" to country(context)),
                    )
                    "deviceKey" -> try {
                        result.success(DeviceKey.load(context))
                    } catch (e: Exception) {
                        result.error("device_key", e.toString(), null)
                    }
                    // Есть ли VPN: если Tor не подключается, а VPN включён — скорее всего, режет он.
                    "vpn" -> result.success(vpnActive(context))
                    "copySecret" -> {
                        copySecret(context, call.arguments as? String ?: "")
                        result.success(null)
                    }
                    "clearSecret" -> {
                        clearSecret(context)
                        result.success(null)
                    }
                    "disguise" -> result.success(Disguise.current(context))
                    "setDisguise" -> try {
                        Disguise.set(context, call.arguments as? String ?: "opal")
                        result.success(null)
                    } catch (e: Exception) {
                        result.error("disguise", e.toString(), null)
                    }
                    else -> result.notImplemented()
                }
            }

            val sounds = Sounds(context)
            MethodChannel(messenger, "opal/sound").setMethodCallHandler { call, result ->
                when (call.method) {
                    "play" -> {
                        (call.arguments as? String)?.let(sounds::play)
                        result.success(null)
                    }
                    else -> result.notImplemented()
                }
            }

            MethodChannel(messenger, "opal/background").setMethodCallHandler { call, result ->
                when (call.method) {
                    "start" -> {
                        OpalService.start(context)
                        result.success(null)
                    }
                    "stop" -> {
                        OpalService.stop(context)
                        result.success(null)
                    }
                    "notify" -> {
                        val args = call.arguments as? Map<*, *>
                        Notifier.message(context, args?.get("text") as? String ?: Lang.t(context, "Новое сообщение", "New message"))
                        result.success(null)
                    }
                    "clear" -> {
                        Notifier.clearMessages(context)
                        result.success(null)
                    }
                    "canNotify" -> result.success(Notifier.allowed(context))
                    else -> result.notImplemented()
                }
            }
        }

        private const val SECRET_LABEL = "opal-secret"

        /** В буфер — с пометкой «чувствительно»: Android 13+ не покажет текст в превью. */
        private fun copySecret(context: Context, text: String) {
            val clip = ClipData.newPlainText(SECRET_LABEL, text)
            clip.description.extras = PersistableBundle().apply { putBoolean("android.content.extra.IS_SENSITIVE", true) }
            context.getSystemService(ClipboardManager::class.java)?.setPrimaryClip(clip)
        }

        /** Убирает из буфера только наш секрет (сверка по метке — без чтения самого текста). */
        private fun clearSecret(context: Context) {
            val cm = context.getSystemService(ClipboardManager::class.java) ?: return
            if (cm.primaryClipDescription?.label == SECRET_LABEL) cm.clearPrimaryClip()
        }

        private fun vpnActive(context: Context): Boolean {
            val cm = context.getSystemService(ConnectivityManager::class.java) ?: return false
            val caps = cm.getNetworkCapabilities(cm.activeNetwork ?: return false) ?: return false
            return caps.hasTransport(NetworkCapabilities.TRANSPORT_VPN)
        }
    }
}

/**
 * Страна устройства — для мостов Tor (какие работают именно там): по сети
 * оператора, по SIM, иначе по региону системы. Разрешений не нужно.
 */
internal fun country(context: Context): String? {
    val tm = context.getSystemService(Context.TELEPHONY_SERVICE) as? android.telephony.TelephonyManager
    return listOf(tm?.networkCountryIso, tm?.simCountryIso, java.util.Locale.getDefault().country)
        .firstOrNull { it != null && it.length == 2 }
        ?.lowercase()
}
