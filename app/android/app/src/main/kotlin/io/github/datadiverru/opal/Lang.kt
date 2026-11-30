package io.github.datadiverru.opal

import android.content.Context
import org.json.JSONObject
import java.io.File
import java.util.Locale

/**
 * Язык текстов, которые пишет сама Android-часть (уведомления, сканер, плеер), —
 * тот же, что выбран в настройках Опала (prefs.json, ключ lang), а если там
 * «как в системе» — по языку телефона, как в i18n.dart.
 */
internal object Lang {
    private val russianReaders = setOf("ru", "be", "uk", "kk", "ky", "uz", "tg", "tk")

    fun english(context: Context): Boolean {
        val chosen = try {
            JSONObject(File(context.noBackupFilesDir, "prefs.json").readText()).optString("lang", "")
        } catch (_: Exception) {
            ""
        }
        return when (chosen) {
            "en" -> true
            "ru" -> false
            else -> Locale.getDefault().language !in russianReaders
        }
    }

    /** Текст на языке интерфейса. */
    fun t(context: Context, ru: String, en: String): String = if (english(context)) en else ru
}
