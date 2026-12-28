package com.quickdesk.androiddev.hud

import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.RdpBridge
import com.quickdesk.androiddev.desktop.DesktopView
import com.quickdesk.androiddev.desktop.DirectImeView
import com.quickdesk.androiddev.session.DisplayPreferences

/**
 * Coordinates the session HUD overlay: floating ball, right dual-layer drawer,
 * virtual mouse, direct IME keyboard bar, and auto-reconnect banner.
 */
internal class SessionHudController(
    private val context: Context,
    hostContainer: FrameLayout,
    private val desktopView: DesktopView,
    initialDisplayPrefs: DisplayPreferences,
    onRotateScreen: () -> Unit,
    onDisconnect: () -> Unit,
    onSendClipboard: () -> Unit,
    onPullClipboard: () -> Unit,
    onDisplayPrefsChanged: (DisplayPreferences) -> Unit,
    onResetDeviceDisplayPrefs: () -> Unit,
    onCancelReconnect: () -> Unit
) {
    private val metrics = UiMetrics(context)
    private val overlayRoot = FrameLayout(context).apply {
        visibility = View.GONE
        clipChildren = false
    }

    private val directImeView = DirectImeView(context)
    private val readonlyBadge: TextView
    private val reconnectBanner: LinearLayout
    private val reconnectText: TextView
    private val floatingBall: TextView
    private val vmouseMini: TextView
    private val virtualMouseView: VirtualMouseView
    private val drawerScrim: View
    private val rightDrawer: RightDrawerView
    private val keyboardBar: KeyboardBarView

    private var vmouseEnabled = false
    private var vmouseExpanded = false
    private var kbdOpen = false

    init {
        hostContainer.addView(overlayRoot, FrameLayout.LayoutParams(-1, -1))
        overlayRoot.addView(directImeView, FrameLayout.LayoutParams(1, 1))

        overlayRoot.addOnLayoutChangeListener { _, left, top, right, bottom, oldLeft, oldTop, oldRight, oldBottom ->
            val w = right - left
            val h = bottom - top
            val oldW = oldRight - oldLeft
            val oldH = oldBottom - oldTop
            if (w > 0 && h > 0 && (w != oldW || h != oldH)) {
                floatingBall.translationX = 0f
                floatingBall.translationY = 0f
                vmouseMini.translationX = 0f
                vmouseMini.translationY = 0f
                syncDrawerLayout(w, h)
                if (vmouseExpanded) {
                    virtualMouseView.post { virtualMouseView.ensurePlaced() }
                }
            }
        }

        readonlyBadge = TextView(context).apply {
            text = "仅观看模式 · 触控仅平移/缩放"
            textSize = 11f
            setTextColor(0xFFFDE68A.toInt())
            setPadding(metrics.dp(12f), metrics.dp(4f), metrics.dp(12f), metrics.dp(4f))
            background = metrics.pillDrawable(0x40F59E0B, 0x8CF59E0B.toInt())
            visibility = View.GONE
        }
        overlayRoot.addView(
            readonlyBadge,
            FrameLayout.LayoutParams(-2, -2).apply {
                gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
                topMargin = metrics.dp(12f)
            }
        )

        // Cancelable auto-reconnect banner
        reconnectBanner = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(12f), metrics.dp(6f), metrics.dp(8f), metrics.dp(6f))
            background = metrics.pillDrawable(0xD81E293B.toInt(), 0x663B82F6)
            visibility = View.GONE
        }
        reconnectText = TextView(context).apply {
            text = "正在重连…"
            textSize = 12f
            setTextColor(0xFFF8FAFC.toInt())
        }
        val cancelBtn = metrics.makeChipButton(context, "取消", false) { onCancelReconnect() }
        reconnectBanner.addView(reconnectText)
        reconnectBanner.addView(cancelBtn.withStartMargin(metrics.dp(10f)))
        overlayRoot.addView(
            reconnectBanner,
            FrameLayout.LayoutParams(-2, -2).apply {
                gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
                topMargin = metrics.dp(44f)
            }
        )

        val ballSize = metrics.dp(44f)
        floatingBall = TextView(context).apply {
            text = "⚙"
            textSize = 18f
            setTextColor(0xFFF8FAFC.toInt())
            gravity = Gravity.CENTER
            background = metrics.circleDrawable(0xCC181C24.toInt(), 0x40FFFFFF)
            elevation = metrics.dpf(8f)
        }
        overlayRoot.addView(
            floatingBall,
            FrameLayout.LayoutParams(ballSize, ballSize).apply {
                gravity = Gravity.TOP or Gravity.END
                topMargin = metrics.dp(14f)
                marginEnd = metrics.dp(14f)
            }
        )
        DraggableBallHelper.attach(floatingBall, overlayRoot, metrics) { openDrawer(true) }

        vmouseMini = TextView(context).apply {
            text = "🖱"
            textSize = 17f
            setTextColor(0xFF0F172A.toInt())
            gravity = Gravity.CENTER
            background = metrics.circleDrawable(0xFFF8FAFC.toInt(), 0x400F172A)
            elevation = metrics.dpf(8f)
            visibility = View.GONE
        }
        overlayRoot.addView(
            vmouseMini,
            FrameLayout.LayoutParams(ballSize, ballSize).apply {
                gravity = Gravity.BOTTOM or Gravity.END
                bottomMargin = metrics.dp(16f)
                marginEnd = metrics.dp(16f)
            }
        )
        DraggableBallHelper.attach(vmouseMini, overlayRoot, metrics) {
            vmouseExpanded = true
            vmouseMini.visibility = View.GONE
            virtualMouseView.visibility = View.VISIBLE
            virtualMouseView.post { virtualMouseView.ensurePlaced() }
        }

        virtualMouseView = VirtualMouseView(context, desktopView) {
            vmouseExpanded = false
            virtualMouseView.stopScrolling()
            virtualMouseView.visibility = View.GONE
            desktopView.clearVirtualMouseOffset()
            if (vmouseEnabled) vmouseMini.visibility = View.VISIBLE
        }.apply { visibility = View.GONE }
        overlayRoot.addView(virtualMouseView)

        keyboardBar = KeyboardBarView(context, metrics) { toggleKeyboard(false) }.apply {
            visibility = View.GONE
        }
        overlayRoot.addView(
            keyboardBar,
            FrameLayout.LayoutParams(-1, -2).apply {
                gravity = Gravity.BOTTOM
                leftMargin = metrics.dp(10f)
                rightMargin = metrics.dp(10f)
                bottomMargin = metrics.dp(10f)
            }
        )

        drawerScrim = View(context).apply {
            setBackgroundColor(0x78000000)
            visibility = View.GONE
            setOnClickListener { openDrawer(false) }
        }
        overlayRoot.addView(drawerScrim, FrameLayout.LayoutParams(-1, -1))

        rightDrawer = RightDrawerView(
            context = context,
            metrics = metrics,
            initialDisplayPrefs = initialDisplayPrefs,
            onClose = { openDrawer(false) },
            onDisconnect = onDisconnect,
            onRotateScreen = onRotateScreen,
            onToggleReadOnly = {
                val next = !desktopView.readOnly
                desktopView.readOnly = next
                readonlyBadge.visibility = if (next) View.VISIBLE else View.GONE
                next
            },
            onResetZoom = { desktopView.resetZoom() },
            onSelectInputMode = { touch -> desktopView.touchMode = touch },
            onToggleVirtualMouse = {
                setVirtualMouseEnabled(!vmouseEnabled)
                vmouseEnabled
            },
            onToggleKeyboard = { toggleKeyboard(!kbdOpen) },
            onSendClipboard = onSendClipboard,
            onPullClipboard = onPullClipboard,
            onDisplayPrefsChanged = onDisplayPrefsChanged,
            onResetDeviceDisplayPrefs = onResetDeviceDisplayPrefs,
            onShortcut = { first, second -> RdpBridge.shortcut(first, second) }
        ).apply { visibility = View.GONE }

        overlayRoot.addView(
            rightDrawer,
            FrameLayout.LayoutParams(-2, -1).apply { gravity = Gravity.END }
        )
    }

    fun showSessionHud(show: Boolean) {
        overlayRoot.visibility = if (show) View.VISIBLE else View.GONE
        if (!show) {
            openDrawer(false)
            toggleKeyboard(false)
            setVirtualMouseEnabled(false)
            rightDrawer.setVirtualMouseChecked(false)
            rightDrawer.setTouchModeSelected(true)
            desktopView.touchMode = true
            desktopView.readOnly = false
            readonlyBadge.visibility = View.GONE
            rightDrawer.setReadOnlyActive(false)
            showReconnectBanner(null)
        }
    }

    fun updateStatus(
        text: String?,
        fps: Int = 0,
        decodeMs: Int = 0,
        rxBytes: Long = 0L,
        txBytes: Long = 0L,
        liveBps: Long = 0L
    ) {
        rightDrawer.updateStatus(text ?: "已断开", fps, decodeMs, rxBytes, txBytes, liveBps)
    }

    fun syncDisplayPreferences(
        prefs: DisplayPreferences,
        deviceName: String?,
        hasCustomOverrides: Boolean
    ) {
        rightDrawer.syncDisplayPreferences(prefs, deviceName, hasCustomOverrides)
    }

    fun updateActualResolution(w: Int, h: Int) {
        rightDrawer.updateActualResolution(w, h)
    }

    fun showReconnectBanner(message: String?) {
        if (message == null) {
            reconnectBanner.visibility = View.GONE
        } else {
            reconnectText.text = message
            reconnectBanner.visibility = View.VISIBLE
        }
    }

    fun openDrawer(open: Boolean) {
        if (open) {
            syncDrawerLayout(overlayRoot.width, overlayRoot.height)
            rightDrawer.showMainPanel()
        }
        drawerScrim.visibility = if (open) View.VISIBLE else View.GONE
        rightDrawer.visibility = if (open) View.VISIBLE else View.GONE
        floatingBall.visibility = if (open) View.GONE else View.VISIBLE
    }

    fun handleBackPress(): Boolean {
        if (rightDrawer.visibility == View.VISIBLE) {
            openDrawer(false)
            return true
        }
        if (kbdOpen) {
            toggleKeyboard(false)
            return true
        }
        return false
    }

    private fun syncDrawerLayout(w: Int, h: Int) {
        if (w <= 0 || h <= 0) return
        val portrait = h > w
        rightDrawer.setPortraitLayout(portrait, h)
        rightDrawer.layoutParams = if (portrait) {
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.MATCH_PARENT,
                FrameLayout.LayoutParams.WRAP_CONTENT
            ).apply { gravity = Gravity.BOTTOM }
        } else {
            FrameLayout.LayoutParams(
                FrameLayout.LayoutParams.WRAP_CONTENT,
                FrameLayout.LayoutParams.MATCH_PARENT
            ).apply { gravity = Gravity.END }
        }
    }

    private fun setVirtualMouseEnabled(enabled: Boolean) {
        vmouseEnabled = enabled
        if (!enabled) {
            vmouseExpanded = false
            virtualMouseView.stopScrolling()
            virtualMouseView.visibility = View.GONE
            desktopView.clearVirtualMouseOffset()
            vmouseMini.visibility = View.GONE
        } else {
            vmouseMini.visibility = if (vmouseExpanded) View.GONE else View.VISIBLE
        }
    }

    private fun toggleKeyboard(open: Boolean) {
        kbdOpen = open
        keyboardBar.visibility = if (open) View.VISIBLE else View.GONE
        val imm = context.getSystemService(InputMethodManager::class.java)
        if (open) {
            directImeView.requestFocus()
            directImeView.post { imm.showSoftInput(directImeView, InputMethodManager.SHOW_IMPLICIT) }
        } else {
            keyboardBar.resetModifiers()
            imm.hideSoftInputFromWindow(directImeView.windowToken, 0)
        }
    }
}
