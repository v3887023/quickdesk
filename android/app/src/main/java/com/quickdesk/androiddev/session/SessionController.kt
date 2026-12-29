package com.quickdesk.androiddev.session

import android.content.ClipData
import android.content.ClipboardManager
import android.content.Context
import android.graphics.Bitmap
import android.os.Handler
import android.os.Looper
import android.view.View
import android.widget.Toast
import com.quickdesk.androiddev.RdpBridge
import com.quickdesk.androiddev.desktop.DesktopView
import com.quickdesk.androiddev.hud.SessionHudController
import java.io.FileOutputStream

/**
 * Owns active RDP session lifecycle, metadata sync, auto-reconnect (up to 3 retries),
 * and user-triggered bidirectional plain-text clipboard sync.
 */
internal class SessionController(
    private val context: Context,
    private val desktop: DesktopView,
    private val hud: SessionHudController,
    private val onSessionEnded: (message: String) -> Unit
) {
    private data class ActiveParams(
        val host: String,
        val port: Int,
        val user: String,
        val secret: String,
        val pin: String,
        val relay: String,
        val protocol: String = DeviceEntry.PROTO_RDP,
        val bitrateKbps: Int = 0,
        val savedPassword: String = "",
        val isMac: Boolean = false
    )

    private val ui = Handler(Looper.getMainLooper())
    private val retryDelaysMs = longArrayOf(600L, 1200L, 2500L)

    private var activeParams: ActiveParams? = null
    private var activeDeviceId: String? = null
    private var retryIndex = 0
    private var reconnecting = false
    private var autoSyncClipboard = true
    private var lastLocalClipboardSent: String? = null
    private var lastRemoteClipboardPulled: String? = null
    private var carriedRxBytes = 0L
    private var carriedTxBytes = 0L
    private var appInBackground = false
    private var quickLoginPromptShown = false
    private var quickUnlockToken = 0
    private var quickUnlockAttemptCount = 0
    private var quickUnlockBusy = false
    private var autoDetectDone = false
    private var autoDetectHits = 0
    private var autoDetectTicks = 0
    private var lastRemoteLockState = -1
    private var quickLoginDismissedByUser = false
    var inSession: Boolean = false
        private set

    fun setAutoSyncClipboard(enabled: Boolean) {
        autoSyncClipboard = enabled
    }

    fun onWindowFocusGained() {
        if (!inSession || reconnecting || !autoSyncClipboard) return
        val manager = context.getSystemService(ClipboardManager::class.java)
        val text = manager?.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
        if (text.isEmpty() || text == lastLocalClipboardSent || text == lastRemoteClipboardPulled) return
        if (RdpBridge.clipboardSend(text)) {
            lastLocalClipboardSent = text
        }
    }

    private val tick = object : Runnable {
        override fun run() {
            if (inSession && !reconnecting) {
                val state = RdpBridge.status()
                val perf = RdpBridge.perfStats()
                val fps = perf ushr 16
                val decodeMs = perf and 0xffff
                val rx = carriedRxBytes + RdpBridge.rxBytes()
                val tx = carriedTxBytes + RdpBridge.txBytes()
                val bps = RdpBridge.liveBytesPerSec()
                hud.updateStatus(state, fps, decodeMs, rx, tx, bps)
                desktop.updateConnectingText(state)
                desktop.syncState()
                val params = activeParams
                if (params != null &&
                    params.protocol == DeviceEntry.PROTO_QUICKVIEW &&
                    RdpBridge.hasFirstFrame()
                ) {
                    val lockState = RdpBridge.remoteLockState()
                    if (lockState != lastRemoteLockState) {
                        lastRemoteLockState = lockState
                        if (lockState == 0) {
                            quickUnlockToken += 1
                            quickUnlockBusy = false
                            autoDetectDone = true
                            hud.showQuickLoginBanner(false)
                        } else if (lockState == 1) {
                            quickLoginPromptShown = true
                            quickLoginDismissedByUser = false
                            autoDetectDone = false
                            autoDetectHits = 0
                            autoDetectTicks = 0
                            quickUnlockAttemptCount = 0
                            hud.showQuickLoginBanner(true)
                        }
                    }

                    if (!params.isMac && !autoDetectDone && !quickUnlockBusy && lockState != 0) {
                        autoDetectTicks += 1
                        if (autoDetectTicks % 3 == 0) {
                            val checkNum = autoDetectTicks / 3
                            if (checkNum > 50) {
                                autoDetectDone = true
                            } else {
                                val st = analyzeWindowsLockScreen()
                                if (lockState == -1 && st.blurredFlanks && !quickLoginPromptShown && !quickLoginDismissedByUser) {
                                    quickLoginPromptShown = true
                                    hud.showQuickLoginBanner(true)
                                }
                                if (st.hasPasswordBox) {
                                    if (params.savedPassword.isNotEmpty()) {
                                        autoDetectHits += 1
                                        if (autoDetectHits >= 2) {
                                            autoDetectDone = true
                                            quickUnlockBusy = true
                                            quickUnlockAttemptCount += 1
                                            quickUnlockToken += 1
                                            val token = quickUnlockToken
                                            submitPasswordAndVerify(
                                                token = token,
                                                password = params.savedPassword,
                                                isMac = false,
                                                statusLabel = "自动登录中…"
                                            )
                                        }
                                    } else {
                                        autoDetectDone = true
                                    }
                                } else {
                                    autoDetectHits = 0
                                }
                            }
                        }
                    }
                }
                if (autoSyncClipboard) {
                    val remoteText = RdpBridge.clipboardTake()
                    if (!remoteText.isNullOrEmpty() &&
                        remoteText != lastRemoteClipboardPulled &&
                        remoteText != lastLocalClipboardSent
                    ) {
                        lastRemoteClipboardPulled = remoteText
                        val manager = context.getSystemService(ClipboardManager::class.java)
                        manager?.setPrimaryClip(ClipData.newPlainText("QuickDesk", remoteText))
                    }
                }
                if (state != null && state.startsWith("会话已结束")) {
                    stop(state)
                } else if (state != null && state.startsWith("连接结束")) {
                    handleUnexpectedDrop(state)
                }
            }
            ui.postDelayed(this, 100L)
        }
    }

    private val retryRunnable = Runnable {
        val params = activeParams ?: return@Runnable
        if (!inSession || !reconnecting) return@Runnable
        val (w, h, scale) = desktop.beginSessionSpec(
            isQuickView = params.protocol == DeviceEntry.PROTO_QUICKVIEW
        )
        val prevRx = RdpBridge.rxBytes()
        val prevTx = RdpBridge.txBytes()
        val started = if (params.protocol == DeviceEntry.PROTO_QUICKVIEW) {
            RdpBridge.startQuickView(params.relay, w, h, scale, params.bitrateKbps)
        } else {
            RdpBridge.start(params.host, params.port, params.user, params.secret, params.pin, params.relay, w, h, scale)
        }
        if (started) {
            carriedRxBytes += prevRx
            carriedTxBytes += prevTx
            val prefs = DisplayPreferences.load(context)
            RdpBridge.setPresentFps(prefs.targetFps)
            RdpBridge.setAudioMuted(prefs.audioMuted)
            RdpBridge.setOutputSuppressed(appInBackground)
            reconnecting = false
            hud.showReconnectBanner(null)
            hud.updateStatus("正在重连…")
            desktop.updateConnectingText("正在重连…")
        } else {
            scheduleNextRetry("重连启动失败")
        }
    }

    fun start(
        host: String,
        port: Int,
        user: String,
        secret: String,
        pin: String,
        relay: String,
        deviceId: String? = null
    ): Boolean {
        val (w, h, scale) = desktop.beginSessionSpec()
        if (!RdpBridge.start(host, port, user, secret, pin, relay, w, h, scale)) return false
        val prefs = DisplayPreferences.load(context)
        RdpBridge.setPresentFps(prefs.targetFps)
        RdpBridge.setAudioMuted(prefs.audioMuted)
        RdpBridge.setOutputSuppressed(appInBackground)
        activeParams = ActiveParams(host, port, user, secret, pin, relay, DeviceEntry.PROTO_RDP, 0)
        activeDeviceId = deviceId
        retryIndex = 0
        reconnecting = false
        lastLocalClipboardSent = null
        lastRemoteClipboardPulled = null
        carriedRxBytes = 0L
        carriedTxBytes = 0L
        quickLoginPromptShown = false
        inSession = true
        desktop.sessionActive = true
        desktop.visibility = View.VISIBLE
        hud.showSessionHud(true)
        hud.updateStatus("正在连接…")
        desktop.updateConnectingText("正在连接…")
        return true
    }

    fun startQuickView(
        relay: String,
        deviceId: String? = null,
        bitrateKbps: Int = 0,
        savedPassword: String = "",
        isMac: Boolean = false
    ): Boolean {
        desktop.visibility = View.VISIBLE
        val (w, h, scale) = desktop.beginSessionSpec(isQuickView = true)
        if (!RdpBridge.startQuickView(relay, w, h, scale, bitrateKbps)) {
            desktop.visibility = View.GONE
            return false
        }
        val prefs = DisplayPreferences.load(context)
        RdpBridge.setPresentFps(prefs.targetFps)
        RdpBridge.setAudioMuted(prefs.audioMuted)
        RdpBridge.setOutputSuppressed(appInBackground)
        activeParams = ActiveParams(
            "127.0.0.1",
            0,
            "",
            "",
            "",
            relay,
            DeviceEntry.PROTO_QUICKVIEW,
            bitrateKbps,
            savedPassword,
            isMac
        )
        activeDeviceId = deviceId
        retryIndex = 0
        reconnecting = false
        lastLocalClipboardSent = null
        lastRemoteClipboardPulled = null
        carriedRxBytes = 0L
        carriedTxBytes = 0L
        quickLoginPromptShown = false
        quickUnlockAttemptCount = 0
        quickUnlockBusy = false
        autoDetectDone = false
        autoDetectHits = 0
        autoDetectTicks = 0
        lastRemoteLockState = -1
        quickLoginDismissedByUser = false
        inSession = true
        desktop.sessionActive = true
        hud.showSessionHud(true)
        hud.updateStatus("正在连接 QuickView…")
        desktop.updateConnectingText("正在连接 QuickView…")
        return true
    }

    fun stop(message: String) {
        saveActiveThumbnail()
        ui.removeCallbacks(retryRunnable)
        quickUnlockToken += 1
        quickLoginPromptShown = false
        quickUnlockAttemptCount = 0
        quickUnlockBusy = false
        autoDetectDone = false
        autoDetectHits = 0
        autoDetectTicks = 0
        lastRemoteLockState = -1
        quickLoginDismissedByUser = false
        inSession = false
        reconnecting = false
        retryIndex = 0
        activeParams = null
        activeDeviceId = null
        lastLocalClipboardSent = null
        lastRemoteClipboardPulled = null
        val totalRx = carriedRxBytes + RdpBridge.rxBytes()
        val totalTx = carriedTxBytes + RdpBridge.txBytes()
        carriedRxBytes = 0L
        carriedTxBytes = 0L
        RdpBridge.stop()
        desktop.clear()
        desktop.visibility = View.GONE
        hud.showSessionHud(false)
        val totalBytes = totalRx + totalTx
        val finalMessage = if (totalBytes > 0L) {
            "$message\n本次流量：↓${formatTrafficBytes(totalRx)} · ↑${formatTrafficBytes(totalTx)}（共 ${formatTrafficBytes(totalBytes)}）"
        } else {
            message
        }
        onSessionEnded(finalMessage)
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

    fun cancelReconnect() {
        stop("已取消重连")
    }

    fun updateSavedPassword(password: String) {
        activeParams = activeParams?.copy(savedPassword = password)
    }

    fun cancelQuickUnlock() {
        quickUnlockToken += 1
        quickUnlockBusy = false
        autoDetectDone = true
        quickLoginDismissedByUser = true
    }

    private fun analyzeWindowsLockScreen(): LockScreenState {
        val bmp = desktop.captureAnalysisFrame() ?: return LockScreenState(
            blurredFlanks = false,
            hasPasswordBox = false
        )
        return try {
            LockScreenDetector.analyzeWindowsLockScreen(bmp)
        } finally {
            bmp.recycle()
        }
    }

    private fun runUnlockStep(token: Int, delayMs: Long, block: () -> Unit) {
        ui.postDelayed({
            if (inSession && quickUnlockToken == token) {
                block()
            }
        }, delayMs)
    }

    private fun submitPasswordAndVerify(
        token: Int,
        password: String,
        isMac: Boolean,
        statusLabel: String
    ) {
        hud.showQuickLoginBanner(true, busy = true, label = statusLabel)
        if (isMac) {
            runUnlockStep(token, 0L) {
                RdpBridge.key(0x01, true)
                RdpBridge.key(0x01, false)
            }
            runUnlockStep(token, 400L) { RdpBridge.text(password) }
            runUnlockStep(token, 520L) {
                RdpBridge.key(0x1C, true)
                RdpBridge.key(0x1C, false)
            }
            runUnlockStep(token, 1200L) {
                quickUnlockBusy = false
                hud.showQuickLoginBanner(true, busy = false, label = "重试登录")
            }
        } else {
            runUnlockStep(token, 0L) { RdpBridge.shortcut(0x1D, 0x1E) }
            runUnlockStep(token, 70L) {
                RdpBridge.key(0x0E, true)
                RdpBridge.key(0x0E, false)
            }
            runUnlockStep(token, 150L) { RdpBridge.text(password) }
            runUnlockStep(token, 280L) {
                RdpBridge.key(0x1C, true)
                RdpBridge.key(0x1C, false)
            }
            runUnlockStep(token, 1600L) {
                quickUnlockBusy = false
                if (!analyzeWindowsLockScreen().hasPasswordBox) {
                    hud.showQuickLoginBanner(false)
                } else {
                    hud.showQuickLoginBanner(true, busy = false, label = "重试登录")
                }
            }
        }
    }

    fun quickUnlock(password: String, isMac: Boolean) {
        if (!inSession || password.isEmpty() || quickUnlockBusy) return
        autoDetectDone = true
        quickUnlockBusy = true
        quickUnlockToken += 1
        quickUnlockAttemptCount += 1
        val token = quickUnlockToken
        val isRetry = quickUnlockAttemptCount > 1

        if (isMac) {
            submitPasswordAndVerify(token, password, isMac = true, statusLabel = "正在登录…")
            return
        }

        if (isRetry) {
            val state = analyzeWindowsLockScreen()
            hud.showQuickLoginBanner(true, busy = true, label = "正在登录…")
            runUnlockStep(token, 0L) {
                RdpBridge.key(0x01, true)
                RdpBridge.key(0x01, false)
            }
            val inputBaseDelay = if (!state.blurredFlanks) {
                runUnlockStep(token, 120L) {
                    RdpBridge.key(0x39, true)
                    RdpBridge.key(0x39, false)
                }
                650L
            } else {
                250L
            }
            runUnlockStep(token, inputBaseDelay) { RdpBridge.shortcut(0x1D, 0x1E) }
            runUnlockStep(token, inputBaseDelay + 70L) {
                RdpBridge.key(0x0E, true)
                RdpBridge.key(0x0E, false)
            }
            runUnlockStep(token, inputBaseDelay + 150L) { RdpBridge.text(password) }
            runUnlockStep(token, inputBaseDelay + 270L) {
                RdpBridge.key(0x1C, true)
                RdpBridge.key(0x1C, false)
            }
            runUnlockStep(token, inputBaseDelay + 1550L) {
                quickUnlockBusy = false
                if (!analyzeWindowsLockScreen().hasPasswordBox) {
                    hud.showQuickLoginBanner(false)
                } else {
                    hud.showQuickLoginBanner(true, busy = false, label = "重试登录")
                }
            }
            return
        }

        val initial = analyzeWindowsLockScreen()
        if (initial.hasPasswordBox) {
            submitPasswordAndVerify(token, password, isMac = false, statusLabel = "正在登录…")
            return
        }

        hud.showQuickLoginBanner(true, busy = true, label = "等待密码框…")
        if (!initial.blurredFlanks) {
            runUnlockStep(token, 0L) {
                RdpBridge.key(0x39, true)
                RdpBridge.key(0x39, false)
            }
        }
        fun pollWait(step: Int, blurredTicks: Int) {
            runUnlockStep(token, 150L) {
                val st = analyzeWindowsLockScreen()
                if (st.hasPasswordBox) {
                    runUnlockStep(token, 150L) {
                        submitPasswordAndVerify(token, password, isMac = false, statusLabel = "正在登录…")
                    }
                    return@runUnlockStep
                }
                val nextBlurred = if (st.blurredFlanks) {
                    blurredTicks + 1
                } else {
                    if (step == 8 || step == 16) {
                        RdpBridge.key(0x39, true)
                        RdpBridge.key(0x39, false)
                    }
                    0
                }
                if (nextBlurred >= 5) {
                    submitPasswordAndVerify(token, password, isMac = false, statusLabel = "正在登录…")
                    return@runUnlockStep
                }
                if (step >= 34) {
                    quickUnlockBusy = false
                    hud.showQuickLoginBanner(true, busy = false, label = "重试登录")
                    Toast.makeText(context, "未检测到密码框，可点击重试登录", Toast.LENGTH_SHORT).show()
                } else {
                    pollWait(step + 1, nextBlurred)
                }
            }
        }
        pollWait(1, if (initial.blurredFlanks) 1 else 0)
    }

    fun sendClipboardToRemote() {
        val manager = context.getSystemService(ClipboardManager::class.java)
        val text = manager?.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString().orEmpty()
        if (text.isEmpty()) {
            Toast.makeText(context, "手机剪贴板为空", Toast.LENGTH_SHORT).show()
            return
        }
        if (RdpBridge.clipboardSend(text)) {
            Toast.makeText(context, "已发送文字到电脑剪贴板", Toast.LENGTH_SHORT).show()
        } else {
            Toast.makeText(context, "发送剪贴板失败（仅支持 1MB 内纯文本）", Toast.LENGTH_SHORT).show()
        }
    }

    fun pullClipboardFromRemote() {
        val text = RdpBridge.clipboardTake()
        if (text.isNullOrEmpty()) {
            Toast.makeText(context, "暂未收到电脑端文本剪贴板", Toast.LENGTH_SHORT).show()
            return
        }
        val manager = context.getSystemService(ClipboardManager::class.java)
        manager?.setPrimaryClip(ClipData.newPlainText("QuickDesk", text))
        Toast.makeText(context, "已拉取电脑剪贴板到手机", Toast.LENGTH_SHORT).show()
    }

    fun onStart() {
        appInBackground = false
        if (inSession) {
            RdpBridge.setOutputSuppressed(false)
        }
    }

    fun onStop() {
        appInBackground = true
        if (inSession) {
            RdpBridge.setOutputSuppressed(true)
        }
    }

    fun onResume() {
        ui.post(tick)
    }

    fun onPause() {
        ui.removeCallbacks(tick)
        if (inSession) {
            saveActiveThumbnail()
            desktop.cancelInput()
        }
    }

    private fun saveActiveThumbnail() {
        val id = activeDeviceId ?: return
        val bmp = desktop.captureThumbnail() ?: return
        val outFile = DeviceStore.thumbnailFile(context, id)
        Thread {
            try {
                FileOutputStream(outFile).use { stream ->
                    bmp.compress(Bitmap.CompressFormat.JPEG, 80, stream)
                }
            } catch (_: Exception) {
            } finally {
                bmp.recycle()
            }
        }.start()
    }

    fun onDestroy(finishing: Boolean) {
        ui.removeCallbacks(retryRunnable)
        ui.removeCallbacks(tick)
        if (finishing && inSession) {
            RdpBridge.stop()
        }
        activeParams = null
        desktop.releaseSurface()
    }

    private fun handleUnexpectedDrop(reason: String) {
        if (activeParams == null || isNonRetryableFailure(reason)) {
            stop(reason)
            return
        }
        scheduleNextRetry(reason)
    }

    private fun isNonRetryableFailure(reason: String): Boolean {
        val keywords = arrayOf(
            "未配对",
            "远端认证失败",
            "认证失败",
            "公钥",
            "证书",
            "密码",
            "不存在",
            "离线",
            "被拒绝",
            "白名单",
            "配对码"
        )
        return keywords.any { reason.contains(it) }
    }

    private fun scheduleNextRetry(reason: String) {
        if (retryIndex >= retryDelaysMs.size) {
            stop(reason)
            return
        }
        reconnecting = true
        val attempt = retryIndex + 1
        val delay = retryDelaysMs[retryIndex]
        retryIndex += 1
        hud.showReconnectBanner("连接中断，正在重连 ($attempt/${retryDelaysMs.size})…")
        ui.removeCallbacks(retryRunnable)
        ui.postDelayed(retryRunnable, delay)
    }
}
