package com.quickdesk.androiddev.hud

import android.content.Context
import android.graphics.Color
import android.graphics.drawable.GradientDrawable
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.View
import android.view.ViewGroup
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.quickdesk.androiddev.home.QdIcon
import com.quickdesk.androiddev.home.qdIcon
import com.quickdesk.androiddev.session.DisplayPreferences

internal class RightDrawerView(
    context: Context,
    private val metrics: UiMetrics,
    initialDisplayPrefs: DisplayPreferences,
    private val onClose: () -> Unit,
    private val onDisconnect: () -> Unit,
    private val onRotateScreen: () -> Unit,
    private val onToggleReadOnly: () -> Boolean,
    private val onResetZoom: () -> Unit,
    private val onSelectInputMode: (touch: Boolean) -> Unit,
    private val onToggleVirtualMouse: () -> Boolean,
    private val onToggleKeyboard: () -> Unit,
    private val onSendClipboard: () -> Unit,
    private val onPullClipboard: () -> Unit,
    private val onDisplayPrefsChanged: (DisplayPreferences) -> Unit,
    private val onResetDeviceDisplayPrefs: () -> Unit,
    private val onShortcut: (first: Int, second: Int) -> Unit,
    private val onSetQuickViewBitrate: (kbps: Int) -> Unit,
    private val onSendSas: () -> Unit,
    private val onQuickLogin: () -> Unit
) : LinearLayout(context) {

    private val statusChip: TextView
    private val readonlyTile: IconTileView
    private val touchSegBtn: TextView
    private val pointerSegBtn: TextView
    private val vmouseSwitchBtn: TextView
    private val autoClipBtn: TextView
    private val quickViewCard: LinearLayout
    private val qvBitrateButtons = mutableListOf<Pair<Int, TextView>>()
    private val quickLoginBtn: TextView
    private val sasBtn: TextView
    private val displaySummaryText: TextView
    private val cardPanel: LinearLayout
    private val displayPanel: DisplaySettingsPanel

    private val cardScroll: ScrollView
    private val rail: LinearLayout
    private val railButtons: List<LinearLayout>
    private var isPortraitLayout: Boolean? = null
    private var currentPrefs: DisplayPreferences = initialDisplayPrefs

    init {
        orientation = HORIZONTAL

        cardScroll = ScrollView(context)
        val cardStack = FrameLayout(context).apply {
            setPadding(metrics.dp(12f), metrics.dp(12f), metrics.dp(12f), metrics.dp(12f))
        }
        cardPanel = LinearLayout(context).apply {
            orientation = VERTICAL
        }
        displayPanel = DisplaySettingsPanel(
            context = context,
            metrics = metrics,
            prefs = initialDisplayPrefs,
            onBack = { showMainPanel() },
            onChanged = { prefs ->
                displaySummaryText.text = prefs.summaryText()
                onDisplayPrefsChanged(prefs)
            },
            onResetToDefault = onResetDeviceDisplayPrefs
        ).apply { visibility = View.GONE }
        cardStack.addView(cardPanel, FrameLayout.LayoutParams(-1, -2))
        cardStack.addView(displayPanel, FrameLayout.LayoutParams(-1, -2))
        cardScroll.addView(cardStack, ViewGroup.LayoutParams(-1, -2))

        statusChip = TextView(context).apply {
            text = "正在连接…"
            textSize = 11f
            setTextColor(0xFF93C5FD.toInt())
            background = metrics.roundedDrawable(0x223B82F6, 0x443B82F6, 10f)
            setPadding(metrics.dp(10f), metrics.dp(7f), metrics.dp(10f), metrics.dp(7f))
        }
        cardPanel.addView(statusChip, LayoutParams(-1, -2))

        val tilesRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(10f), 0, metrics.dp(10f))
        }
        val exitTile = metrics.makeTile(context, QdIcon.POWER, "退出远控", danger = true) {
            onClose()
            onDisconnect()
        }
        val rotateTile = metrics.makeTile(context, QdIcon.ROTATE_CW, "旋转屏幕", danger = false) {
            onRotateScreen()
        }
        readonlyTile = metrics.makeTile(context, QdIcon.EYE, "仅观看", danger = false) {
            setReadOnlyActive(onToggleReadOnly())
        }
        val resetZoomTile = metrics.makeTile(context, QdIcon.SCAN, "复位缩放", danger = false) {
            onResetZoom()
        }
        tilesRow.addView(exitTile, LayoutParams(0, -2, 1f))
        tilesRow.addView(rotateTile, LayoutParams(0, -2, 1f).apply { marginStart = metrics.dp(6f) })
        tilesRow.addView(readonlyTile, LayoutParams(0, -2, 1f).apply { marginStart = metrics.dp(6f) })
        tilesRow.addView(resetZoomTile, LayoutParams(0, -2, 1f).apply { marginStart = metrics.dp(6f) })
        cardPanel.addView(tilesRow, LayoutParams(-1, -2))

        val modeCard = LinearLayout(context).apply {
            orientation = VERTICAL
            background = metrics.roundedDrawable(0xFF222834.toInt(), 0x28FFFFFF, 14f)
            setPadding(metrics.dp(10f), metrics.dp(10f), metrics.dp(10f), metrics.dp(10f))
        }
        val segContainer = LinearLayout(context).apply {
            orientation = HORIZONTAL
            background = metrics.roundedDrawable(0x55000000, 0x10FFFFFF, 10f)
            setPadding(metrics.dp(3f), metrics.dp(3f), metrics.dp(3f), metrics.dp(3f))
        }
        touchSegBtn = TextView(context).apply {
            text = "屏幕触控"
            textSize = 12f
            gravity = Gravity.CENTER
            setPadding(0, metrics.dp(8f), 0, metrics.dp(8f))
            setOnClickListener {
                setTouchModeSelected(true)
                onSelectInputMode(true)
            }
        }
        pointerSegBtn = TextView(context).apply {
            text = "鼠标指针"
            textSize = 12f
            gravity = Gravity.CENTER
            setPadding(0, metrics.dp(8f), 0, metrics.dp(8f))
            setOnClickListener {
                setTouchModeSelected(false)
                onSelectInputMode(false)
            }
        }
        segContainer.addView(touchSegBtn, LayoutParams(0, -2, 1f))
        segContainer.addView(pointerSegBtn, LayoutParams(0, -2, 1f))
        modeCard.addView(segContainer, LayoutParams(-1, -2))

        val vmRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(2f), metrics.dp(10f), metrics.dp(2f), metrics.dp(2f))
        }
        val vmLabel = TextView(context).apply {
            text = "虚拟鼠标"
            textSize = 13f
            setTextColor(0xFFF1F5F9.toInt())
        }
        vmouseSwitchBtn = TextView(context).apply {
            text = "关"
            textSize = 11f
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            setPadding(metrics.dp(12f), metrics.dp(4f), metrics.dp(12f), metrics.dp(4f))
            setOnClickListener { setVirtualMouseChecked(onToggleVirtualMouse()) }
        }
        vmRow.addView(vmLabel, LayoutParams(0, -2, 1f))
        vmRow.addView(vmouseSwitchBtn, LayoutParams(-2, -2))
        modeCard.addView(vmRow, LayoutParams(-1, -2))
        cardPanel.addView(modeCard, LayoutParams(-1, -2))

        // User-triggered + optional automatic bidirectional plain-text clipboard
        val clipCard = LinearLayout(context).apply {
            orientation = VERTICAL
            background = metrics.roundedDrawable(0xFF222834.toInt(), 0x28FFFFFF, 12f)
            setPadding(metrics.dp(10f), metrics.dp(8f), metrics.dp(10f), metrics.dp(8f))
        }
        val clipTopRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        val clipLabel = TextView(context).apply {
            text = "剪贴板"
            textSize = 13f
            setTextColor(0xFFF1F5F9.toInt())
        }
        val sendClipBtn = metrics.makeChipButton(context, "发到电脑", false) { onSendClipboard() }
        val pullClipBtn = metrics.makeChipButton(context, "拉到手机", false) { onPullClipboard() }
        clipTopRow.addView(clipLabel, LayoutParams(0, -2, 1f))
        clipTopRow.addView(sendClipBtn, LayoutParams(-2, -2))
        clipTopRow.addView(pullClipBtn.withStartMargin(metrics.dp(6f)))
        clipCard.addView(clipTopRow, LayoutParams(-1, -2))

        val autoClipRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, metrics.dp(8f), 0, 0)
        }
        autoClipRow.addView(TextView(context).apply {
            text = "切回自动同步"
            textSize = 11.5f
            setTextColor(0xFF94A3B8.toInt())
        }, LayoutParams(0, -2, 1f))
        autoClipBtn = TextView(context).apply {
            textSize = 11f
            setTextColor(Color.WHITE)
            gravity = Gravity.CENTER
            setPadding(metrics.dp(12f), metrics.dp(4f), metrics.dp(12f), metrics.dp(4f))
            setOnClickListener {
                val next = currentPrefs.copy(autoSyncClipboard = !currentPrefs.autoSyncClipboard)
                currentPrefs = next
                setAutoClipChecked(next.autoSyncClipboard)
                onDisplayPrefsChanged(next)
            }
        }
        autoClipRow.addView(autoClipBtn, LayoutParams(-2, -2))
        clipCard.addView(autoClipRow, LayoutParams(-1, -2))
        cardPanel.addView(clipCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        // QuickView live bitrate + Ctrl+Alt+Del card
        quickViewCard = LinearLayout(context).apply {
            orientation = VERTICAL
            background = metrics.roundedDrawable(0xFF222834.toInt(), 0x28FFFFFF, 12f)
            setPadding(metrics.dp(10f), metrics.dp(8f), metrics.dp(10f), metrics.dp(8f))
            visibility = View.GONE
        }
        quickViewCard.addView(TextView(context).apply {
            text = "QuickView 画质与控制"
            textSize = 13f
            setTextColor(0xFFF1F5F9.toInt())
            setPadding(0, 0, 0, metrics.dp(8f))
        })
        val brRow1 = LinearLayout(context).apply { orientation = HORIZONTAL }
        val brRow2 = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(6f), 0, 0)
        }
        val presets = listOf(0 to "自动", 4000 to "省流4M", 8000 to "均衡8M", 14000 to "高清14M", 24000 to "原画24M")
        presets.forEachIndexed { idx, (kbps, label) ->
            val btn = metrics.makeChipButton(context, label, kbps == 0) {
                setQuickViewBitrateSelected(kbps)
                onSetQuickViewBitrate(kbps)
            }
            qvBitrateButtons.add(kbps to btn)
            val targetRow = if (idx < 3) brRow1 else brRow2
            targetRow.addView(btn.withStartMargin(if (targetRow.childCount > 0) metrics.dp(6f) else 0))
        }
        quickViewCard.addView(brRow1, LayoutParams(-1, -2))
        quickViewCard.addView(brRow2, LayoutParams(-1, -2))
        val actionRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(8f), 0, 0)
        }
        quickLoginBtn = metrics.makeChipButton(context, "一键登录", true) {
            onClose()
            onQuickLogin()
        }
        sasBtn = metrics.makeChipButton(context, "Ctrl + Alt + Del", false) {
            onSendSas()
            onClose()
        }
        actionRow.addView(quickLoginBtn)
        actionRow.addView(sasBtn.withStartMargin(metrics.dp(6f)))
        quickViewCard.addView(actionRow, LayoutParams(-1, -2))
        cardPanel.addView(quickViewCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        // Secondary Display & Sound settings entry
        val displayCard = LinearLayout(context).apply {
            orientation = VERTICAL
            isClickable = true
            isFocusable = true
            background = metrics.darkRipple(metrics.roundedDrawable(0xFF222834.toInt(), 0x28FFFFFF, 12f), 12f)
            setPadding(metrics.dp(12f), metrics.dp(10f), metrics.dp(12f), metrics.dp(10f))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                cardPanel.visibility = View.GONE
                displayPanel.visibility = View.VISIBLE
            }
        }
        val displayHeader = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        displayHeader.addView(TextView(context).apply {
            text = "显示与声音设置"
            textSize = 13f
            setTextColor(0xFFF1F5F9.toInt())
        }, LayoutParams(0, -2, 1f))
        displayHeader.addView(ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.CHEVRON_RIGHT, 0xFF94A3B8.toInt()))
        }, LayoutParams(metrics.dp(15f), metrics.dp(15f)))
        displaySummaryText = TextView(context).apply {
            text = initialDisplayPrefs.summaryText()
            textSize = 11f
            setTextColor(0xFF94A3B8.toInt())
            setPadding(0, metrics.dp(3f), 0, 0)
        }
        displayCard.addView(displayHeader, LayoutParams(-1, -2))
        displayCard.addView(displaySummaryText, LayoutParams(-1, -2))
        cardPanel.addView(displayCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        // Collapsible System Shortcuts
        val shortcutsSubgrid = LinearLayout(context).apply {
            orientation = VERTICAL
            visibility = View.GONE
            setPadding(0, metrics.dp(6f), 0, 0)
        }
        val shortcutsChevron = ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.CHEVRON_RIGHT, 0xFF94A3B8.toInt()))
        }
        val shortcutsHeader = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            isFocusable = true
            background = metrics.darkRipple(metrics.roundedDrawable(0xFF222834.toInt(), 0x28FFFFFF, 12f), 12f)
            setPadding(metrics.dp(12f), metrics.dp(10f), metrics.dp(12f), metrics.dp(10f))
            addView(TextView(context).apply {
                text = "系统快捷操作"
                textSize = 13f
                setTextColor(0xFFF1F5F9.toInt())
            }, LayoutParams(0, -2, 1f))
            addView(shortcutsChevron, LayoutParams(metrics.dp(15f), metrics.dp(15f)))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                val show = shortcutsSubgrid.visibility != View.VISIBLE
                shortcutsSubgrid.visibility = if (show) View.VISIBLE else View.GONE
                shortcutsChevron.setImageDrawable(
                    qdIcon(context, if (show) QdIcon.CHEVRON_DOWN else QdIcon.CHEVRON_RIGHT, 0xFF94A3B8.toInt())
                )
            }
        }
        cardPanel.addView(shortcutsHeader, LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })

        val sysRow1 = LinearLayout(context).apply { orientation = HORIZONTAL }
        sysRow1.addView(metrics.makeChipButton(context, "Win + R", false) { fireCombo(0xe05b, 0x13) })
        sysRow1.addView(metrics.makeChipButton(context, "Alt + Tab", false) { fireCombo(0x38, 0x0f) }.withStartMargin(metrics.dp(6f)))
        sysRow1.addView(metrics.makeChipButton(context, "Ctrl + C", false) { fireCombo(0x1d, 0x2e) }.withStartMargin(metrics.dp(6f)))
        val sysRow2 = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(6f), 0, 0)
        }
        sysRow2.addView(metrics.makeChipButton(context, "Ctrl + V", false) { fireCombo(0x1d, 0x2f) })
        sysRow2.addView(metrics.makeChipButton(context, "Win + D", false) { fireCombo(0xe05b, 0x20) }.withStartMargin(metrics.dp(6f)))
        sysRow2.addView(metrics.makeChipButton(context, "Win + Tab", false) { fireCombo(0xe05b, 0x0f) }.withStartMargin(metrics.dp(6f)))
        shortcutsSubgrid.addView(sysRow1)
        shortcutsSubgrid.addView(sysRow2)
        cardPanel.addView(shortcutsSubgrid, LayoutParams(-1, -2))

        // Rightmost narrow black rail (or bottom bar in portrait)
        rail = LinearLayout(context).apply {
            gravity = Gravity.CENTER
            setBackgroundColor(0xFC0D1016.toInt())
        }
        val opBtn = makeRailBtn(QdIcon.SLIDERS, "操作", true) {}
        val kbdBtn = makeRailBtn(QdIcon.KEYBOARD, "键盘", false) {
            onClose()
            onToggleKeyboard()
        }
        val desktopBtn = makeRailBtn(QdIcon.MONITOR, "显示桌面", false) {
            fireCombo(0xe05b, 0x20)
        }
        val windowsBtn = makeRailBtn(QdIcon.APP_WINDOW, "所有窗口", false) {
            fireCombo(0xe05b, 0x0f)
        }
        railButtons = listOf(opBtn, kbdBtn, desktopBtn, windowsBtn)
        railButtons.forEach { rail.addView(it) }

        addView(cardScroll)
        addView(rail)

        setPortraitLayout(false, 0)
        setTouchModeSelected(true)
        setVirtualMouseChecked(false)
        setAutoClipChecked(initialDisplayPrefs.autoSyncClipboard)
    }

    fun setPortraitLayout(portrait: Boolean, containerHeightPx: Int) {
        if (isPortraitLayout == portrait && (!portrait || containerHeightPx <= 0)) return
        isPortraitLayout = portrait

        val r = metrics.dpf(16f)
        if (portrait) {
            orientation = VERTICAL
            cardScroll.background = GradientDrawable().apply {
                setColor(0xF7161A22.toInt())
                setStroke(metrics.dp(1f), 0x28FFFFFF)
                cornerRadii = floatArrayOf(r, r, r, r, 0f, 0f, 0f, 0f)
            }
            val panelHeight = if (containerHeightPx > 0) {
                (containerHeightPx * 0.48f).toInt().coerceIn(metrics.dp(240f), metrics.dp(420f))
            } else {
                metrics.dp(340f)
            }
            cardScroll.layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, panelHeight)
            rail.orientation = HORIZONTAL
            rail.setPadding(metrics.dp(8f), metrics.dp(6f), metrics.dp(8f), metrics.dp(6f))
            rail.layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, metrics.dp(56f))
            railButtons.forEach { btn ->
                btn.layoutParams = LayoutParams(0, LayoutParams.MATCH_PARENT, 1f)
            }
        } else {
            orientation = HORIZONTAL
            cardScroll.background = GradientDrawable().apply {
                setColor(0xF7161A22.toInt())
                setStroke(metrics.dp(1f), 0x28FFFFFF)
                cornerRadii = floatArrayOf(r, r, 0f, 0f, 0f, 0f, r, r)
            }
            cardScroll.layoutParams = LayoutParams(metrics.dp(268f), LayoutParams.MATCH_PARENT)
            rail.orientation = VERTICAL
            rail.setPadding(metrics.dp(4f), metrics.dp(12f), metrics.dp(4f), metrics.dp(12f))
            rail.layoutParams = LayoutParams(metrics.dp(64f), LayoutParams.MATCH_PARENT)
            railButtons.forEach { btn ->
                btn.layoutParams = LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f)
            }
        }
        requestLayout()
    }

    fun updateStatus(
        text: String,
        fps: Int = 0,
        decodeMs: Int = 0,
        rxBytes: Long = 0L,
        txBytes: Long = 0L,
        liveBps: Long = 0L
    ) {
        val header = if (fps > 0 && text.startsWith("已连接")) {
            "$text · ${fps}fps · ${decodeMs}ms"
        } else {
            text
        }
        statusChip.text = if (rxBytes + txBytes > 0L && text.startsWith("已连接")) {
            "$header\n流量 ↓${formatTrafficBytes(rxBytes)} ↑${formatTrafficBytes(txBytes)} · ${formatTrafficBytes(liveBps)}/s"
        } else {
            header
        }
    }

    private fun formatTrafficBytes(bytes: Long): String {
        val b = bytes.coerceAtLeast(0L)
        return when {
            b < 1024L -> "${b}B"
            b < 1024L * 1024L -> String.format(java.util.Locale.US, "%.1fKB", b / 1024.0)
            b < 1024L * 1024L * 1024L -> String.format(java.util.Locale.US, "%.1fMB", b / (1024.0 * 1024.0))
            else -> String.format(java.util.Locale.US, "%.2fGB", b / (1024.0 * 1024.0 * 1024.0))
        }
    }

    fun syncDisplayPreferences(
        prefs: DisplayPreferences,
        deviceName: String?,
        hasCustomOverrides: Boolean
    ) {
        currentPrefs = prefs
        setAutoClipChecked(prefs.autoSyncClipboard)
        displaySummaryText.text = prefs.summaryText()
        displayPanel.syncPreferences(prefs, deviceName, hasCustomOverrides)
    }

    fun updateActualResolution(w: Int, h: Int) {
        displayPanel.updateActualResolution(w, h)
    }

    fun showMainPanel() {
        displayPanel.visibility = View.GONE
        cardPanel.visibility = View.VISIBLE
    }

    fun setQuickViewMode(enabled: Boolean, isMac: Boolean) {
        quickViewCard.visibility = if (enabled) View.VISIBLE else View.GONE
        sasBtn.visibility = if (enabled && !isMac) View.VISIBLE else View.GONE
        if (enabled) {
            setQuickViewBitrateSelected(0)
        }
    }

    private fun setQuickViewBitrateSelected(selectedKbps: Int) {
        qvBitrateButtons.forEach { (kbps, btn) ->
            val active = kbps == selectedKbps
            btn.background = metrics.darkRipple(
                metrics.pillDrawable(if (active) 0xFF3B82F6.toInt() else 0x24FFFFFF, 0x33FFFFFF),
                999f
            )
            btn.setTextColor(if (active) Color.WHITE else 0xFFE2E8F0.toInt())
        }
    }

    fun setTouchModeSelected(touch: Boolean) {
        touchSegBtn.background = metrics.darkRipple(
            if (touch) metrics.roundedDrawable(0xFF3B82F6.toInt(), 0, 8f) else null,
            8f
        )
        touchSegBtn.setTextColor(if (touch) Color.WHITE else 0xFFCBD5E1.toInt())
        pointerSegBtn.background = metrics.darkRipple(
            if (!touch) metrics.roundedDrawable(0xFF3B82F6.toInt(), 0, 8f) else null,
            8f
        )
        pointerSegBtn.setTextColor(if (!touch) Color.WHITE else 0xFFCBD5E1.toInt())
    }

    fun setVirtualMouseChecked(enabled: Boolean) {
        vmouseSwitchBtn.text = if (enabled) "开" else "关"
        vmouseSwitchBtn.background = metrics.darkRipple(
            metrics.pillDrawable(if (enabled) 0xFF3B82F6.toInt() else 0x33FFFFFF, 0),
            999f
        )
    }

    private fun setAutoClipChecked(enabled: Boolean) {
        autoClipBtn.text = if (enabled) "开" else "关"
        autoClipBtn.background = metrics.darkRipple(
            metrics.pillDrawable(if (enabled) 0xFF3B82F6.toInt() else 0x33FFFFFF, 0),
            999f
        )
    }

    fun setReadOnlyActive(active: Boolean) {
        readonlyTile.background = metrics.darkRipple(
            metrics.roundedDrawable(
                if (active) 0xFF3B82F6.toInt() else 0x14FFFFFF,
                0x16FFFFFF,
                12f
            ),
            12f
        )
        readonlyTile.setColors(if (active) Color.WHITE else 0xFFE2E8F0.toInt())
    }

    private fun fireCombo(first: Int, second: Int) {
        onShortcut(first, second)
        onClose()
    }

    private fun makeRailBtn(icon: QdIcon, label: String, active: Boolean, onClick: () -> Unit): LinearLayout =
        LinearLayout(context).apply {
            orientation = VERTICAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            background = metrics.darkRipple(null, 10f)
            val fg = if (active) 0xFF60A5FA.toInt() else 0xFFCBD5E1.toInt()
            addView(ImageView(context).apply {
                setImageDrawable(qdIcon(context, icon, fg))
            }, LayoutParams(metrics.dp(18f), metrics.dp(18f)))
            addView(TextView(context).apply {
                text = label
                textSize = 10f
                gravity = Gravity.CENTER
                setTextColor(fg)
            }, LayoutParams(-2, -2).apply { topMargin = metrics.dp(3f) })
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onClick()
            }
        }
}
