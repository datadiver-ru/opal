package io.github.datadiverru.opal

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager

/**
 * Маскировка значка: на домашнем экране Опал выглядит как «Калькулятор» или
 * «Заметки». Значки — это activity-alias в манифесте, включён ровно один.
 * Название и значок в настройках телефона (список приложений) система берёт из
 * самого приложения, их так не скрыть — об этом говорит экран настроек Опала.
 */
internal object Disguise {
    /** Вид → (alias, подпись). Подписи — из ресурсов, как у значков в манифесте. */
    private val kinds = linkedMapOf(
        "opal" to (".LauncherOpal" to R.string.app_name),
        "calc" to (".LauncherCalc" to R.string.label_calc),
        "notes" to (".LauncherNotes" to R.string.label_notes),
    )

    private fun component(context: Context, alias: String) = ComponentName(context.packageName, context.packageName + alias)

    /** Какой значок сейчас на домашнем экране. */
    fun current(context: Context): String {
        val pm = context.packageManager
        for ((kind, pair) in kinds) {
            val state = pm.getComponentEnabledSetting(component(context, pair.first))
            val enabled = when (state) {
                PackageManager.COMPONENT_ENABLED_STATE_ENABLED -> true
                PackageManager.COMPONENT_ENABLED_STATE_DEFAULT -> kind == "opal" // так в манифесте
                else -> false
            }
            if (enabled) return kind
        }
        return "opal"
    }

    /** Подпись, под которой Опал сейчас виден (для недавних приложений и уведомлений). */
    fun label(context: Context): String = context.getString(kinds[current(context)]?.second ?: R.string.app_name)

    /** Включает выбранный значок и выключает остальные. Лаунчер обновится за секунду-другую. */
    fun set(context: Context, kind: String) {
        require(kind in kinds) { "неизвестный вид: $kind" }
        val pm = context.packageManager
        // Сначала включаем новый, потом гасим старые: иначе на миг не останется ни одного входа.
        val order = kinds.entries.sortedBy { if (it.key == kind) 0 else 1 }
        for ((k, pair) in order) {
            pm.setComponentEnabledSetting(
                component(context, pair.first),
                if (k == kind) PackageManager.COMPONENT_ENABLED_STATE_ENABLED else PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
                PackageManager.DONT_KILL_APP,
            )
        }
    }
}
