package com.quickdesk.androiddev

import android.content.Intent
import android.content.pm.ActivityInfo
import android.content.res.Configuration
import android.graphics.Color
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.view.KeyEvent
import android.view.View
import android.view.WindowInsets
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.activity.OnBackPressedCallback
import androidx.appcompat.app.AppCompatActivity
import androidx.core.view.ViewCompat
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.quickdesk.androiddev.desktop.DesktopView
import com.quickdesk.androiddev.desktop.DirectImeView
import com.quickdesk.androiddev.home.HomeDialogs
import com.quickdesk.androiddev.home.HomeScreenView
import com.quickdesk.androiddev.home.QdTheme
import com.quickdesk.androiddev.hud.SessionHudController
import com.quickdesk.androiddev.hud.UiMetrics
import com.quickdesk.androiddev.session.DeviceEntry
import com.quickdesk.androiddev.session.DeviceStore
import com.quickdesk.androiddev.session.DisplayPreferences
import com.quickdesk.androiddev.session.RelaySettings
import com.quickdesk.androiddev.session.RelaySettingsStore
import com.quickdesk.androiddev.session.SessionController
import com.quickdesk.androiddev.session.SessionKeepAliveService
import com.quickdesk.androiddev.update.AppUpdater
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.io.IOException
import java.nio.charset.StandardCharsets

class MainActivity : AppCompatActivity() {
    companion object {
        private const val IMPORT_PROFILE = 301
    }

    private val ui = Handler(Looper.getMainLooper())
    private lateinit var root: FrameLayout
    private lateinit var homeView: HomeScreenView
    private lateinit var desktop: DesktopView
    private lateinit var hud: SessionHudController
    private lateinit var session: SessionController
    private lateinit var metrics: UiMetrics

    private var currentTheme: QdTheme = QdTheme.Light
    private var relaySettings: RelaySettings = RelaySettings()
    private var devices: List<DeviceEntry> = emptyList()
    private var onlineStates: Map<String, Boolean> = emptyMap()
    private var activeDevice: DeviceEntry? = null
    private var lastAttemptedDevice: DeviceEntry? = null
    private var claimingInvite = false
    private var probingFingerprint = false

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_ALWAYS
            }
        } else if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.P) {
            window.attributes = window.attributes.apply {
                layoutInDisplayCutoutMode = WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            }
        }
        WindowCompat.setDecorFitsSystemWindows(window, false)
        metrics = UiMetrics(this)
        val initialPrefs = DisplayPreferences.load(this)
        currentTheme = QdTheme.resolve(this, initialPrefs.themeMode)
        applyOrientationPreference(initialPrefs.orientationMode, inSession = false)

        root = FrameLayout(this).apply { setBackgroundColor(currentTheme.bgCanvas) }
        setContentView(root)

        desktop = DesktopView(this).apply { visibility = View.GONE }
        root.addView(desktop, FrameLayout.LayoutParams(-1, -1))

        hud = SessionHudController(
            context = this,
            hostContainer = root,
            desktopView = desktop,
            initialDisplayPrefs = initialPrefs,
            onRotateScreen = { toggleOrientation() },
            onDisconnect = { session.stop("已断开") },
            onSendClipboard = { session.sendClipboardToRemote() },
            onPullClipboard = { session.pullClipboardFromRemote() },
            onDisplayPrefsChanged = { next ->
                val currentGlobal = DisplayPreferences.load(this)
                val updatedGlobal = currentGlobal.copy(
                    targetFps = next.targetFps,
                    audioMuted = next.audioMuted,
                    autoSyncClipboard = next.autoSyncClipboard
                )
                session.setAutoSyncClipboard(next.autoSyncClipboard)
                val active = activeDevice
                val prevEffective = active?.resolveDisplayPrefs(currentGlobal) ?: currentGlobal
                val displayChanged = next.resolutionPreset != prevEffective.resolutionPreset ||
                    next.dpiScale != prevEffective.dpiScale ||
                    next.orientationMode != prevEffective.orientationMode
                if (active != null && (displayChanged || active.hasCustomDisplayPrefs())) {
                    updatedGlobal.save(this)
                    devices = DeviceStore.updateDisplayOverrides(
                        this,
                        active.id,
                        next.resolutionPreset,
                        next.dpiScale,
                        next.orientationMode
                    )
                    val refreshed = devices.firstOrNull { it.id == active.id } ?: active
                    activeDevice = refreshed
                    hud.syncDisplayPreferences(next, refreshed.name, refreshed.hasCustomDisplayPrefs())
                } else if (active != null) {
                    updatedGlobal.save(this)
                    hud.syncDisplayPreferences(next, active.name, false)
                } else {
                    next.save(this)
                }
                desktop.applyDisplayPreferences(next)
                RdpBridge.setPresentFps(next.targetFps)
                RdpBridge.setAudioMuted(next.audioMuted)
                applyOrientationPreference(next.orientationMode, inSession = session.inSession)
                homeView.updateDisplayPreferences(if (active != null) updatedGlobal else next)
            },
            onResetDeviceDisplayPrefs = {
                val active = activeDevice
                val globalPrefs = DisplayPreferences.load(this)
                if (active != null) {
                    devices = DeviceStore.resetDisplayOverrides(this, active.id)
                    activeDevice = devices.firstOrNull { it.id == active.id } ?: active
                    hud.syncDisplayPreferences(globalPrefs, active.name, false)
                } else {
                    hud.syncDisplayPreferences(globalPrefs, null, false)
                }
                desktop.applyDisplayPreferences(globalPrefs)
                applyOrientationPreference(globalPrefs.orientationMode, inSession = session.inSession)
            },
            onCancelReconnect = { session.cancelReconnect() },
            onSetQuickViewBitrate = { kbps -> RdpBridge.setQuickViewBitrate(kbps) },
            onSendSas = { RdpBridge.sendSas() },
            onQuickLogin = { handleQuickLogin() },
            onDismissQuickLogin = { session.cancelQuickUnlock() }
        )
        desktop.onDesktopSizeChanged = { w, h -> hud.updateActualResolution(w, h) }

        session = SessionController(this, desktop, hud) { message ->
            activeDevice = null
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            SessionKeepAliveService.stop(this)
            val globalPrefs = DisplayPreferences.load(this)
            applyOrientationPreference(globalPrefs.orientationMode, inSession = false)
            hud.syncDisplayPreferences(globalPrefs, null, false)
            hud.onImeInsetChanged(0)
            homeView.visibility = View.VISIBLE
            homeView.syncLayoutForConfig()
            ViewCompat.requestApplyInsets(root)
            root.post { dispatchHomeInsets(null) }
            setImmersiveSystemBars(false)
            devices = runCatching { DeviceStore.loadAll(this) }.getOrDefault(devices)
            homeView.updateDevices(devices, onlineStates)
            val isAuthPairError = message.contains("未配对") || message.contains("远端认证失败")
            if (isAuthPairError) {
                lastAttemptedDevice?.peerSummary?.takeIf { it.isNotBlank() }?.let {
                    homeView.prefillPairPeerId(it)
                }
                homeView.setStatus("远端提示未配对或信任已失效，请检查电脑端「信任设备」或在中继配对页重新配对", isError = true)
            } else {
                val isErr = message.contains("失败") || message.contains("错误") || message.contains("无法")
                homeView.setStatus(if (message == "已断开") null else message, isError = isErr)
            }
            refreshOnlineStates()
        }

        homeView = HomeScreenView(
            context = this,
            initialTheme = currentTheme,
            onConnect = { entry -> connectWithChecks(entry) },
            onRefreshOnline = { refreshOnlineStates() },
            onPairRelay = { tokenOrId, code, alias, user, pass, protocol ->
                pairRelayDevice(tokenOrId, code, alias, user, pass, protocol)
            },
            onSwitchDeviceProtocol = { entry, nextProto ->
                devices = DeviceStore.updateProtocol(this, entry.id, nextProto)
                homeView.updateDevices(devices, onlineStates)
                val label = if (nextProto == DeviceEntry.PROTO_QUICKVIEW) "QuickView" else "RDP 桌面"
                homeView.setStatus("已将「${entry.name}」切换为 $label 模式")
            },
            onImportJson = { chooseTestProfile() },
            onClaimInviteToken = { raw -> claimInviteFromInput(raw) },
            onAddDirectDevice = { entry, connectNow ->
                devices = DeviceStore.upsert(this, entry)
                homeView.updateDevices(devices, onlineStates)
                homeView.setStatus("已添加设备：${entry.name}")
                homeView.switchTab(0)
                if (connectNow) {
                    connectWithChecks(entry)
                }
            },
            onUpdateDeviceCredentials = { entry, name, user, pass ->
                runCatching { DeviceStore.updateCredentials(this, entry.id, name, user, pass) }
                    .onSuccess { updated ->
                        devices = updated
                        homeView.updateDevices(devices, onlineStates)
                        homeView.setStatus("已更新设备信息：$name")
                    }
                    .onFailure { err ->
                        homeView.setStatus(err.message ?: "更新失败", isError = true)
                    }
            },
            onClearDeviceFingerprint = { entry ->
                devices = DeviceStore.clearFingerprint(this, entry.id)
                homeView.updateDevices(devices, onlineStates)
                homeView.setStatus("已清除「${entry.name}」的证书指纹，下次连接时将重新核对")
            },
            onDeleteDevice = { entry ->
                devices = DeviceStore.delete(this, entry.id)
                homeView.updateDevices(devices, onlineStates)
                homeView.setStatus("已移除设备：${entry.name}")
            },
            onSaveRelaySettings = { next ->
                RelaySettingsStore.save(this, next)
                relaySettings = next
                homeView.updateRelaySettings(next)
                homeView.setStatus("已保存中继服务器配置")
                refreshOnlineStates()
            },
            onSaveDisplayPrefs = { prefs ->
                prefs.save(this)
                if (!session.inSession) {
                    desktop.applyDisplayPreferences(prefs)
                    hud.syncDisplayPreferences(prefs, null, false)
                    applyOrientationPreference(prefs.orientationMode, inSession = false)
                }
                RdpBridge.setPresentFps(prefs.targetFps)
                RdpBridge.setAudioMuted(prefs.audioMuted)
                session.setAutoSyncClipboard(prefs.autoSyncClipboard)
                val resolved = QdTheme.resolve(this, prefs.themeMode)
                if (resolved != currentTheme) {
                    currentTheme = resolved
                    root.setBackgroundColor(currentTheme.bgCanvas)
                    homeView.applyTheme(currentTheme)
                    setImmersiveSystemBars(session.inSession)
                }
                homeView.updateDisplayPreferences(prefs)
            },
            onCheckUpdate = { checkForAppUpdate(manual = true) }
        )
        root.addView(homeView, FrameLayout.LayoutParams(-1, -1))
        ViewCompat.setOnApplyWindowInsetsListener(root) { _, insets ->
            dispatchHomeInsets(insets)
            insets
        }
        root.post { dispatchHomeInsets(null) }
        setImmersiveSystemBars(false)

        devices = runCatching { DeviceStore.loadAll(this) }.getOrDefault(emptyList())
        relaySettings = runCatching { RelaySettingsStore.load(this) }.getOrDefault(RelaySettings())
        homeView.updateDevices(devices, onlineStates)
        homeView.updateRelaySettings(relaySettings)
        homeView.updateDisplayPreferences(initialPrefs)
        session.setAutoSyncClipboard(initialPrefs.autoSyncClipboard)
        homeView.setStatus(null)

        onBackPressedDispatcher.addCallback(this, object : OnBackPressedCallback(true) {
            override fun handleOnBackPressed() {
                if (session.inSession) {
                    if (!hud.handleBackPress()) {
                        session.stop("已断开")
                    }
                } else if (homeView.currentTab() != 0) {
                    homeView.switchTab(0)
                } else {
                    moveTaskToBack(true)
                }
            }
        })

        openInvitation(intent)
        refreshOnlineStates()
        root.postDelayed({ checkForAppUpdate(manual = false) }, 2000L)
    }

    private fun checkForAppUpdate(manual: Boolean) {
        if (manual) {
            homeView.updateVersionStatus("正在检查…", hasUpdate = false)
            homeView.setStatus("正在检查新版本…")
        }
        Thread {
            runCatching { AppUpdater.checkLatestRelease() }
                .onSuccess { info ->
                    runOnUiThread {
                        if (info.hasUpdate) {
                            homeView.updateVersionStatus("发现新版本 v${info.latestVersion}", hasUpdate = true)
                            if (manual) {
                                homeView.setStatus(null)
                                showAppUpdateDialog(info)
                            } else {
                                homeView.setStatus("发现新版本 v${info.latestVersion}，可在「设置 → 版本与更新」下载安装")
                            }
                        } else {
                            homeView.updateVersionStatus("已是最新版本 (v${info.currentVersion})", hasUpdate = false)
                            if (manual) {
                                homeView.setStatus("当前已是最新版本 v${info.currentVersion}")
                            }
                        }
                    }
                }
                .onFailure { err ->
                    runOnUiThread {
                        if (manual) {
                            val msg = err.message ?: "网络异常"
                            homeView.updateVersionStatus("检查失败", hasUpdate = false)
                            homeView.setStatus("检查更新失败：$msg", isError = true)
                        }
                    }
                }
        }.start()
    }

    private fun showAppUpdateDialog(info: com.quickdesk.androiddev.update.UpdateInfo) {
        HomeDialogs.showUpdateDialog(
            context = this,
            metrics = UiMetrics(this),
            theme = currentTheme,
            info = info
        ) { onProgress, onDone ->
            Thread {
                runCatching { AppUpdater.downloadApk(this, info, onProgress) }
                    .onSuccess { apkFile ->
                        runOnUiThread {
                            val launched = runCatching { AppUpdater.installApk(this, apkFile) }
                                .getOrElse { err ->
                                    onDone("调起安装器失败：${err.message ?: "未知错误"}")
                                    return@runOnUiThread
                                }
                            if (launched) {
                                onDone(null)
                            } else {
                                onDone("请先允许「安装未知应用」权限，然后点击重试安装")
                            }
                        }
                    }
                    .onFailure { err ->
                        runOnUiThread {
                            onDone("下载失败：${err.message ?: "网络异常"}")
                        }
                    }
            }.start()
        }
    }

    private fun refreshOnlineStates() {
        val relayPeers = devices
            .filter { it.mode == DeviceEntry.MODE_RELAY && it.peerSummary.isNotBlank() }
            .map { it.peerSummary }
            .distinct()
        if (relayPeers.isEmpty() || !relaySettings.isServerConfigured()) {
            homeView.setRefreshing(false)
            return
        }
        val settingsSnap = relaySettings
        homeView.setRefreshing(true)
        Thread({
            val result = runCatching {
                val json = RdpBridge.queryOnline(
                    settingsSnap.serverJson(),
                    settingsSnap.clientId,
                    relayPeers.joinToString(",")
                )
                val obj = JSONObject(json)
                buildMap {
                    val keys = obj.keys()
                    while (keys.hasNext()) {
                        val k = keys.next()
                        put(k, obj.optBoolean(k, false))
                    }
                }
            }
            ui.post {
                if (isDestroyed) return@post
                homeView.setRefreshing(false)
                result.onSuccess { map ->
                    onlineStates = map
                    homeView.updateDevices(devices, onlineStates)
                }
            }
        }, "quickdesk-online").start()
    }

    private fun pairRelayDevice(
        tokenOrId: String,
        code: String,
        alias: String,
        username: String,
        password: String,
        protocol: String
    ) {
        if (!relaySettings.isServerConfigured()) {
            homeView.setStatus("请先在「设置」中配置中继服务器与 Key", isError = true)
            homeView.switchTab(2)
            return
        }
        val (peerId, pairCode) = try {
            DeviceStore.parsePairInput(tokenOrId, code)
        } catch (e: Exception) {
            homeView.setStatus(e.message ?: "配对参数格式错误", isError = true)
            return
        }
        val settingsSnap = relaySettings
        homeView.setPairingBusy(true)
        homeView.setStatus("正在通过中继配对设备 $peerId…")
        Thread({
            val result = runCatching {
                val json = RdpBridge.pairRelay(
                    settingsSnap.serverJson(),
                    settingsSnap.clientId,
                    settingsSnap.clientName,
                    settingsSnap.clientKey,
                    peerId,
                    pairCode
                )
                val resObj = JSONObject(json)
                val resolvedName = alias.trim().ifEmpty {
                    resObj.optString("hostname", "").trim().ifEmpty { peerId }
                }
                val platform = resObj.optString("platform", "windows")
                val entry = DeviceStore.createPairedRelayEntry(
                    name = resolvedName,
                    peerId = resObj.getString("peer_id"),
                    peerKey = resObj.getString("peer_key"),
                    settings = settingsSnap,
                    username = username,
                    password = password,
                    platform = platform,
                    protocol = protocol
                )
                val updated = DeviceStore.upsert(applicationContext, entry)
                entry to updated
            }
            ui.post {
                if (isDestroyed) return@post
                homeView.setPairingBusy(false)
                result.onSuccess { (entry, updated) ->
                    devices = updated
                    onlineStates = onlineStates + (entry.peerSummary to true)
                    homeView.clearPairInputs()
                    homeView.updateDevices(devices, onlineStates)
                    homeView.setStatus("配对成功：${entry.name}")
                    homeView.switchTab(0)
                }.onFailure { err ->
                    homeView.setStatus("配对失败：${err.message}", isError = true)
                }
            }
        }, "quickdesk-pair").start()
    }

    private fun connectWithChecks(entry: DeviceEntry) {
        if (claimingInvite || probingFingerprint) return
        if (entry.isQuickView()) {
            startDeviceSession(entry)
            return
        }
        if (entry.username.isBlank()) {
            HomeDialogs.showEditCredentialsDialog(this, metrics, currentTheme, entry) { name, user, pass ->
                runCatching { DeviceStore.updateCredentials(this, entry.id, name, user, pass) }
                    .onSuccess { updated ->
                        devices = updated
                        homeView.updateDevices(devices, onlineStates)
                        updated.firstOrNull { it.id == entry.id }?.let { connectWithChecks(it) }
                    }
                    .onFailure { err ->
                        homeView.setStatus(err.message ?: "请填写 Windows 用户名", isError = true)
                    }
            }
            return
        }
        if (entry.fingerprint.isBlank()) {
            probingFingerprint = true
            homeView.setStatus("正在核对「${entry.name}」证书指纹…")
            Thread({
                val result = runCatching {
                    RdpBridge.probeFingerprint(entry.host, entry.port, entry.relayJson)
                }
                ui.post {
                    probingFingerprint = false
                    if (isDestroyed) return@post
                    result.onSuccess { fp ->
                        homeView.setStatus(null)
                        HomeDialogs.showFingerprintVerifyDialog(this, metrics, currentTheme, entry.name, fp) {
                            devices = DeviceStore.updateFingerprint(this, entry.id, fp)
                            homeView.updateDevices(devices, onlineStates)
                            devices.firstOrNull { it.id == entry.id }?.let { startDeviceSession(it) }
                        }
                    }.onFailure { err ->
                        homeView.setStatus("无法获取设备证书：${err.message}", isError = true)
                    }
                }
            }, "quickdesk-probe").start()
            return
        }
        startDeviceSession(entry)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        setIntent(intent)
        openInvitation(intent)
    }

    private fun openInvitation(intent: Intent?) {
        if (claimingInvite || session.inSession) return
        val uri = intent?.data
        val invitationLink = uri != null &&
            Intent.ACTION_VIEW == intent.action &&
            "quickdesk-invite" == uri.scheme &&
            "enroll" == uri.host
        val hasDevices = runCatching { DeviceStore.loadAll(this).isNotEmpty() }.getOrDefault(false)
        if (hasDevices && !invitationLink) {
            return
        }
        val token = if (invitationLink) uri?.lastPathSegment else packagedInvitation()
        if (token == null) return
        claimInviteFromInput(token)
    }

    private fun claimInviteFromInput(rawInput: String) {
        if (claimingInvite) return
        val token = DeviceStore.extractInviteToken(rawInput)
        if (token == null) {
            homeView.setStatus("邀请链接或口令格式不正确", isError = true)
            return
        }
        claimingInvite = true
        homeView.setStatus("正在领取设备配置…")
        Thread({
            val result = runCatching {
                val json = RdpBridge.claimInvite(token)
                val entry = DeviceStore.parseRelayProfileJson(json)
                val updated = DeviceStore.upsert(applicationContext, entry)
                entry to updated
            }
            ui.post {
                claimingInvite = false
                if (isDestroyed) return@post
                result.onSuccess { (entry, updated) ->
                    devices = updated
                    homeView.updateDevices(devices, onlineStates)
                    homeView.setStatus("已添加设备：${entry.name}")
                    homeView.switchTab(0)
                    refreshOnlineStates()
                }.onFailure { err ->
                    homeView.setStatus("邀请未领取：${err.message}", isError = true)
                }
            }
        }, "quickdesk-invite").start()
    }

    private fun packagedInvitation(): String? {
        return try {
            assets.open("quickdesk-invite.txt").use { stream ->
                val bytes = ByteArray(4097)
                var length = 0
                while (length < bytes.size) {
                    val count = stream.read(bytes, length, bytes.size - length)
                    if (count < 0) return String(bytes, 0, length, StandardCharsets.US_ASCII).trim()
                    length += count
                }
                null
            }
        } catch (_: IOException) {
            null
        }
    }

    private fun startDeviceSession(entry: DeviceEntry) {
        if (claimingInvite || probingFingerprint) return
        lastAttemptedDevice = entry
        val globalPrefs = DisplayPreferences.load(this)
        val effective = entry.resolveDisplayPrefs(globalPrefs)
        desktop.applyDisplayPreferences(effective)
        hud.syncDisplayPreferences(effective, entry.name, entry.hasCustomDisplayPrefs())
        hud.setQuickViewMode(entry.isQuickView(), entry.os != DeviceEntry.OS_WINDOWS)
        applyOrientationPreference(effective.orientationMode, inSession = true)
        val started = if (entry.isQuickView()) {
            session.startQuickView(
                entry.relayJson,
                entry.id,
                0,
                entry.password,
                entry.os != DeviceEntry.OS_WINDOWS
            )
        } else {
            session.start(entry.host, entry.port, entry.username, entry.password, entry.fingerprint, entry.relayJson, entry.id)
        }
        if (!started) {
            applyOrientationPreference(globalPrefs.orientationMode, inSession = false)
            hud.syncDisplayPreferences(globalPrefs, null, false)
            homeView.setStatus("启动连接失败，请检查设备参数", isError = true)
            return
        }
        activeDevice = entry
        window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        SessionKeepAliveService.start(this, entry.name)
        val updated = runCatching { DeviceStore.markConnected(this, entry.id) }.getOrNull()
        if (updated != null) {
            devices = updated
            homeView.updateDevices(devices, onlineStates)
        }
        homeView.visibility = View.GONE
        setImmersiveSystemBars(true)
    }

    private fun handleQuickLogin() {
        val dev = activeDevice ?: return
        val isMac = dev.os != DeviceEntry.OS_WINDOWS
        if (dev.password.isNotEmpty()) {
            session.quickUnlock(dev.password, isMac)
            return
        }
        HomeDialogs.showQuickUnlockPasswordDialog(this, metrics, currentTheme, dev.name, isMac) { password, remember ->
            if (remember) {
                devices = DeviceStore.updateCredentials(this, dev.id, dev.name, dev.username, password)
                activeDevice = devices.firstOrNull { it.id == dev.id } ?: dev.copy(password = password)
                homeView.updateDevices(devices, onlineStates)
            }
            session.updateSavedPassword(password)
            session.quickUnlock(password, isMac)
        }
    }

    @Suppress("DEPRECATION")
    private fun chooseTestProfile() {
        val select = Intent(Intent.ACTION_OPEN_DOCUMENT)
            .addCategory(Intent.CATEGORY_OPENABLE)
            .setType("application/json")
        startActivityForResult(select, IMPORT_PROFILE)
    }

    @Deprecated("Uses startActivityForResult for lightweight file open")
    override fun onActivityResult(requestCode: Int, resultCode: Int, data: Intent?) {
        super.onActivityResult(requestCode, resultCode, data)
        val uri = data?.data
        if (requestCode != IMPORT_PROFILE || resultCode != RESULT_OK || uri == null) return
        try {
            contentResolver.openInputStream(uri)?.use { stream ->
                val bytes = ByteArrayOutputStream()
                val buffer = ByteArray(4096)
                while (true) {
                    val count = stream.read(buffer)
                    if (count == -1) break
                    require(bytes.size() + count <= 16384) { "配置过大" }
                    bytes.write(buffer, 0, count)
                }
                val json = String(bytes.toByteArray(), StandardCharsets.UTF_8)
                val entry = DeviceStore.parseRelayProfileJson(json)
                val updated = DeviceStore.upsert(this, entry)
                devices = updated
                homeView.updateDevices(devices, onlineStates)
                relaySettings = runCatching { RelaySettingsStore.load(this) }.getOrDefault(relaySettings)
                homeView.updateRelaySettings(relaySettings)
                homeView.setStatus("已导入设备：${entry.name}")
                homeView.switchTab(0)
                refreshOnlineStates()
            } ?: throw IllegalArgumentException("无法读取配置")
        } catch (e: Exception) {
            homeView.setStatus("导入配置失败：${e.message ?: "格式错误"}", isError = true)
        }
    }

    private fun applyOrientationPreference(mode: String, inSession: Boolean = false) {
        requestedOrientation = when (mode) {
            DisplayPreferences.ORIENT_LANDSCAPE -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            DisplayPreferences.ORIENT_PORTRAIT -> ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
            else -> if (inSession) ActivityInfo.SCREEN_ORIENTATION_SENSOR else ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        }
    }

    private fun toggleOrientation() {
        val isLandscape = resources.configuration.orientation == Configuration.ORIENTATION_LANDSCAPE
        requestedOrientation = if (isLandscape) {
            ActivityInfo.SCREEN_ORIENTATION_SENSOR_PORTRAIT
        } else {
            ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
        }
    }

    @Suppress("DEPRECATION")
    private fun setImmersiveSystemBars(immersive: Boolean) {
        WindowCompat.setDecorFitsSystemWindows(window, false)
        val controller = WindowInsetsControllerCompat(window, root)
        if (immersive) {
            window.statusBarColor = 0xFF0B0D10.toInt()
            window.navigationBarColor = 0xFF0B0D10.toInt()
            controller.isAppearanceLightStatusBars = false
            controller.isAppearanceLightNavigationBars = false
            controller.hide(WindowInsetsCompat.Type.systemBars())
            controller.systemBarsBehavior = WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
        } else {
            window.statusBarColor = Color.TRANSPARENT
            window.navigationBarColor = Color.TRANSPARENT
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
                window.isNavigationBarContrastEnforced = false
            }
            controller.isAppearanceLightStatusBars = !currentTheme.isDark
            controller.isAppearanceLightNavigationBars = !currentTheme.isDark
            controller.show(WindowInsetsCompat.Type.systemBars())
        }
        ViewCompat.requestApplyInsets(root)
    }

    @Suppress("DEPRECATION")
    private fun dispatchHomeInsets(rawInsets: WindowInsetsCompat?) {
        val insets = rawInsets ?: if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            WindowInsetsCompat.toWindowInsetsCompat(windowManager.currentWindowMetrics.windowInsets, root)
        } else {
            ViewCompat.getRootWindowInsets(window.decorView)
        } ?: return

        val sys = insets.getInsets(WindowInsetsCompat.Type.systemBars())
        val cutoutType = insets.getInsetsIgnoringVisibility(WindowInsetsCompat.Type.displayCutout())
        val imeBottom = insets.getInsets(WindowInsetsCompat.Type.ime()).bottom

        val dc1 = insets.displayCutout
        val dc2 = window.decorView.rootWindowInsets?.displayCutout
        val dc3 = if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
            windowManager.currentWindowMetrics.windowInsets.displayCutout
        } else {
            null
        }
        val dc4 = if (dc1 == null && dc2 == null && dc3 == null && Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.R) {
                display?.cutout
            } else {
                windowManager.defaultDisplay?.cutout
            }
        } else {
            null
        }

        val safeLeft = maxOf(
            sys.left,
            cutoutType.left,
            dc1?.safeInsetLeft ?: 0,
            dc2?.safeInsetLeft ?: 0,
            dc3?.safeInsetLeft ?: 0,
            dc4?.safeInsetLeft ?: 0
        )
        val safeTop = maxOf(
            sys.top,
            cutoutType.top,
            dc1?.safeInsetTop ?: 0,
            dc2?.safeInsetTop ?: 0,
            dc3?.safeInsetTop ?: 0,
            dc4?.safeInsetTop ?: 0
        )
        val safeRight = maxOf(
            sys.right,
            cutoutType.right,
            dc1?.safeInsetRight ?: 0,
            dc2?.safeInsetRight ?: 0,
            dc3?.safeInsetRight ?: 0,
            dc4?.safeInsetRight ?: 0
        )
        val safeBottom = maxOf(
            sys.bottom,
            cutoutType.bottom,
            dc1?.safeInsetBottom ?: 0,
            dc2?.safeInsetBottom ?: 0,
            dc3?.safeInsetBottom ?: 0,
            dc4?.safeInsetBottom ?: 0
        )

        if (session.inSession) {
            homeView.setPadding(0, 0, 0, 0)
            hud.onImeInsetChanged(imeBottom)
        } else {
            hud.onImeInsetChanged(0)
            homeView.setPadding(0, 0, 0, 0)
            homeView.applySystemInsets(safeLeft, safeTop, safeRight, safeBottom, imeBottom)
        }
    }

    override fun onConfigurationChanged(newConfig: Configuration) {
        super.onConfigurationChanged(newConfig)
        homeView.syncLayoutForConfig()
        if (session.inSession) {
            desktop.post { desktop.checkDisplaySpec() }
        } else {
            setImmersiveSystemBars(false)
            root.post { dispatchHomeInsets(null) }
        }
    }

    override fun dispatchKeyEvent(event: KeyEvent): Boolean {
        if (session.inSession) {
            val imeHasFocus = currentFocus is DirectImeView
            if (desktop.handleHardwareKeyEvent(event, imeHasFocus)) {
                return true
            }
        }
        return super.dispatchKeyEvent(event)
    }

    override fun onStart() {
        super.onStart()
        session.onStart()
    }

    override fun onResume() {
        super.onResume()
        session.onResume()
    }

    override fun onPause() {
        session.onPause()
        super.onPause()
    }

    override fun onStop() {
        session.onStop()
        super.onStop()
    }

    override fun onWindowFocusChanged(hasFocus: Boolean) {
        super.onWindowFocusChanged(hasFocus)
        if (hasFocus) {
            session.onWindowFocusGained()
        }
    }

    override fun onDestroy() {
        if (isFinishing) {
            window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
            SessionKeepAliveService.stop(this)
        }
        session.onDestroy(isFinishing)
        super.onDestroy()
    }
}
