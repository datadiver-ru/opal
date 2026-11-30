package io.github.datadiverru.opal

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.IBinder
import org.json.JSONObject
import java.io.File

/**
 * Приём сообщений в фоне. Служба переднего плана с тихим уведомлением «Опал на
 * связи» не даёт системе выгрузить процесс, а с ним и движок с Tor. Сама служба
 * ничего не делает: вся работа — в движке Flutter, который держит [OpalApp].
 */
class OpalService : Service() {
    override fun onBind(intent: Intent?): IBinder? = null

    override fun onCreate() {
        super.onCreate()
        OpalApp.engine(this) // Запуск после перезагрузки или перезапуска системой.
    }

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val n = Notifier.service(this)
        if (Build.VERSION.SDK_INT >= 34) {
            startForeground(Notifier.SERVICE_ID, n, FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING)
        } else {
            startForeground(Notifier.SERVICE_ID, n)
        }
        return START_STICKY
    }

    companion object {
        // ServiceInfo.FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING (API 34).
        private const val FOREGROUND_SERVICE_TYPE_REMOTE_MESSAGING = 1 shl 9

        fun start(context: Context) {
            val i = Intent(context, OpalService::class.java)
            context.startForegroundService(i)
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, OpalService::class.java))
        }
    }
}

/** После перезагрузки — снова на связи, если приём в фоне включён. */
class BootReceiver : BroadcastReceiver() {
    override fun onReceive(context: Context, intent: Intent) {
        if (intent.action != Intent.ACTION_BOOT_COMPLETED) return
        if (backgroundEnabled(context)) OpalService.start(context)
    }

    /** Та же настройка, что пишет приложение (prefs.json рядом с базой; секретов там нет). */
    private fun backgroundEnabled(context: Context): Boolean = try {
        val f = File(context.noBackupFilesDir, "prefs.json")
        JSONObject(f.readText()).optBoolean("background", true)
    } catch (_: Exception) {
        false
    }
}

/**
 * Уведомления. О сообщении — без текста, а на экране блокировки и без имени
 * собеседника: только «Новое сообщение».
 */
object Notifier {
    const val SERVICE_ID = 1
    private const val MESSAGES_ID = 2
    private const val CH_SERVICE = "service"
    private const val CH_MESSAGES = "messages"

    private fun manager(context: Context): NotificationManager {
        val nm = context.getSystemService(NotificationManager::class.java)
        // Повторное создание канала только обновляет его название — на случай,
        // если язык сменили; важность и выбор пользователя система не трогает.
        nm.createNotificationChannel(
            NotificationChannel(CH_SERVICE, Lang.t(context, "Опал на связи", "Opal is online"), NotificationManager.IMPORTANCE_MIN).apply {
                description = Lang.t(
                    context,
                    "Постоянное тихое уведомление, пока Опал принимает сообщения в фоне",
                    "A quiet ongoing notification while Opal receives messages in the background",
                )
                setShowBadge(false)
            },
        )
        nm.createNotificationChannel(
            NotificationChannel(CH_MESSAGES, Lang.t(context, "Сообщения", "Messages"), NotificationManager.IMPORTANCE_HIGH).apply {
                description = Lang.t(context, "Новые сообщения (без текста)", "New messages (no text)")
                lockscreenVisibility = Notification.VISIBILITY_PRIVATE
            },
        )
        return nm
    }

    fun allowed(context: Context): Boolean =
        Build.VERSION.SDK_INT < 33 ||
            context.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) == PackageManager.PERMISSION_GRANTED

    private fun openApp(context: Context): PendingIntent {
        val i = Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK or Intent.FLAG_ACTIVITY_SINGLE_TOP)
        return PendingIntent.getActivity(context, 0, i, PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)
    }

    fun service(context: Context): Notification {
        manager(context)
        return Notification.Builder(context, CH_SERVICE)
            .setSmallIcon(R.drawable.ic_stat_opal)
            // Под маскировкой — нейтрально, без слов «Опал» и «Tor».
            .setContentTitle(if (disguised(context)) Disguise.label(context) else Lang.t(context, "Опал на связи", "Opal is online"))
            .setContentText(
                if (disguised(context)) {
                    Lang.t(context, "Работает в фоне", "Running in the background")
                } else {
                    Lang.t(context, "Принимаю сообщения через Tor", "Receiving messages over Tor")
                },
            )
            .setContentIntent(openApp(context))
            .setOngoing(true)
            .setShowWhen(false)
            .build()
    }

    fun message(context: Context, text: String) {
        if (!allowed(context)) return
        val nm = manager(context)
        val public = Notification.Builder(context, CH_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_opal)
            .setContentTitle(Disguise.label(context))
            .setContentText(
                if (disguised(context)) {
                    Lang.t(context, "Новое уведомление", "New notification")
                } else {
                    Lang.t(context, "Новое сообщение", "New message")
                },
            )
            .build()
        val n = Notification.Builder(context, CH_MESSAGES)
            .setSmallIcon(R.drawable.ic_stat_opal)
            .setContentTitle(Disguise.label(context))
            .setContentText(if (disguised(context)) Lang.t(context, "Новое уведомление", "New notification") else text)
            .setVisibility(Notification.VISIBILITY_PRIVATE)
            .setPublicVersion(public)
            .setCategory(Notification.CATEGORY_MESSAGE)
            .setContentIntent(openApp(context))
            .setAutoCancel(true)
            .build()
        nm.notify(MESSAGES_ID, n)
    }

    private fun disguised(context: Context) = Disguise.current(context) != "opal"

    fun clearMessages(context: Context) {
        context.getSystemService(NotificationManager::class.java).cancel(MESSAGES_ID)
    }
}
