package com.quickdesk.androiddev

import android.view.Surface

internal object RdpBridge {
    init {
        System.loadLibrary("quickrdp")
    }

    @JvmStatic
    external fun setSurface(surface: Surface?)

    @JvmStatic
    external fun start(
        host: String,
        port: Int,
        user: String,
        password: String,
        fingerprint: String,
        relayJson: String,
        width: Int,
        height: Int,
        scale: Int
    ): Boolean

    @JvmStatic
    external fun startQuickView(
        relayJson: String,
        width: Int,
        height: Int,
        scale: Int,
        bitrateKbps: Int
    ): Boolean

    @JvmStatic
    external fun setQuickViewBitrate(kbps: Int)

    @JvmStatic
    external fun sendSas()

    @JvmStatic
    external fun remoteLockState(): Int

    @JvmStatic
    external fun resize(width: Int, height: Int, scale: Int)

    @JvmStatic
    external fun claimInvite(token: String): String

    @JvmStatic
    external fun generateClientIdentity(): String

    @JvmStatic
    external fun pairRelay(
        serverJson: String,
        clientId: String,
        clientName: String,
        clientKeyB64: String,
        peerId: String,
        pairCode: String
    ): String

    @JvmStatic
    external fun queryOnline(
        serverJson: String,
        clientId: String,
        peerIdsCsv: String
    ): String

    @JvmStatic
    external fun probeFingerprint(
        host: String,
        port: Int,
        relayJson: String
    ): String

    @JvmStatic
    external fun stop()

    @JvmStatic
    external fun release()

    @JvmStatic
    external fun setAudioMuted(muted: Boolean)

    @JvmStatic
    external fun setOutputSuppressed(suppressed: Boolean)

    @JvmStatic
    external fun setPresentFps(fps: Int)

    @JvmStatic
    external fun status(): String?

    @JvmStatic
    external fun hasFirstFrame(): Boolean

    @JvmStatic
    external fun desktopSize(): Int

    @JvmStatic
    external fun perfStats(): Int

    @JvmStatic
    external fun rxBytes(): Long

    @JvmStatic
    external fun txBytes(): Long

    @JvmStatic
    external fun liveBytesPerSec(): Long

    @JvmStatic
    external fun pointerGen(): Int

    @JvmStatic
    external fun pointerData(): ByteArray?

    @JvmStatic
    external fun clipboardSend(text: String): Boolean

    @JvmStatic
    external fun clipboardTake(): String?

    @JvmStatic
    external fun pointer(x: Int, y: Int, action: Int)

    @JvmStatic
    external fun wheel(delta: Int)

    @JvmStatic
    external fun hwheel(delta: Int)

    @JvmStatic
    external fun key(scancode: Int, pressed: Boolean)

    @JvmStatic
    external fun shortcut(first: Int, second: Int)

    @JvmStatic
    external fun text(text: String)
}
