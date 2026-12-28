package com.quickdesk.androiddev.hud

import android.content.Context
import android.graphics.Color
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.home.QdIcon
import com.quickdesk.androiddev.home.qdIcon
import com.quickdesk.androiddev.session.DisplayPreferences

/**
 * Secondary drawer panel for live-effective display resolution, DPI scale,
 * screen orientation, frame rate cap, and remote audio mute.
 */
internal class DisplaySettingsPanel(
    context: Context,
    private val metrics: UiMetrics,
    private var prefs: DisplayPreferences,
    private val onBack: () -> Unit,
    private val onChanged: (DisplayPreferences) -> Unit,
    private val onResetToDefault: () -> Unit
) : LinearLayout(context) {

    private val resButtons = mutableMapOf<String, TextView>()
    private val dpiButtons = mutableMapOf<Int, TextView>()
    private val orientButtons = mutableMapOf<String, TextView>()
    private val fpsButtons = mutableMapOf<Int, TextView>()
    private val muteBtn: TextView
    private val scopeLabel: TextView
    private val resetDefaultBtn: TextView
    private val resSectionTitle: TextView
    private var currentDeviceName: String? = null
    private var currentHasCustomOverrides: Boolean = false

    init {
        orientation = VERTICAL

        val header = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            isFocusable = true
            background = metrics.darkRipple(null, 8f)
            setPadding(metrics.dp(4f), metrics.dp(4f), metrics.dp(4f), metrics.dp(10f))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onBack()
            }
        }
        header.addView(ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.CHEVRON_LEFT, 0xFFF8FAFC.toInt()))
        }, LayoutParams(metrics.dp(16f), metrics.dp(16f)))
        header.addView(TextView(context).apply {
            text = "显示与声音设置"
            textSize = 15f
            setTextColor(0xFFF8FAFC.toInt())
        }, LayoutParams(-2, -2).apply { marginStart = metrics.dp(6f) })
        addView(header, LayoutParams(-1, -2))

        // Per-device persistence indicator + reset button
        val scopeRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(2f), 0, metrics.dp(2f), metrics.dp(8f))
        }
        scopeLabel = TextView(context).apply {
            text = "当前跟随全局默认"
            textSize = 11.5f
            setTextColor(0xFF94A3B8.toInt())
        }
        resetDefaultBtn = TextView(context).apply {
            text = "恢复默认"
            textSize = 11f
            setTextColor(0xFF93C5FD.toInt())
            isClickable = true
            isFocusable = true
            visibility = View.GONE
            setPadding(metrics.dp(10f), metrics.dp(4f), metrics.dp(10f), metrics.dp(4f))
            background = metrics.darkRipple(metrics.pillDrawable(0x263B82F6, 0x553B82F6), 999f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onResetToDefault()
            }
        }
        scopeRow.addView(scopeLabel, LayoutParams(0, -2, 1f))
        scopeRow.addView(resetDefaultBtn, LayoutParams(-2, -2))
        addView(scopeRow, LayoutParams(-1, -2))

        // Frame rate & remote audio card
        val perfCard = makeCard()
        perfCard.addView(makeSectionTitle("帧率与声音"))
        val fpsRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(6f), 0, metrics.dp(8f))
        }
        for ((fps, label) in listOf(30 to "30 帧（省电）", 60 to "60 帧（流畅）")) {
            val btn = makeOptionChip(label) {
                updatePrefs(prefs.copy(targetFps = fps))
            }
            fpsButtons[fps] = btn
            fpsRow.addView(btn, LayoutParams(0, -2, 1f).apply {
                if (fps == 60) marginStart = metrics.dp(6f)
            })
        }
        perfCard.addView(fpsRow, LayoutParams(-1, -2))

        val soundRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(2f), metrics.dp(2f), metrics.dp(2f), 0)
        }
        soundRow.addView(TextView(context).apply {
            text = "远程声音（Windows 音频）"
            textSize = 12f
            setTextColor(0xFFE2E8F0.toInt())
        }, LayoutParams(0, -2, 1f))
        muteBtn = TextView(context).apply {
            textSize = 11f
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            setPadding(metrics.dp(12f), metrics.dp(5f), metrics.dp(12f), metrics.dp(5f))
            setOnClickListener {
                updatePrefs(prefs.copy(audioMuted = !prefs.audioMuted))
            }
        }
        soundRow.addView(muteBtn, LayoutParams(-2, -2))
        perfCard.addView(soundRow, LayoutParams(-1, -2))
        addView(perfCard, LayoutParams(-1, -2))

        // Resolution presets card
        val resCard = makeCard()
        resSectionTitle = makeSectionTitle("分辨率（在线切换）")
        resCard.addView(resSectionTitle)
        val resOptions = listOf(
            DisplayPreferences.RES_AUTO to "自适应",
            "1280x720" to "1280×720",
            "1600x900" to "1600×900",
            "1920x1080" to "1920×1080",
            "1920x1200" to "1920×1200",
            "2560x1440" to "2560×1440",
            "2560x1600" to "2560×1600",
            "3840x2160" to "3840×2160"
        )
        for (pair in resOptions.chunked(2)) {
            val row = LinearLayout(context).apply {
                orientation = HORIZONTAL
                setPadding(0, metrics.dp(6f), 0, 0)
            }
            pair.forEachIndexed { idx, (value, label) ->
                val btn = makeOptionChip(label) {
                    updatePrefs(prefs.copy(resolutionPreset = value))
                }
                resButtons[value] = btn
                row.addView(btn, LayoutParams(0, -2, 1f).apply {
                    if (idx > 0) marginStart = metrics.dp(6f)
                })
            }
            resCard.addView(row, LayoutParams(-1, -2))
        }
        addView(resCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        // DPI scale card
        val dpiCard = makeCard()
        dpiCard.addView(makeSectionTitle("Windows 缩放（DPI）"))
        val dpiOptions = listOf(
            0 to "自动",
            100 to "100%",
            125 to "125%",
            150 to "150%",
            175 to "175%",
            200 to "200%"
        )
        for (triple in dpiOptions.chunked(3)) {
            val row = LinearLayout(context).apply {
                orientation = HORIZONTAL
                setPadding(0, metrics.dp(6f), 0, 0)
            }
            triple.forEachIndexed { idx, (value, label) ->
                val btn = makeOptionChip(label) {
                    updatePrefs(prefs.copy(dpiScale = value))
                }
                dpiButtons[value] = btn
                row.addView(btn, LayoutParams(0, -2, 1f).apply {
                    if (idx > 0) marginStart = metrics.dp(6f)
                })
            }
            dpiCard.addView(row, LayoutParams(-1, -2))
        }
        addView(dpiCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        // Orientation lock card
        val orientCard = makeCard()
        orientCard.addView(makeSectionTitle("本机界面方向"))
        val orientRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(6f), 0, 0)
        }
        val orientOptions = listOf(
            DisplayPreferences.ORIENT_AUTO to "跟随系统",
            DisplayPreferences.ORIENT_LANDSCAPE to "锁定横屏",
            DisplayPreferences.ORIENT_PORTRAIT to "锁定竖屏"
        )
        orientOptions.forEachIndexed { idx, (value, label) ->
            val btn = makeOptionChip(label) {
                updatePrefs(prefs.copy(orientationMode = value))
            }
            orientButtons[value] = btn
            orientRow.addView(btn, LayoutParams(0, -2, 1f).apply {
                if (idx > 0) marginStart = metrics.dp(6f)
            })
        }
        orientCard.addView(orientRow, LayoutParams(-1, -2))
        addView(orientCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        refreshSelection()
    }

    fun syncPreferences(
        updated: DisplayPreferences,
        deviceName: String? = currentDeviceName,
        hasCustomOverrides: Boolean = currentHasCustomOverrides
    ) {
        prefs = updated
        currentDeviceName = deviceName
        currentHasCustomOverrides = hasCustomOverrides
        refreshSelection()
    }

    fun updateActualResolution(w: Int, h: Int) {
        resSectionTitle.text = if (w > 0 && h > 0) {
            "分辨率（当前画面：${w}×${h}）"
        } else {
            "分辨率（在线切换）"
        }
    }

    private fun updatePrefs(next: DisplayPreferences) {
        prefs = next
        refreshSelection()
        onChanged(next)
    }

    private fun refreshSelection() {
        val labelName = currentDeviceName?.takeIf { it.isNotBlank() } ?: "当前设备"
        if (currentHasCustomOverrides) {
            scopeLabel.text = "独立记住：$labelName"
            scopeLabel.setTextColor(0xFF93C5FD.toInt())
            resetDefaultBtn.visibility = View.VISIBLE
        } else {
            scopeLabel.text = "跟随全局默认：$labelName"
            scopeLabel.setTextColor(0xFF94A3B8.toInt())
            resetDefaultBtn.visibility = View.GONE
        }
        resButtons.forEach { (value, btn) -> applyChipStyle(btn, value == prefs.resolutionPreset) }
        dpiButtons.forEach { (value, btn) -> applyChipStyle(btn, value == prefs.dpiScale) }
        orientButtons.forEach { (value, btn) -> applyChipStyle(btn, value == prefs.orientationMode) }
        fpsButtons.forEach { (value, btn) -> applyChipStyle(btn, value == prefs.targetFps) }
        val soundOn = !prefs.audioMuted
        muteBtn.text = if (soundOn) "开" else "关"
        muteBtn.background = metrics.darkRipple(
            metrics.pillDrawable(if (soundOn) 0xFF3B82F6.toInt() else 0x33FFFFFF, 0),
            999f
        )
    }

    private fun makeCard(): LinearLayout = LinearLayout(context).apply {
        orientation = VERTICAL
        background = metrics.roundedDrawable(0xFF222834.toInt(), 0x28FFFFFF, 12f)
        setPadding(metrics.dp(10f), metrics.dp(10f), metrics.dp(10f), metrics.dp(10f))
    }

    private fun makeSectionTitle(title: String): TextView = TextView(context).apply {
        text = title
        textSize = 12f
        setTextColor(0xFF94A3B8.toInt())
    }

    private fun makeOptionChip(label: String, onClick: () -> Unit): TextView = TextView(context).apply {
        text = label
        textSize = 11.5f
        gravity = Gravity.CENTER
        isClickable = true
        isFocusable = true
        setPadding(metrics.dp(6f), metrics.dp(8f), metrics.dp(6f), metrics.dp(8f))
        setOnClickListener {
            it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            onClick()
        }
    }

    private fun applyChipStyle(view: TextView, selected: Boolean) {
        view.setTextColor(if (selected) Color.WHITE else 0xFFCBD5E1.toInt())
        view.background = metrics.darkRipple(
            metrics.roundedDrawable(
                if (selected) 0xFF3B82F6.toInt() else 0xFF2D3545.toInt(),
                if (selected) 0xFF60A5FA.toInt() else 0x28FFFFFF,
                8f
            ),
            8f
        )
    }
}
