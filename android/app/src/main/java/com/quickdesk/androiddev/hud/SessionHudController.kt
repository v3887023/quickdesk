package com.quickdesk.androiddev.hud

import android.content.Context
import android.view.Gravity
import android.view.View
import android.view.inputmethod.InputMethodManager
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import com.quickdesk.androiddev.RdpBridge
import com.quickdesk.androiddev.desktop.DesktopView
import com.quickdesk.androiddev.desktop.DirectImeView
import com.quickdesk.androiddev.home.QdIcon
import com.quickdesk.androiddev.home.qdIcon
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
    onCancelReconnect: () -> Unit,
    onSetQuickViewBitrate: (kbps: Int) -> Unit,
    onSendSas: () -> Unit,
    onQuickLogin: () -> Unit,
    onDismissQuickLogin: () -> Unit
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
    private val quickLoginBanner: LinearLayout
    private val quickLoginBtn: TextView
    private val hideQuickLoginRunnable = Runnable { showQuickLoginBanner(false) }
    private val floatingBall: FrameLayout
    private val vmouseMini: FrameLayout
    private val virtualMouseView: VirtualMouseView
    private val drawerScrim: View
    private val rightDrawer: RightDrawerView
    private val keyboardBar: KeyboardBarView

    private var vmouseEnabled = false
    private var vmouseExpanded = false
    private var kbdOpen = false
    private var currentImeBottomPx = 0
    private var currentKbdBarHeightPx = 0
    private val fadeBallsRunnable = Runnable { fadeBalls(0.42f) }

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
                wakeBalls(true)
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

        quickLoginBanner = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(8f), metrics.dp(6f), metrics.dp(8f), metrics.dp(6f))
            background = metrics.pillDrawable(0xD8141820.toInt(), 0x553B82F6)
            visibility = View.GONE
        }
        quickLoginBtn = metrics.makeChipButton(context, "一键登录", true) {
            onQuickLogin()
        }
        val dismissQuickLoginBtn = metrics.makeChipButton(context, "×", false) {
            showQuickLoginBanner(false)
            onDismissQuickLogin()
        }
        quickLoginBanner.addView(quickLoginBtn)
        quickLoginBanner.addView(dismissQuickLoginBtn.withStartMargin(metrics.dp(6f)))
        overlayRoot.addView(
            quickLoginBanner,
            FrameLayout.LayoutParams(-2, -2).apply {
                gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
                bottomMargin = metrics.dp(24f)
            }
        )

        val ballSize = metrics.dp(42f)
        floatingBall = FrameLayout(context).apply {
            background = metrics.circleDrawable(0xB8141820.toInt(), 0x38FFFFFF)
            elevation = metrics.dpf(8f)
            addView(
                ImageView(context).apply {
                    setImageDrawable(qdIcon(context, QdIcon.SLIDERS, 0xFFF1F5F9.toInt()))
                },
                FrameLayout.LayoutParams(metrics.dp(20f), metrics.dp(20f)).apply {
                    gravity = Gravity.CENTER
                }
            )
        }
        overlayRoot.addView(
            floatingBall,
            FrameLayout.LayoutParams(ballSize, ballSize).apply {
                gravity = Gravity.TOP or Gravity.END
                topMargin = metrics.dp(14f)
                marginEnd = metrics.dp(14f)
            }
        )
        DraggableBallHelper.attach(
            ball = floatingBall,
            boundsView = overlayRoot,
            metrics = metrics,
            onInteractionStart = { wakeBalls(reschedule = false) },
            onInteractionEnd = { wakeBalls(reschedule = true) }
        ) { openDrawer(true) }

        vmouseMini = FrameLayout(context).apply {
            background = metrics.circleDrawable(0xCC141820.toInt(), 0x40FFFFFF)
            elevation = metrics.dpf(8f)
            visibility = View.GONE
            addView(
                ImageView(context).apply {
                    setImageDrawable(qdIcon(context, QdIcon.MOUSE, 0xFFF8FAFC.toInt()))
                },
                FrameLayout.LayoutParams(metrics.dp(20f), metrics.dp(20f)).apply {
                    gravity = Gravity.CENTER
                }
            )
        }
        overlayRoot.addView(
            vmouseMini,
            FrameLayout.LayoutParams(ballSize, ballSize).apply {
                gravity = Gravity.CENTER_VERTICAL or Gravity.END
                marginEnd = metrics.dp(14f)
            }
        )
        DraggableBallHelper.attach(
            ball = vmouseMini,
            boundsView = overlayRoot,
            metrics = metrics,
            onInteractionStart = { wakeBalls(reschedule = false) },
            onInteractionEnd = { wakeBalls(reschedule = true) }
        ) {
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
            if (vmouseEnabled) {
                vmouseMini.visibility = View.VISIBLE
                wakeBalls(true)
            }
        }.apply { visibility = View.GONE }
        overlayRoot.addView(virtualMouseView)

        keyboardBar = KeyboardBarView(
            context = context,
            metrics = metrics,
            onRequestIme = { showIme ->
                val imm = context.getSystemService(InputMethodManager::class.java)
                if (showIme) {
                    directImeView.requestFocus()
                    directImeView.post { imm.showSoftInput(directImeView, InputMethodManager.SHOW_IMPLICIT) }
                } else {
                    imm.hideSoftInputFromWindow(directImeView.windowToken, 0)
                }
            },
            onHeightChanged = { h ->
                if (currentKbdBarHeightPx != h) {
                    currentKbdBarHeightPx = h
                    syncDesktopKeyboardOverlay()
                }
            },
            onHide = { toggleKeyboard(false) }
        ).apply {
            visibility = View.GONE
        }
        overlayRoot.addView(
            keyboardBar,
            FrameLayout.LayoutParams(-1, -2).apply {
                gravity = Gravity.BOTTOM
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
            onShortcut = { first, second -> RdpBridge.shortcut(first, second) },
            onSetQuickViewBitrate = onSetQuickViewBitrate,
            onSendSas = onSendSas,
            onQuickLogin = onQuickLogin
        ).apply { visibility = View.GONE }

        overlayRoot.addView(
            rightDrawer,
            FrameLayout.LayoutParams(-2, -1).apply { gravity = Gravity.END }
        )
    }

    fun showSessionHud(show: Boolean) {
        overlayRoot.visibility = if (show) View.VISIBLE else View.GONE
        if (show) {
            wakeBalls(true)
        } else {
            overlayRoot.removeCallbacks(fadeBallsRunnable)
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
            showQuickLoginBanner(false)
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

    fun setQuickViewMode(enabled: Boolean, isMac: Boolean) {
        rightDrawer.setQuickViewMode(enabled, isMac)
    }

    fun showReconnectBanner(message: String?) {
        if (message == null) {
            reconnectBanner.visibility = View.GONE
        } else {
            reconnectText.text = message
            reconnectBanner.visibility = View.VISIBLE
        }
    }

    fun showQuickLoginBanner(
        show: Boolean,
        busy: Boolean = false,
        label: String = "一键登录"
    ) {
        overlayRoot.removeCallbacks(hideQuickLoginRunnable)
        quickLoginBanner.visibility = if (show) View.VISIBLE else View.GONE
        if (show) {
            quickLoginBtn.text = label
            quickLoginBtn.isEnabled = !busy
            quickLoginBtn.alpha = if (busy) 0.65f else 1f
            if (!busy) {
                overlayRoot.postDelayed(hideQuickLoginRunnable, 20_000L)
            }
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
        if (!open) wakeBalls(true)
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
            wakeBalls(true)
        }
    }

    fun onImeInsetChanged(imeBottomPx: Int) {
        currentImeBottomPx = imeBottomPx.coerceAtLeast(0)
        val lp = keyboardBar.layoutParams as? FrameLayout.LayoutParams
        if (lp != null) {
            val targetMargin = if (kbdOpen) currentImeBottomPx else 0
            if (lp.bottomMargin != targetMargin) {
                lp.bottomMargin = targetMargin
                keyboardBar.layoutParams = lp
            }
        }
        syncDesktopKeyboardOverlay()
    }

    private fun syncDesktopKeyboardOverlay() {
        val totalBottom = if (kbdOpen) currentImeBottomPx + currentKbdBarHeightPx else 0
        desktopView.setKeyboardOverlay(kbdOpen, totalBottom)
    }

    private fun wakeBalls(reschedule: Boolean) {
        overlayRoot.removeCallbacks(fadeBallsRunnable)
        floatingBall.animate().alpha(1f).setDuration(120L).start()
        vmouseMini.animate().alpha(1f).setDuration(120L).start()
        if (reschedule && overlayRoot.visibility == View.VISIBLE) {
            overlayRoot.postDelayed(fadeBallsRunnable, 3000L)
        }
    }

    private fun fadeBalls(targetAlpha: Float) {
        if (overlayRoot.visibility != View.VISIBLE || rightDrawer.visibility == View.VISIBLE) return
        floatingBall.animate().alpha(targetAlpha).setDuration(260L).start()
        vmouseMini.animate().alpha(targetAlpha).setDuration(260L).start()
    }

    private fun toggleKeyboard(open: Boolean) {
        kbdOpen = open
        if (open) {
            showQuickLoginBanner(false)
            keyboardBar.visibility = View.VISIBLE
            onImeInsetChanged(currentImeBottomPx)
            keyboardBar.openInMode(KeyboardBarView.Mode.IME)
            syncDesktopKeyboardOverlay()
        } else {
            keyboardBar.resetModifiers()
            keyboardBar.visibility = View.GONE
            currentKbdBarHeightPx = 0
            val imm = context.getSystemService(InputMethodManager::class.java)
            imm.hideSoftInputFromWindow(directImeView.windowToken, 0)
            onImeInsetChanged(currentImeBottomPx)
            syncDesktopKeyboardOverlay()
        }
    }
}
