package com.keepwork.aipet.dev

import android.content.ComponentName
import android.content.Context
import android.content.pm.PackageManager

/**
 * Offline-safe bundled 大肥鱼 multi-expression launcher icon switcher via <activity-alias>.
 * Shares the same preset IDs as the production cloud app so icon rotation can be tested offline.
 */
object AppIconManager {
    private const val PREFS = "baifan-app-icon-dev"
    private const val KEY_ACTIVE = "active-id"

    enum class Preset(val id: String, val label: String, val aliasSuffix: String) {
        DEFAULT("default", "糖醋大厨（默认）", ".LauncherDefault"),
        HAPPY("happy", "开心送花", ".LauncherHappy"),
        THINKING("thinking", "认真搬砖", ".LauncherThinking"),
        SLEEPING("sleeping", "摸鱼打盹", ".LauncherSleeping"),
        CAKE("cake", "干饭吃蛋糕", ".LauncherCake"),
        DETERMINED("determined", "加油鼓劲", ".LauncherDetermined");

        companion object {
            fun byId(raw: String?): Preset? {
                val key = raw?.trim()?.lowercase() ?: return null
                return entries.firstOrNull { it.id == key }
            }
        }
    }

    fun activePreset(context: Context): Preset {
        val app = context.applicationContext
        val pm = app.packageManager
        val pkg = app.packageName
        for (preset in Preset.entries) {
            val state = pm.getComponentEnabledSetting(ComponentName(pkg, pkg + preset.aliasSuffix))
            if (state == PackageManager.COMPONENT_ENABLED_STATE_ENABLED) return preset
        }
        val saved = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY_ACTIVE, null)
        return Preset.byId(saved) ?: Preset.DEFAULT
    }

    /** Enables the target alias first, then disables sibling aliases to keep a launcher entry active. */
    fun applyPreset(context: Context, preset: Preset): Boolean {
        val app = context.applicationContext
        val pm = app.packageManager
        val pkg = app.packageName
        return try {
            pm.setComponentEnabledSetting(
                ComponentName(pkg, pkg + preset.aliasSuffix),
                PackageManager.COMPONENT_ENABLED_STATE_ENABLED,
                PackageManager.DONT_KILL_APP
            )
            for (other in Preset.entries) {
                if (other == preset) continue
                val cn = ComponentName(pkg, pkg + other.aliasSuffix)
                if (pm.getComponentEnabledSetting(cn) != PackageManager.COMPONENT_ENABLED_STATE_DISABLED) {
                    pm.setComponentEnabledSetting(
                        cn,
                        PackageManager.COMPONENT_ENABLED_STATE_DISABLED,
                        PackageManager.DONT_KILL_APP
                    )
                }
            }
            app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
                .edit().putString(KEY_ACTIVE, preset.id).apply()
            true
        } catch (_: RuntimeException) {
            false
        }
    }

    /** Forward-compatible helper matching remote config IDs: unknown IDs are ignored safely. */
    fun applyPresetById(context: Context, rawId: String?): Boolean {
        val preset = Preset.byId(rawId) ?: return false
        return applyPreset(context, preset)
    }
}
