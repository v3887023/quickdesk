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
        val bitrateKbps: Int = 0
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
                if (activeParams?.protocol == DeviceEntry.PROTO_QUICKVIEW &&
                    !quickLoginPromptShown &&
                    RdpBridge.hasFirstFrame()
                ) {
                    quickLoginPromptShown = true
                    hud.showQuickLoginBanner(true)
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
        val (w, h, scale) = desktop.beginSessionSpec()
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
        bitrateKbps: Int = 0
    ): Boolean {
        val (w, h, scale) = desktop.beginSessionSpec()
        if (!RdpBridge.startQuickView(relay, w, h, scale, bitrateKbps)) return false
        val prefs = DisplayPreferences.load(context)
        RdpBridge.setPresentFps(prefs.targetFps)
        RdpBridge.setAudioMuted(prefs.audioMuted)
        RdpBridge.setOutputSuppressed(appInBackground)
        activeParams = ActiveParams("127.0.0.1", 0, "", "", "", relay, DeviceEntry.PROTO_QUICKVIEW, bitrateKbps)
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
        hud.updateStatus("正在连接 QuickView…")
        desktop.updateConnectingText("正在连接 QuickView…")
        return true
    }

    fun stop(message: String) {
        saveActiveThumbnail()
        ui.removeCallbacks(retryRunnable)
        quickUnlockToken += 1
        quickLoginPromptShown = false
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

    fun quickUnlock(password: String, isMac: Boolean) {
        if (!inSession || password.isEmpty()) return
        quickUnlockToken += 1
        val token = quickUnlockToken
        hud.showQuickLoginBanner(false)
        Toast.makeText(context, "正在一键输入密码登录…", Toast.LENGTH_SHORT).show()

        fun runStep(delayMs: Long, block: () -> Unit) {
            ui.postDelayed({
                if (inSession && quickUnlockToken == token) {
                    block()
                }
            }, delayMs)
        }

        if (isMac) {
            runStep(0L) {
                RdpBridge.key(0x01, true)
                RdpBridge.key(0x01, false)
            }
            runStep(400L) { RdpBridge.text(password) }
            runStep(520L) {
                RdpBridge.key(0x1C, true)
                RdpBridge.key(0x1C, false)
            }
        } else {
            runStep(0L) {
                RdpBridge.key(0x39, true)
                RdpBridge.key(0x39, false)
            }
            runStep(550L) { RdpBridge.shortcut(0x1D, 0x1E) }
            runStep(620L) {
                RdpBridge.key(0x0E, true)
                RdpBridge.key(0x0E, false)
            }
            runStep(700L) { RdpBridge.text(password) }
            runStep(820L) {
                RdpBridge.key(0x1C, true)
                RdpBridge.key(0x1C, false)
            }
        }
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
