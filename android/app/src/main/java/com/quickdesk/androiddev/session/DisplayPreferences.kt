package com.quickdesk.androiddev.session

import android.content.Context

/**
 * Persisted display & audio preferences applied to active and upcoming RDP sessions.
 */
internal data class DisplayPreferences(
    val resolutionPreset: String = RES_AUTO,
    val dpiScale: Int = 0, // 0 = auto (150% phone, 125% tablet)
    val orientationMode: String = ORIENT_AUTO,
    val targetFps: Int = 60,
    val audioMuted: Boolean = false,
    val themeMode: String = THEME_SYSTEM,
    val autoSyncClipboard: Boolean = true
) {
    fun save(context: Context) {
        context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE).edit()
            .putString(KEY_RESOLUTION, resolutionPreset)
            .putInt(KEY_DPI, dpiScale)
            .putString(KEY_ORIENTATION, orientationMode)
            .putInt(KEY_FPS, targetFps)
            .putBoolean(KEY_MUTED, audioMuted)
            .putString(KEY_THEME, themeMode)
            .putBoolean(KEY_AUTO_SYNC_CLIPBOARD, autoSyncClipboard)
            .apply()
    }

    fun summaryText(): String {
        val resText = when (resolutionPreset) {
            RES_AUTO -> "自适应"
            RES_FOLLOW_ORIENT -> "跟随旋转"
            else -> resolutionPreset.replace("x", "×")
        }
        val dpiText = if (dpiScale == 0) "自动缩放" else "${dpiScale}%"
        val soundText = if (audioMuted) "静音" else "有声"
        return "$resText · $dpiText · ${targetFps}帧 · $soundText"
    }

    companion object {
        const val RES_AUTO = "auto"
        const val RES_FOLLOW_ORIENT = "follow_orient"
        const val ORIENT_AUTO = "auto"
        const val ORIENT_LANDSCAPE = "landscape"
        const val ORIENT_PORTRAIT = "portrait"
        const val THEME_SYSTEM = "system"
        const val THEME_LIGHT = "light"
        const val THEME_DARK = "dark"

        private const val PREFS_NAME = "quickdesk_display_prefs"
        private const val KEY_RESOLUTION = "resolution_preset"
        private const val KEY_DPI = "dpi_scale"
        private const val KEY_ORIENTATION = "orientation_mode"
        private const val KEY_FPS = "target_fps"
        private const val KEY_MUTED = "audio_muted"
        private const val KEY_THEME = "theme_mode"
        private const val KEY_AUTO_SYNC_CLIPBOARD = "auto_sync_clipboard"

        fun load(context: Context): DisplayPreferences {
            val sp = context.getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)
            return DisplayPreferences(
                resolutionPreset = sp.getString(KEY_RESOLUTION, RES_AUTO) ?: RES_AUTO,
                dpiScale = sp.getInt(KEY_DPI, 0),
                orientationMode = sp.getString(KEY_ORIENTATION, ORIENT_AUTO) ?: ORIENT_AUTO,
                targetFps = sp.getInt(KEY_FPS, 60),
                audioMuted = sp.getBoolean(KEY_MUTED, false),
                themeMode = sp.getString(KEY_THEME, THEME_SYSTEM) ?: THEME_SYSTEM,
                autoSyncClipboard = sp.getBoolean(KEY_AUTO_SYNC_CLIPBOARD, true)
            )
        }
    }
}
