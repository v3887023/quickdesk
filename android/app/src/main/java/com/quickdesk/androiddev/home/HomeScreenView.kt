package com.quickdesk.androiddev.home

import android.content.ClipboardManager
import android.content.Context
import android.content.res.Configuration
import android.graphics.BitmapFactory
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.InputType
import android.text.TextUtils
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import com.quickdesk.androiddev.BuildConfig
import com.quickdesk.androiddev.R
import com.quickdesk.androiddev.hud.UiMetrics
import com.quickdesk.androiddev.session.DeviceEntry
import com.quickdesk.androiddev.session.DeviceStore
import com.quickdesk.androiddev.session.DisplayPreferences
import com.quickdesk.androiddev.session.RelaySettings
import kotlin.math.abs

/**
 * QuickDesk Android Home Screen styled to match QuickDesk Desktop
 * (`ui/src/styles/{base,controls,devices,forms,shell}.css`).
 */
internal class HomeScreenView(
    context: Context,
    initialTheme: QdTheme,
    private val onConnect: (DeviceEntry) -> Unit,
    private val onRefreshOnline: () -> Unit,
    private val onPairRelay: (
        tokenOrId: String,
        code: String,
        alias: String,
        username: String,
        password: String,
        protocol: String
    ) -> Unit,
    private val onSwitchDeviceProtocol: (DeviceEntry, String) -> Unit,
    private val onImportJson: () -> Unit,
    private val onClaimInviteToken: (rawInput: String) -> Unit,
    private val onAddDirectDevice: (entry: DeviceEntry, connectNow: Boolean) -> Unit,
    private val onUpdateDeviceCredentials: (entry: DeviceEntry, name: String, user: String, pass: String) -> Unit,
    private val onClearDeviceFingerprint: (entry: DeviceEntry) -> Unit,
    private val onDeleteDevice: (entry: DeviceEntry) -> Unit,
    private val onSaveRelaySettings: (RelaySettings) -> Unit,
    private val onSaveDisplayPrefs: (DisplayPreferences) -> Unit,
    private val onCheckUpdate: () -> Unit
) : LinearLayout(context) {

    private val metrics = UiMetrics(context)
    private var theme: QdTheme = initialTheme
    private var activeTab = 0
    private var currentDevices: List<DeviceEntry> = emptyList()
    private var onlineMap: Map<String, Boolean> = emptyMap()
    private var relaySettings: RelaySettings = RelaySettings()
    private var displayPrefs: DisplayPreferences = DisplayPreferences.load(context)
    private var pairProtocol: String = DeviceEntry.PROTO_QUICKVIEW
    private var lastStatusMessage: String? = null
    private var lastStatusIsError: Boolean = false
    private var lastVersionStatus: String? = null
    private var lastVersionHasUpdate: Boolean = false
    private var lastLayoutKey: Triple<Boolean, Boolean, Int> = layoutKey()
    private var insetLeft = 0
    private var insetTop = 0
    private var insetRight = 0
    private var insetBottom = 0
    private var insetImeBottom = 0

    private val tabContainers = mutableListOf<ScrollView>()
    private val navPills = mutableListOf<FrameLayout>()
    private val navIcons = mutableListOf<ImageView>()
    private val navLabels = mutableListOf<TextView>()
    private var contentHostView: FrameLayout? = null
    private var sideNavRailView: LinearLayout? = null
    private var bottomNavBarView: LinearLayout? = null

    // Topbar
    private lateinit var serverBadgeDot: View
    private lateinit var serverBadgeText: TextView
    private lateinit var refreshBtn: FrameLayout
    private lateinit var refreshIcon: ImageView

    // Tab 0 views
    private lateinit var devicesNoticeBanner: TextView
    private lateinit var devicesListContainer: LinearLayout

    // Tab 1 views
    private lateinit var pairServerPill: TextView
    private lateinit var pairNoticeBanner: TextView
    private lateinit var pairIdEdit: EditText
    private lateinit var pairCodeEdit: EditText
    private lateinit var pairUserEdit: EditText
    private lateinit var pairPassEdit: EditText
    private lateinit var pairAliasEdit: EditText
    private lateinit var pairSubmitBtn: TextView

    // Tab 2 views
    private lateinit var settingsIdServerText: TextView
    private lateinit var settingsRelayServerText: TextView
    private lateinit var settingsKeyStatusText: TextView
    private lateinit var settingsClientNameText: TextView
    private lateinit var settingsClientIdText: TextView
    private lateinit var settingsDisplaySummaryText: TextView
    private lateinit var settingsUpdateStatusText: TextView
    private val segButtons = mutableMapOf<String, TextView>()

    init {
        orientation = VERTICAL
        rebuildUi()
    }

    private fun isLandscapeLayout(): Boolean {
        val cfg = resources.configuration
        return cfg.orientation == Configuration.ORIENTATION_LANDSCAPE && cfg.screenWidthDp >= 560
    }

    private fun isWideRail(): Boolean =
        isLandscapeLayout() && resources.configuration.screenWidthDp >= 840

    private fun deviceGridColumns(): Int = when {
        !isLandscapeLayout() -> 1
        resources.configuration.screenWidthDp >= 960 -> 3
        else -> 2
    }

    private fun layoutKey(): Triple<Boolean, Boolean, Int> =
        Triple(isLandscapeLayout(), isWideRail(), deviceGridColumns())

    fun applyTheme(newTheme: QdTheme) {
        if (theme == newTheme) return
        theme = newTheme
        recreateLayoutPreservingState()
    }

    fun syncLayoutForConfig() {
        val nextKey = layoutKey()
        if (nextKey == lastLayoutKey) return
        lastLayoutKey = nextKey
        recreateLayoutPreservingState()
    }

    private fun recreateLayoutPreservingState() {
        val savedId = if (::pairIdEdit.isInitialized) pairIdEdit.text.toString() else ""
        val savedCode = if (::pairCodeEdit.isInitialized) pairCodeEdit.text.toString() else ""
        val savedUser = if (::pairUserEdit.isInitialized) pairUserEdit.text.toString() else ""
        val savedPass = if (::pairPassEdit.isInitialized) pairPassEdit.text.toString() else ""
        val savedAlias = if (::pairAliasEdit.isInitialized) pairAliasEdit.text.toString() else ""

        lastLayoutKey = layoutKey()
        rebuildUi()

        if (savedId.isNotEmpty()) pairIdEdit.setText(savedId)
        if (savedCode.isNotEmpty()) pairCodeEdit.setText(savedCode)
        if (savedUser.isNotEmpty()) pairUserEdit.setText(savedUser)
        if (savedPass.isNotEmpty()) pairPassEdit.setText(savedPass)
        if (savedAlias.isNotEmpty()) pairAliasEdit.setText(savedAlias)

        renderDevicesList()
        updateRelaySettings(relaySettings)
        updateDisplayPreferences(displayPrefs)
        setStatus(lastStatusMessage, lastStatusIsError)
        lastVersionStatus?.let { updateVersionStatus(it, lastVersionHasUpdate) }
    }

    fun applySystemInsets(left: Int, top: Int, right: Int, bottom: Int, imeBottom: Int) {
        insetLeft = left
        insetTop = top
        insetRight = right
        insetBottom = bottom
        insetImeBottom = imeBottom
        updateContainerInsets()
    }

    private fun updateContainerInsets() {
        val host = contentHostView ?: return
        if (isLandscapeLayout()) {
            setPadding(0, 0, 0, 0)
            sideNavRailView?.let { rail ->
                val baseW = if (isWideRail()) metrics.dp(168f) else metrics.dp(76f)
                val targetW = baseW + insetLeft
                if (rail.layoutParams?.width != targetW) {
                    rail.layoutParams = (rail.layoutParams ?: LayoutParams(targetW, -1)).apply {
                        width = targetW
                    }
                    rail.requestLayout()
                }
                val baseH = metrics.dp(if (isWideRail()) 10f else 8f)
                rail.setPadding(
                    baseH + insetLeft,
                    metrics.dp(14f) + insetTop,
                    baseH,
                    metrics.dp(10f) + insetBottom
                )
            }
            host.setPadding(0, insetTop, insetRight, maxOf(insetBottom, insetImeBottom))
        } else {
            setPadding(0, 0, 0, maxOf(0, insetImeBottom - insetBottom))
            host.setPadding(insetLeft, insetTop, insetRight, 0)
            bottomNavBarView?.let { bar ->
                val targetH = metrics.dp(58f) + insetBottom
                if (bar.layoutParams?.height != targetH) {
                    bar.layoutParams = (bar.layoutParams ?: LayoutParams(-1, targetH)).apply {
                        height = targetH
                    }
                    bar.requestLayout()
                }
                bar.setPadding(insetLeft, 0, insetRight, insetBottom)
            }
        }
    }

    private fun rebuildUi() {
        removeAllViews()
        tabContainers.clear()
        navPills.clear()
        navIcons.clear()
        navLabels.clear()
        segButtons.clear()
        contentHostView = null
        sideNavRailView = null
        bottomNavBarView = null

        setBackgroundColor(theme.bgCanvas)

        val contentHost = FrameLayout(context)
        contentHostView = contentHost
        val tab0 = buildDevicesTab()
        val tab1 = buildPairTab()
        val tab2 = buildSettingsTab()
        tabContainers.addAll(listOf(tab0, tab1, tab2))
        tabContainers.forEach { contentHost.addView(it, FrameLayout.LayoutParams(-1, -1)) }

        if (isLandscapeLayout()) {
            orientation = HORIZONTAL
            val railWidth = if (isWideRail()) metrics.dp(168f) else metrics.dp(76f)
            val rail = buildSideNavRail()
            sideNavRailView = rail
            addView(rail, LayoutParams(railWidth, -1))
            addView(makeVerticalHairline())
            addView(contentHost, LayoutParams(0, -1, 1f))
        } else {
            orientation = VERTICAL
            addView(contentHost, LayoutParams(-1, 0, 1f))
            addView(makeHairline())
            val bar = buildBottomNavBar()
            bottomNavBarView = bar
            addView(bar, LayoutParams(-1, metrics.dp(58f)))
        }
        switchTab(activeTab)
        updateContainerInsets()
    }

    private fun buildDevicesHeader(): LinearLayout {
        val landscape = isLandscapeLayout()
        val wrapper = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(0, 0, 0, metrics.dp(if (landscape) 12f else 14f))
        }

        val topRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        if (landscape) {
            topRow.addView(TextView(context).apply {
                text = "我的设备"
                textSize = 18f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.textPrimary)
            })
        } else {
            val brandMark = ImageView(context).apply {
                setImageResource(R.drawable.ic_quickdesk_mark)
                scaleType = ImageView.ScaleType.FIT_CENTER
            }
            topRow.addView(brandMark, LayoutParams(metrics.dp(26f), metrics.dp(26f)))
            topRow.addView(TextView(context).apply {
                text = "QuickDesk"
                textSize = 20f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.textPrimary)
                setPadding(metrics.dp(8f), 0, 0, 0)
            }, LayoutParams(0, -2, 1f))
        }

        // Server badge (inline in landscape, second row in portrait)
        val serverBadge = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            isFocusable = true
            setPadding(metrics.dp(10f), metrics.dp(5f), metrics.dp(10f), metrics.dp(5f))
            background = qdSecondaryButtonRipple(theme, metrics, 8f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                openRelayServerEditor()
            }
        }
        serverBadgeDot = View(context).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(theme.pillAmberFg)
            }
        }
        serverBadgeText = TextView(context).apply {
            text = "未配置中继服务器"
            textSize = 11.5f
            setTextColor(theme.textSecondary)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding(metrics.dp(6f), 0, 0, 0)
        }
        serverBadge.addView(serverBadgeDot, LayoutParams(metrics.dp(6f), metrics.dp(6f)))
        serverBadge.addView(serverBadgeText, LayoutParams(-2, -2))

        if (landscape) {
            topRow.addView(serverBadge, LayoutParams(-2, -2).apply { marginStart = metrics.dp(10f) })
            topRow.addView(View(context), LayoutParams(0, 1, 1f))
        }

        // Refresh button (.btn 34dp)
        refreshBtn = FrameLayout(context).apply {
            isClickable = true
            isFocusable = true
            background = qdSecondaryButtonRipple(theme, metrics, 8f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onRefreshOnline()
            }
        }
        refreshIcon = ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.REFRESH, theme.textPrimary))
        }
        refreshBtn.addView(refreshIcon, FrameLayout.LayoutParams(metrics.dp(16f), metrics.dp(16f)).apply {
            gravity = Gravity.CENTER
        })
        topRow.addView(refreshBtn, LayoutParams(metrics.dp(34f), metrics.dp(34f)))

        // Primary "+ 添加设备" (.btn-primary 34dp)
        val addBtn = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(metrics.dp(12f), 0, metrics.dp(13f), 0)
            background = qdPrimaryButtonRipple(theme, metrics, 8f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                openAddMenu()
            }
        }
        addBtn.addView(ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.PLUS, theme.btnPrimaryFg))
        }, LayoutParams(metrics.dp(14f), metrics.dp(14f)))
        addBtn.addView(TextView(context).apply {
            text = "添加设备"
            textSize = 12.5f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.btnPrimaryFg)
            setPadding(metrics.dp(5f), 0, 0, 0)
        })
        topRow.addView(addBtn, LayoutParams(-2, metrics.dp(34f)).apply {
            marginStart = metrics.dp(8f)
        })
        wrapper.addView(topRow, LayoutParams(-1, -2))

        if (!landscape) {
            wrapper.addView(serverBadge, LayoutParams(-2, -2).apply { topMargin = metrics.dp(10f) })
        }

        return wrapper
    }

    fun currentTab(): Int = activeTab

    fun switchTab(index: Int) {
        activeTab = index.coerceIn(0, 2)
        tabContainers.forEachIndexed { idx, scroll ->
            scroll.visibility = if (idx == activeTab) View.VISIBLE else View.GONE
        }
        val icons = listOf(QdIcon.MONITOR, QdIcon.LINK, QdIcon.SETTINGS)
        val activeRadius = if (isWideRail()) metrics.dpf(10f) else metrics.dpf(14f)
        for (i in 0..2) {
            val active = i == activeTab
            val color = if (active) theme.textPrimary else theme.textMuted
            navPills[i].background = if (active) {
                qdRounded(theme.bgSubtle, radiusPx = activeRadius)
            } else {
                null
            }
            navIcons[i].setImageDrawable(qdIcon(context, icons[i], color))
            navLabels[i].setTextColor(color)
            navLabels[i].typeface = if (active) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
        }
    }

    fun setStatus(message: String?, isError: Boolean = false) {
        lastStatusMessage = message
        lastStatusIsError = isError
        val text = message?.trim().orEmpty()
        listOf(devicesNoticeBanner, pairNoticeBanner).forEach { banner ->
            if (text.isEmpty()) {
                banner.visibility = View.GONE
            } else {
                banner.visibility = View.VISIBLE
                banner.text = text
                if (isError) {
                    banner.setTextColor(theme.pillRoseFg)
                    banner.background = qdRounded(theme.pillRoseBg, 0, 0, metrics.dpf(8f))
                } else {
                    banner.setTextColor(theme.pillIndigoFg)
                    banner.background = qdRounded(theme.pillIndigoBg, 0, 0, metrics.dpf(8f))
                }
            }
        }
    }

    fun setRefreshing(refreshing: Boolean) {
        refreshBtn.isEnabled = !refreshing
        refreshIcon.alpha = if (refreshing) 0.45f else 1f
    }

    fun setPairingBusy(busy: Boolean) {
        pairSubmitBtn.isEnabled = !busy
        pairSubmitBtn.text = if (busy) "正在配对…" else "配对并添加设备"
        pairSubmitBtn.alpha = if (busy) 0.65f else 1f
    }

    fun clearPairInputs() {
        pairIdEdit.setText("")
        pairCodeEdit.setText("")
        pairPassEdit.setText("")
        pairAliasEdit.setText("")
    }

    fun prefillPairPeerId(peerId: String) {
        if (peerId.isNotBlank()) {
            pairIdEdit.setText(peerId)
        }
    }

    fun updateDevices(devices: List<DeviceEntry>, onlineStates: Map<String, Boolean>) {
        currentDevices = devices
        onlineMap = onlineStates
        renderDevicesList()
    }

    fun updateRelaySettings(settings: RelaySettings) {
        relaySettings = settings
        if (settings.isServerConfigured()) {
            serverBadgeDot.background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(theme.pillGreenFg)
            }
            serverBadgeText.text = settings.idServer.substringBefore(':')
            pairServerPill.text = "中继服务器：${settings.idServer}"
            pairServerPill.setTextColor(theme.pillGreenFg)
            pairServerPill.background = qdRipple(qdRounded(theme.pillGreenBg, 0, 0, metrics.dpf(8f)), theme, metrics.dpf(8f))
        } else {
            serverBadgeDot.background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(theme.pillAmberFg)
            }
            serverBadgeText.text = "未配置"
            pairServerPill.text = "尚未配置中继服务器 · 点此配置 ›"
            pairServerPill.setTextColor(theme.pillAmberFg)
            pairServerPill.background = qdRipple(qdRounded(theme.pillAmberBg, 0, 0, metrics.dpf(8f)), theme, metrics.dpf(8f))
        }
        settingsIdServerText.text = settings.idServer.ifBlank { "未配置" }
        settingsRelayServerText.text = settings.effectiveRelayServer().ifBlank { "未配置" }
        settingsKeyStatusText.text = if (settings.serverKey.isNotBlank()) "已配置（加密保存）" else "未配置"
        settingsClientNameText.text = settings.clientName
        settingsClientIdText.text = settings.clientId
    }

    fun updateDisplayPreferences(prefs: DisplayPreferences) {
        displayPrefs = prefs
        settingsDisplaySummaryText.text = prefs.summaryText()
        applySegStyle("theme_system", prefs.themeMode == DisplayPreferences.THEME_SYSTEM)
        applySegStyle("theme_light", prefs.themeMode == DisplayPreferences.THEME_LIGHT)
        applySegStyle("theme_dark", prefs.themeMode == DisplayPreferences.THEME_DARK)
        applySegStyle("res_auto", prefs.resolutionPreset == DisplayPreferences.RES_AUTO)
        applySegStyle("res_1080p", prefs.resolutionPreset == "1920x1080")
        applySegStyle("res_2k", prefs.resolutionPreset == "2560x1440")
        applySegStyle("res_25k", prefs.resolutionPreset == "2560x1600")
        applySegStyle("dpi_0", prefs.dpiScale == 0)
        applySegStyle("dpi_100", prefs.dpiScale == 100)
        applySegStyle("dpi_125", prefs.dpiScale == 125)
        applySegStyle("dpi_150", prefs.dpiScale == 150)
        applySegStyle("dpi_200", prefs.dpiScale == 200)
        applySegStyle("orient_auto", prefs.orientationMode == DisplayPreferences.ORIENT_AUTO)
        applySegStyle("orient_land", prefs.orientationMode == DisplayPreferences.ORIENT_LANDSCAPE)
        applySegStyle("orient_port", prefs.orientationMode == DisplayPreferences.ORIENT_PORTRAIT)
        applySegStyle("fps_30", prefs.targetFps == 30)
        applySegStyle("fps_60", prefs.targetFps == 60)
        applySegStyle("sound_on", !prefs.audioMuted)
        applySegStyle("sound_off", prefs.audioMuted)
        applySegStyle("pair_proto_qv", pairProtocol == DeviceEntry.PROTO_QUICKVIEW)
        applySegStyle("pair_proto_rdp", pairProtocol == DeviceEntry.PROTO_RDP)
    }

    // -------------------------------------------------------------------------
    // Tab 0: 我的设备
    // -------------------------------------------------------------------------

    private fun buildDevicesTab(): ScrollView {
        val landscape = isLandscapeLayout()
        val scroll = ScrollView(context).apply { isFillViewport = true }
        val container = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(
                metrics.dp(if (landscape) 20f else 16f),
                metrics.dp(if (landscape) 14f else 16f),
                metrics.dp(if (landscape) 20f else 16f),
                metrics.dp(if (landscape) 18f else 24f)
            )
        }
        scroll.addView(container, LayoutParams(-1, -2))

        container.addView(buildDevicesHeader(), LayoutParams(-1, -2))

        devicesNoticeBanner = TextView(context).apply {
            textSize = 12.5f
            visibility = View.GONE
            setPadding(metrics.dp(12f), metrics.dp(9f), metrics.dp(12f), metrics.dp(9f))
        }
        container.addView(devicesNoticeBanner, LayoutParams(-1, -2).apply { bottomMargin = metrics.dp(12f) })

        devicesListContainer = LinearLayout(context).apply {
            orientation = VERTICAL
        }
        container.addView(devicesListContainer, LayoutParams(-1, -2))
        return scroll
    }

    private fun renderDevicesList() {
        devicesListContainer.removeAllViews()
        if (currentDevices.isEmpty()) {
            val emptyCard = LinearLayout(context).apply {
                orientation = VERTICAL
                gravity = Gravity.CENTER_HORIZONTAL
                background = qdSurfaceCard(theme, metrics, 14f)
                setPadding(metrics.dp(20f), metrics.dp(28f), metrics.dp(20f), metrics.dp(24f))
            }
            emptyCard.addView(TextView(context).apply {
                text = "还没有可控制的电脑"
                textSize = 15f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.textPrimary)
            })
            emptyCard.addView(TextView(context).apply {
                text = "可在「中继配对」输入设备 ID 与 6 位配对码，或点击右上角「添加设备」"
                textSize = 12.5f
                setTextColor(theme.textSecondary)
                gravity = Gravity.CENTER
                setPadding(0, metrics.dp(8f), 0, metrics.dp(16f))
            })
            val goPairBtn = TextView(context).apply {
                text = "前往中继配对"
                textSize = 13f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.btnPrimaryFg)
                gravity = Gravity.CENTER
                isClickable = true
                isFocusable = true
                setPadding(metrics.dp(18f), metrics.dp(9f), metrics.dp(18f), metrics.dp(9f))
                background = qdPrimaryButtonRipple(theme, metrics, 8f)
                setOnClickListener {
                    it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    switchTab(1)
                }
            }
            emptyCard.addView(goPairBtn, LayoutParams(-2, -2))
            if (isLandscapeLayout()) {
                devicesListContainer.addView(emptyCard, LayoutParams(metrics.dp(460f), -2).apply {
                    gravity = Gravity.CENTER_HORIZONTAL
                })
            } else {
                devicesListContainer.addView(emptyCard, LayoutParams(-1, -2))
            }
            return
        }

        val relayDevices = currentDevices.filter { it.mode == DeviceEntry.MODE_RELAY }
        val directDevices = currentDevices.filter { it.mode == DeviceEntry.MODE_DIRECT }
        val hasOnlineCheck = onlineMap.isNotEmpty()

        if (relayDevices.isNotEmpty()) {
            if (!hasOnlineCheck) {
                addDeviceGroup("中继设备 · ${relayDevices.size}", relayDevices, onlineStatusKnown = false)
            } else {
                val online = relayDevices.filter { onlineMap[it.peerSummary] == true }
                val offline = relayDevices.filter { onlineMap[it.peerSummary] != true }
                if (online.isNotEmpty()) {
                    addDeviceGroup("在线设备 · ${online.size}", online, onlineStatusKnown = true)
                }
                if (offline.isNotEmpty()) {
                    addDeviceGroup("离线设备 · ${offline.size}", offline, onlineStatusKnown = true)
                }
            }
        }
        if (directDevices.isNotEmpty()) {
            addDeviceGroup("局域网直连 · ${directDevices.size}", directDevices, onlineStatusKnown = false)
        }
    }

    private fun addDeviceGroup(title: String, items: List<DeviceEntry>, onlineStatusKnown: Boolean) {
        val label = TextView(context).apply {
            text = title
            textSize = 12f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.textMuted)
            setPadding(metrics.dp(2f), 0, 0, metrics.dp(8f))
        }
        val firstGroup = devicesListContainer.childCount == 0
        devicesListContainer.addView(label, LayoutParams(-1, -2).apply {
            if (!firstGroup) topMargin = metrics.dp(16f)
        })
        val cols = deviceGridColumns()
        if (cols <= 1) {
            items.forEachIndexed { idx, entry ->
                val isOnline = if (entry.mode == DeviceEntry.MODE_RELAY && onlineStatusKnown) {
                    onlineMap[entry.peerSummary] == true
                } else {
                    true
                }
                devicesListContainer.addView(
                    makeDeviceCard(entry, isOnline, onlineStatusKnown),
                    LayoutParams(-1, -2).apply { if (idx > 0) topMargin = metrics.dp(10f) }
                )
            }
        } else {
            items.chunked(cols).forEachIndexed { rowIdx, rowItems ->
                val row = LinearLayout(context).apply { orientation = HORIZONTAL }
                rowItems.forEachIndexed { colIdx, entry ->
                    val isOnline = if (entry.mode == DeviceEntry.MODE_RELAY && onlineStatusKnown) {
                        onlineMap[entry.peerSummary] == true
                    } else {
                        true
                    }
                    row.addView(
                        makeDeviceCard(entry, isOnline, onlineStatusKnown),
                        LayoutParams(0, -1, 1f).apply {
                            if (colIdx > 0) marginStart = metrics.dp(10f)
                        }
                    )
                }
                for (padIdx in rowItems.size until cols) {
                    row.addView(View(context), LayoutParams(0, 1, 1f).apply {
                        marginStart = metrics.dp(10f)
                    })
                }
                devicesListContainer.addView(row, LayoutParams(-1, -2).apply {
                    if (rowIdx > 0) topMargin = metrics.dp(10f)
                })
            }
        }
    }

    private fun makeDeviceCard(
        entry: DeviceEntry,
        isOnline: Boolean,
        onlineStatusKnown: Boolean
    ): LinearLayout {
        val card = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            isFocusable = true
            background = qdCardRipple(theme, metrics, 14f)
            setPadding(metrics.dp(10f), metrics.dp(10f), metrics.dp(10f), metrics.dp(10f))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                onConnect(entry)
            }
            setOnLongClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
                openManageMenu(entry)
                true
            }
        }

        // Left thumbnail preview (84x54dp in grid, 104x66dp in single-column portrait)
        val compactCard = deviceGridColumns() > 1
        val thumbW = metrics.dp(if (compactCard) 84f else 104f)
        val thumbH = metrics.dp(if (compactCard) 54f else 66f)
        val thumbFrame = FrameLayout(context).apply {
            background = qdRounded(0xFF141720.toInt(), theme.borderHairline, metrics.dp(1f), metrics.dpf(10f))
            clipToOutline = true
            outlineProvider = ViewOutlineProvider.BACKGROUND
        }
        val thumbView = ImageView(context).apply {
            scaleType = ImageView.ScaleType.CENTER_CROP
        }
        val thumbFile = DeviceStore.thumbnailFile(context, entry.id)
        val bmp = if (thumbFile.exists()) runCatching { BitmapFactory.decodeFile(thumbFile.absolutePath) }.getOrNull() else null
        if (bmp != null) {
            thumbView.setImageBitmap(bmp)
            if (entry.mode == DeviceEntry.MODE_RELAY && onlineStatusKnown && !isOnline) {
                thumbView.alpha = 0.6f
            }
        } else {
            thumbView.setImageDrawable(
                QdThumbDrawable(abs(entry.id.hashCode()), !onlineStatusKnown || isOnline)
            )
        }
        thumbFrame.addView(thumbView, FrameLayout.LayoutParams(-1, -1))
        card.addView(thumbFrame, LayoutParams(thumbW, thumbH))

        // Middle metadata column
        val infoCol = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(metrics.dp(if (compactCard) 10f else 12f), 0, metrics.dp(6f), 0)
        }
        val topRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        topRow.addView(TextView(context).apply {
            text = entry.name
            textSize = 14.5f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(if (!onlineStatusKnown || isOnline) theme.textPrimary else theme.textSecondary)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
        }, LayoutParams(0, -2, 1f))

        // Semantic status pill (.pill-green / .pill-gray / .pill-indigo)
        val (pillBg, pillFg, pillLabel) = when {
            entry.mode == DeviceEntry.MODE_DIRECT -> Triple(theme.pillGrayBg, theme.pillGrayFg, "直连")
            !onlineStatusKnown -> Triple(theme.pillIndigoBg, theme.pillIndigoFg, "中继")
            isOnline -> Triple(theme.pillGreenBg, theme.pillGreenFg, "在线")
            else -> Triple(theme.pillGrayBg, theme.pillGrayFg, "离线")
        }
        val pill = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(7f), metrics.dp(2.5f), metrics.dp(7f), metrics.dp(2.5f))
            background = qdRounded(pillBg, 0, 0, metrics.dpf(99f))
        }
        pill.addView(View(context).apply {
            background = GradientDrawable().apply {
                shape = GradientDrawable.OVAL
                setColor(pillFg)
            }
        }, LayoutParams(metrics.dp(5.5f), metrics.dp(5.5f)))
        pill.addView(TextView(context).apply {
            text = pillLabel
            textSize = 10.5f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(pillFg)
            setPadding(metrics.dp(4f), 0, 0, 0)
        })
        topRow.addView(pill, LayoutParams(-2, -2).apply { marginStart = metrics.dp(6f) })
        infoCol.addView(topRow, LayoutParams(-1, -2))

        // Bottom metadata row (.os-tile + mono subtitle)
        val subRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, metrics.dp(7f), 0, 0)
        }
        val osTile = FrameLayout(context).apply {
            val activeTile = !onlineStatusKnown || isOnline
            background = qdRounded(
                if (activeTile) theme.pillIndigoBg else theme.bgSubtle,
                if (activeTile) 0 else theme.borderHairline,
                if (activeTile) 0 else metrics.dp(1f),
                metrics.dpf(6f)
            )
        }
        osTile.addView(ImageView(context).apply {
            val fg = if (!onlineStatusKnown || isOnline) theme.pillIndigoFg else theme.textSecondary
            setImageDrawable(qdIcon(context, QdIcon.WINDOWS, fg))
        }, FrameLayout.LayoutParams(metrics.dp(13f), metrics.dp(13f)).apply { gravity = Gravity.CENTER })
        subRow.addView(osTile, LayoutParams(metrics.dp(22f), metrics.dp(22f)))

        val subText = if (!entry.isQuickView() && entry.username.isBlank()) {
            "${entry.peerSummary} · 需补充账号"
        } else {
            entry.subtitle()
        }
        subRow.addView(TextView(context).apply {
            text = subText
            textSize = 11.5f
            typeface = Typeface.MONOSPACE
            setTextColor(theme.textMuted)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.END
            setPadding(metrics.dp(7f), 0, 0, 0)
        })
        infoCol.addView(subRow, LayoutParams(-1, -2))
        card.addView(infoCol, LayoutParams(0, -2, 1f))

        // Right manage button (•••)
        val moreBtn = FrameLayout(context).apply {
            isClickable = true
            isFocusable = true
            background = qdRipple(qdRounded(theme.bgSubtle, 0, 0, metrics.dpf(7f)), theme, metrics.dpf(7f))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                openManageMenu(entry)
            }
        }
        moreBtn.addView(ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.MORE_HORIZONTAL, theme.textSecondary))
        }, FrameLayout.LayoutParams(metrics.dp(16f), metrics.dp(16f)).apply { gravity = Gravity.CENTER })
        card.addView(moreBtn, LayoutParams(metrics.dp(30f), metrics.dp(30f)))
        return card
    }

    // -------------------------------------------------------------------------
    // Tab 1: 中继配对
    // -------------------------------------------------------------------------

    private fun buildPairTab(): ScrollView {
        val landscape = isLandscapeLayout()
        val scroll = ScrollView(context).apply { isFillViewport = true }
        val container = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(
                metrics.dp(if (landscape) 20f else 16f),
                metrics.dp(if (landscape) 14f else 16f),
                metrics.dp(if (landscape) 20f else 16f),
                metrics.dp(if (landscape) 18f else 24f)
            )
        }
        scroll.addView(container, LayoutParams(-1, -2))

        pairServerPill = TextView(context).apply {
            textSize = 12f
            typeface = Typeface.DEFAULT_BOLD
            setPadding(metrics.dp(12f), metrics.dp(if (landscape) 7f else 9f), metrics.dp(12f), metrics.dp(if (landscape) 7f else 9f))
            setOnClickListener { openRelayServerEditor() }
        }

        if (landscape) {
            val headerRow = LinearLayout(context).apply {
                orientation = HORIZONTAL
                gravity = Gravity.CENTER_VERTICAL
                setPadding(0, 0, 0, metrics.dp(10f))
            }
            headerRow.addView(TextView(context).apply {
                text = "中继配对"
                textSize = 18f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.textPrimary)
            })
            headerRow.addView(TextView(context).apply {
                text = "输入桌面端设备 ID 与 6 位配对码"
                textSize = 12f
                setTextColor(theme.textSecondary)
                setPadding(metrics.dp(10f), 0, 0, 0)
            }, LayoutParams(0, -2, 1f))
            headerRow.addView(pairServerPill, LayoutParams(-2, -2))
            container.addView(headerRow, LayoutParams(-1, -2))
        } else {
            container.addView(TextView(context).apply {
                text = "中继配对"
                textSize = 22f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.textPrimary)
            })
            container.addView(TextView(context).apply {
                text = "输入桌面端显示的设备 ID 与 6 位配对码"
                textSize = 12.5f
                setTextColor(theme.textSecondary)
                setPadding(0, metrics.dp(4f), 0, metrics.dp(12f))
            })
            container.addView(pairServerPill, LayoutParams(-1, -2))
        }

        pairNoticeBanner = TextView(context).apply {
            textSize = 12.5f
            visibility = View.GONE
            setPadding(metrics.dp(12f), metrics.dp(9f), metrics.dp(12f), metrics.dp(9f))
        }
        container.addView(pairNoticeBanner, LayoutParams(-1, -2).apply { topMargin = metrics.dp(if (landscape) 4f else 10f) })

        val formCard = LinearLayout(context).apply {
            orientation = if (landscape) HORIZONTAL else VERTICAL
            background = qdSurfaceCard(theme, metrics, 14f)
            setPadding(metrics.dp(16f), metrics.dp(16f), metrics.dp(16f), metrics.dp(16f))
        }
        val leftCol = if (landscape) {
            LinearLayout(context).apply { orientation = VERTICAL }.also {
                formCard.addView(it, LayoutParams(0, -2, 1f).apply { marginEnd = metrics.dp(16f) })
            }
        } else {
            formCard
        }
        val rightCol = if (landscape) {
            LinearLayout(context).apply { orientation = VERTICAL }.also {
                formCard.addView(it, LayoutParams(0, -2, 1f))
            }
        } else {
            formCard
        }

        // Token/ID row with Desktop-matched ClipboardPaste button
        leftCol.addView(TextView(context).apply {
            text = "设备 ID 或配对口令"
            textSize = 12f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.textSecondary)
            setPadding(0, 0, 0, metrics.dp(5f))
        })
        val idRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
        }
        pairIdEdit = EditText(context).apply {
            hint = "如 790530618 或 QD-790530618-123456"
            inputType = InputType.TYPE_CLASS_TEXT
            isSingleLine = true
            textSize = 13.5f
            setTextColor(theme.textPrimary)
            setHintTextColor(theme.textMuted)
            setPadding(metrics.dp(11f), metrics.dp(9f), metrics.dp(11f), metrics.dp(9f))
            background = qdInputBg(theme, metrics)
        }
        val pasteBtn = FrameLayout(context).apply {
            isClickable = true
            isFocusable = true
            background = qdSecondaryButtonRipple(theme, metrics, 8f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                pastePairFromClipboard()
            }
        }
        pasteBtn.addView(ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.CLIPBOARD_PASTE, theme.textPrimary))
        }, FrameLayout.LayoutParams(metrics.dp(16f), metrics.dp(16f)).apply { gravity = Gravity.CENTER })
        idRow.addView(pairIdEdit, LayoutParams(0, metrics.dp(38f), 1f))
        idRow.addView(pasteBtn, LayoutParams(metrics.dp(38f), metrics.dp(38f)).apply { marginStart = metrics.dp(8f) })
        leftCol.addView(idRow, LayoutParams(-1, -2).apply { bottomMargin = metrics.dp(12f) })

        pairCodeEdit = makeFormInput(leftCol, "6 位配对码（填了口令可留空）", "6 位数字配对码", InputType.TYPE_CLASS_NUMBER)
        leftCol.addView(makePrefLabel("连接方式"))
        leftCol.addView(makeSegmentedControl(
            listOf(
                "pair_proto_qv" to "QuickView（推荐）",
                "pair_proto_rdp" to "RDP 桌面"
            )
        ) { key ->
            pairProtocol = if (key == "pair_proto_rdp") DeviceEntry.PROTO_RDP else DeviceEntry.PROTO_QUICKVIEW
            applySegStyle("pair_proto_qv", pairProtocol == DeviceEntry.PROTO_QUICKVIEW)
            applySegStyle("pair_proto_rdp", pairProtocol == DeviceEntry.PROTO_RDP)
        }, LayoutParams(-1, -2).apply { if (!landscape) bottomMargin = metrics.dp(12f) })
        pairUserEdit = makeFormInput(rightCol, "Windows 用户名（可选）", "仅 RDP 需要，QuickView 可留空", InputType.TYPE_CLASS_TEXT)
        pairPassEdit = makeFormInput(rightCol, "Windows 密码（可选）", "仅 RDP 需要，QuickView 可留空", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD)
        pairAliasEdit = makeFormInput(rightCol, "设备备注名称（可选）", "留空自动使用电脑主机名", InputType.TYPE_CLASS_TEXT)

        pairSubmitBtn = TextView(context).apply {
            text = "配对并添加设备"
            textSize = 13.5f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.btnPrimaryFg)
            gravity = Gravity.CENTER
            isClickable = true
            isFocusable = true
            setPadding(0, metrics.dp(11f), 0, metrics.dp(11f))
            background = qdPrimaryButtonRipple(theme, metrics, 8f)
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.VIRTUAL_KEY)
                onPairRelay(
                    pairIdEdit.text.toString(),
                    pairCodeEdit.text.toString(),
                    pairAliasEdit.text.toString(),
                    pairUserEdit.text.toString(),
                    pairPassEdit.text.toString(),
                    pairProtocol
                )
            }
        }
        rightCol.addView(pairSubmitBtn, LayoutParams(-1, -2).apply { topMargin = metrics.dp(4f) })
        container.addView(formCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(if (landscape) 8f else 12f) })

        val quickRow = LinearLayout(context).apply { orientation = HORIZONTAL }
        quickRow.addView(makeSecBtn("导入 JSON") { onImportJson() }, LayoutParams(0, metrics.dp(34f), 1f))
        quickRow.addView(
            makeSecBtn("邀请链接") {
                HomeDialogs.showInviteDialog(context, metrics, theme) { onClaimInviteToken(it) }
            },
            LayoutParams(0, metrics.dp(34f), 1f).apply { marginStart = metrics.dp(8f) }
        )
        quickRow.addView(
            makeSecBtn("局域网直连") { openDirectDialog() },
            LayoutParams(0, metrics.dp(34f), 1f).apply { marginStart = metrics.dp(8f) }
        )
        container.addView(quickRow, LayoutParams(-1, -2).apply { topMargin = metrics.dp(if (landscape) 10f else 14f) })
        return scroll
    }

    private fun pastePairFromClipboard() {
        val cm = context.getSystemService(ClipboardManager::class.java)
        val raw = cm?.primaryClip?.getItemAt(0)?.coerceToText(context)?.toString()?.trim().orEmpty()
        if (raw.isEmpty()) {
            setStatus("剪贴板为空", isError = true)
            return
        }
        val parsed = runCatching { DeviceStore.parsePairInput(raw, "") }.getOrNull()
        if (parsed != null) {
            pairIdEdit.setText(parsed.first)
            pairCodeEdit.setText(parsed.second)
            setStatus("已从剪贴板识别设备 ID 与配对码")
        } else if (raw.matches(Regex("\\d{6}"))) {
            pairCodeEdit.setText(raw)
            setStatus("已填充 6 位配对码")
        } else if (raw.matches(Regex("\\d{7,12}"))) {
            pairIdEdit.setText(raw)
            setStatus("已填充设备 ID")
        } else {
            setStatus("剪贴板中未识别到有效配对口令", isError = true)
        }
    }

    // -------------------------------------------------------------------------
    // Tab 2: 设置
    // -------------------------------------------------------------------------

    private fun buildSettingsTab(): ScrollView {
        val landscape = isLandscapeLayout()
        val scroll = ScrollView(context).apply { isFillViewport = true }
        val container = LinearLayout(context).apply {
            orientation = VERTICAL
            setPadding(
                metrics.dp(if (landscape) 20f else 16f),
                metrics.dp(if (landscape) 14f else 16f),
                metrics.dp(if (landscape) 20f else 16f),
                metrics.dp(if (landscape) 18f else 24f)
            )
        }
        scroll.addView(container, LayoutParams(-1, -2))

        container.addView(TextView(context).apply {
            text = "设置"
            textSize = if (landscape) 18f else 22f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.textPrimary)
            setPadding(0, 0, 0, metrics.dp(if (landscape) 10f else 14f))
        })

        val leftCol: LinearLayout
        val rightCol: LinearLayout
        if (landscape) {
            val colsRow = LinearLayout(context).apply { orientation = HORIZONTAL }
            leftCol = LinearLayout(context).apply { orientation = VERTICAL }
            rightCol = LinearLayout(context).apply { orientation = VERTICAL }
            colsRow.addView(leftCol, LayoutParams(0, -2, 1f).apply { marginEnd = metrics.dp(12f) })
            colsRow.addView(rightCol, LayoutParams(0, -2, 1f))
            container.addView(colsRow, LayoutParams(-1, -2))
        } else {
            leftCol = container
            rightCol = container
        }

        // Card 1: 外观主题 (Matches Desktop SettingsView)
        val themeCard = makeCard()
        themeCard.addView(makeCardTitle("外观主题"))
        themeCard.addView(makeSegmentedControl(
            listOf(
                "theme_system" to "跟随系统",
                "theme_light" to "浅色",
                "theme_dark" to "深色"
            )
        ) { key ->
            val mode = when (key) {
                "theme_light" -> DisplayPreferences.THEME_LIGHT
                "theme_dark" -> DisplayPreferences.THEME_DARK
                else -> DisplayPreferences.THEME_SYSTEM
            }
            onSaveDisplayPrefs(displayPrefs.copy(themeMode = mode))
        })
        leftCol.addView(themeCard, LayoutParams(-1, -2))

        // Card 2: 中继服务器
        val serverCard = makeCard()
        serverCard.addView(makeCardTitle("中继服务器"))
        settingsIdServerText = makeKeyValueRow(serverCard, "ID 服务器", "未配置")
        settingsRelayServerText = makeKeyValueRow(serverCard, "中继服务器", "未配置")
        settingsKeyStatusText = makeKeyValueRow(serverCard, "服务器 Key", "未配置")

        val serverBtnRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setPadding(0, metrics.dp(10f), 0, 0)
        }
        serverBtnRow.addView(makeSecBtn("编辑服务器") { openRelayServerEditor() }, LayoutParams(0, metrics.dp(34f), 1f))
        serverBtnRow.addView(
            makeSecBtn("粘贴配置串") {
                HomeDialogs.showPasteConfigStringDialog(context, metrics, theme, { msg -> setStatus(msg, true) }) { id, relay, key ->
                    onSaveRelaySettings(relaySettings.copy(idServer = id, relayServer = relay, serverKey = key))
                }
            },
            LayoutParams(0, metrics.dp(34f), 1f).apply { marginStart = metrics.dp(8f) }
        )
        serverCard.addView(serverBtnRow, LayoutParams(-1, -2))
        leftCol.addView(serverCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(if (landscape) 10f else 12f) })

        // Card 3: 本机身份
        val idCard = makeCard()
        idCard.addView(makeCardTitle("本机身份"))
        settingsClientNameText = makeKeyValueRow(idCard, "本机名称", "")
        settingsClientIdText = makeKeyValueRow(idCard, "客户端 ID", "", mono = true)
        idCard.addView(makeSecBtn("修改本机名称") {
            HomeDialogs.showClientNameDialog(context, metrics, theme, relaySettings.clientName) { newName ->
                onSaveRelaySettings(relaySettings.copy(clientName = newName))
            }
        }, LayoutParams(-1, metrics.dp(34f)).apply { topMargin = metrics.dp(10f) })
        leftCol.addView(idCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(if (landscape) 10f else 12f) })

        // Card 4: 版本与更新
        val updateCard = makeCard()
        updateCard.addView(makeCardTitle("版本与更新"))
        makeKeyValueRow(updateCard, "当前版本", "v${BuildConfig.VERSION_NAME}", mono = true)
        settingsUpdateStatusText = makeKeyValueRow(updateCard, "更新状态", "点击下方检查最新版本")
        updateCard.addView(makeSecBtn("检查更新") {
            onCheckUpdate()
        }, LayoutParams(-1, metrics.dp(34f)).apply { topMargin = metrics.dp(10f) })
        leftCol.addView(updateCard, LayoutParams(-1, -2).apply { topMargin = metrics.dp(if (landscape) 10f else 12f) })

        // Card 5: 默认远控偏好
        val prefCard = makeCard()
        prefCard.addView(makeCardTitle("默认远控偏好"))
        settingsDisplaySummaryText = TextView(context).apply {
            textSize = 11.5f
            setTextColor(theme.textMuted)
            setPadding(0, 0, 0, metrics.dp(10f))
        }
        prefCard.addView(settingsDisplaySummaryText)

        prefCard.addView(makePrefLabel("默认分辨率"))
        prefCard.addView(makeSegmentedControl(
            listOf(
                "res_auto" to "自适应",
                "res_1080p" to "1080P",
                "res_2k" to "2K",
                "res_25k" to "2.5K"
            )
        ) { key ->
            val res = when (key) {
                "res_1080p" -> "1920x1080"
                "res_2k" -> "2560x1440"
                "res_25k" -> "2560x1600"
                else -> DisplayPreferences.RES_AUTO
            }
            onSaveDisplayPrefs(displayPrefs.copy(resolutionPreset = res))
        })

        prefCard.addView(makePrefLabel("默认缩放（DPI）", topMarginDp = 10f))
        prefCard.addView(makeSegmentedControl(
            listOf(
                "dpi_0" to "自动",
                "dpi_100" to "100%",
                "dpi_125" to "125%",
                "dpi_150" to "150%",
                "dpi_200" to "200%"
            )
        ) { key ->
            val dpi = key.removePrefix("dpi_").toIntOrNull() ?: 0
            onSaveDisplayPrefs(displayPrefs.copy(dpiScale = dpi))
        })

        prefCard.addView(makePrefLabel("默认屏幕方向", topMarginDp = 10f))
        prefCard.addView(makeSegmentedControl(
            listOf(
                "orient_auto" to "跟随系统",
                "orient_land" to "锁定横屏",
                "orient_port" to "锁定竖屏"
            )
        ) { key ->
            val orient = when (key) {
                "orient_land" -> DisplayPreferences.ORIENT_LANDSCAPE
                "orient_port" -> DisplayPreferences.ORIENT_PORTRAIT
                else -> DisplayPreferences.ORIENT_AUTO
            }
            onSaveDisplayPrefs(displayPrefs.copy(orientationMode = orient))
        })

        prefCard.addView(makePrefLabel("帧率与声音", topMarginDp = 10f))
        prefCard.addView(makeSegmentedControl(
            listOf("fps_30" to "30 帧（省电）", "fps_60" to "60 帧（流畅）")
        ) { key ->
            val fps = if (key == "fps_30") 30 else 60
            onSaveDisplayPrefs(displayPrefs.copy(targetFps = fps))
        })
        prefCard.addView(makeSegmentedControl(
            listOf("sound_on" to "远程声音开", "sound_off" to "远程静音")
        ) { key ->
            onSaveDisplayPrefs(displayPrefs.copy(audioMuted = key == "sound_off"))
        }, LayoutParams(-1, -2).apply { topMargin = metrics.dp(8f) })

        rightCol.addView(prefCard, LayoutParams(-1, -2).apply {
            if (!landscape) topMargin = metrics.dp(12f)
        })
        return scroll
    }

    // -------------------------------------------------------------------------
    // Bottom / Side Navigation Bar
    // -------------------------------------------------------------------------

    fun updateVersionStatus(status: String, hasUpdate: Boolean) {
        lastVersionStatus = status
        lastVersionHasUpdate = hasUpdate
        if (!::settingsUpdateStatusText.isInitialized) return
        settingsUpdateStatusText.text = status
        settingsUpdateStatusText.setTextColor(if (hasUpdate) theme.pillIndigoFg else theme.textPrimary)
    }

    private fun buildSideNavRail(): LinearLayout {
        val wide = isWideRail()
        val rail = LinearLayout(context).apply {
            orientation = VERTICAL
            setBackgroundColor(theme.bgSurface)
            setPadding(
                metrics.dp(if (wide) 10f else 8f),
                metrics.dp(14f),
                metrics.dp(if (wide) 10f else 8f),
                metrics.dp(10f)
            )
        }

        val brandRow = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = if (wide) Gravity.CENTER_VERTICAL else Gravity.CENTER
            setPadding(if (wide) metrics.dp(8f) else 0, 0, 0, metrics.dp(14f))
        }
        brandRow.addView(ImageView(context).apply {
            setImageResource(R.drawable.ic_quickdesk_mark)
            scaleType = ImageView.ScaleType.FIT_CENTER
        }, LayoutParams(metrics.dp(24f), metrics.dp(24f)))
        if (wide) {
            brandRow.addView(TextView(context).apply {
                text = "QuickDesk"
                textSize = 15f
                typeface = Typeface.DEFAULT_BOLD
                setTextColor(theme.textPrimary)
                setPadding(metrics.dp(8f), 0, 0, 0)
            })
        }
        rail.addView(brandRow, LayoutParams(-1, -2))

        val items = listOf("我的设备", "中继配对", "设置")
        items.forEachIndexed { idx, title ->
            if (wide) {
                val pill = FrameLayout(context).apply {
                    isClickable = true
                    isFocusable = true
                    setOnClickListener {
                        it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        switchTab(idx)
                    }
                }
                val row = LinearLayout(context).apply {
                    orientation = HORIZONTAL
                    gravity = Gravity.CENTER_VERTICAL
                    setPadding(metrics.dp(10f), 0, metrics.dp(10f), 0)
                }
                val icon = ImageView(context)
                val label = TextView(context).apply {
                    text = title
                    textSize = 12.5f
                    setPadding(metrics.dp(10f), 0, 0, 0)
                }
                row.addView(icon, LayoutParams(metrics.dp(18f), metrics.dp(18f)))
                row.addView(label, LayoutParams(-2, -2))
                pill.addView(row, FrameLayout.LayoutParams(-1, -1))
                navPills.add(pill)
                navIcons.add(icon)
                navLabels.add(label)
                rail.addView(pill, LayoutParams(-1, metrics.dp(40f)).apply {
                    if (idx > 0) topMargin = metrics.dp(4f)
                })
            } else {
                val item = LinearLayout(context).apply {
                    orientation = VERTICAL
                    gravity = Gravity.CENTER
                    isClickable = true
                    isFocusable = true
                    background = qdRipple(null, theme, metrics.dpf(12f))
                    setPadding(0, metrics.dp(5f), 0, metrics.dp(5f))
                    setOnClickListener {
                        it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                        switchTab(idx)
                    }
                }
                val pill = FrameLayout(context)
                val icon = ImageView(context)
                pill.addView(icon, FrameLayout.LayoutParams(metrics.dp(18f), metrics.dp(18f)).apply {
                    gravity = Gravity.CENTER
                })
                val label = TextView(context).apply {
                    text = title
                    textSize = 10.5f
                    gravity = Gravity.CENTER
                    setPadding(0, metrics.dp(3f), 0, 0)
                }
                navPills.add(pill)
                navIcons.add(icon)
                navLabels.add(label)
                item.addView(pill, LayoutParams(metrics.dp(46f), metrics.dp(28f)))
                item.addView(label, LayoutParams(-2, -2))
                rail.addView(item, LayoutParams(-1, -2).apply {
                    if (idx > 0) topMargin = metrics.dp(6f)
                })
            }
        }

        rail.addView(View(context), LayoutParams(-1, 0, 1f))
        rail.addView(TextView(context).apply {
            text = "v${BuildConfig.VERSION_NAME}"
            textSize = 10f
            setTextColor(theme.textMuted)
            gravity = Gravity.CENTER
        }, LayoutParams(-1, -2))
        return rail
    }

    private fun buildBottomNavBar(): LinearLayout {
        val bar = LinearLayout(context).apply {
            orientation = HORIZONTAL
            setBackgroundColor(theme.bgSurface)
        }
        val items = listOf("我的设备", "中继配对", "设置")
        items.forEachIndexed { idx, title ->
            val item = LinearLayout(context).apply {
                orientation = VERTICAL
                gravity = Gravity.CENTER
                isClickable = true
                isFocusable = true
                background = qdRipple(null, theme, metrics.dpf(12f))
                setOnClickListener {
                    it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    switchTab(idx)
                }
            }
            val pill = FrameLayout(context)
            val icon = ImageView(context)
            pill.addView(icon, FrameLayout.LayoutParams(metrics.dp(18f), metrics.dp(18f)).apply {
                gravity = Gravity.CENTER
            })
            val label = TextView(context).apply {
                text = title
                textSize = 11f
                gravity = Gravity.CENTER
                setPadding(0, metrics.dp(2f), 0, 0)
            }
            navPills.add(pill)
            navIcons.add(icon)
            navLabels.add(label)
            item.addView(pill, LayoutParams(metrics.dp(46f), metrics.dp(26f)))
            item.addView(label, LayoutParams(-2, -2))
            bar.addView(item, LayoutParams(0, -1, 1f))
        }
        return bar
    }

    // -------------------------------------------------------------------------
    // Helpers & Dialog Triggers
    // -------------------------------------------------------------------------

    private fun openAddMenu() {
        HomeDialogs.showAddDeviceSheet(
            context = context,
            metrics = metrics,
            theme = theme,
            onRelayPair = { switchTab(1) },
            onDirectAdd = { openDirectDialog() },
            onImportJson = { onImportJson() },
            onClaimInvite = { HomeDialogs.showInviteDialog(context, metrics, theme) { onClaimInviteToken(it) } }
        )
    }

    private fun openDirectDialog() {
        HomeDialogs.showDirectDeviceDialog(
            context = context,
            metrics = metrics,
            theme = theme,
            onSave = onAddDirectDevice,
            onError = { setStatus(it, isError = true) }
        )
    }

    private fun openRelayServerEditor() {
        HomeDialogs.showRelayServerDialog(
            context = context,
            metrics = metrics,
            theme = theme,
            current = relaySettings,
            onSave = onSaveRelaySettings,
            onError = { setStatus(it, isError = true) }
        )
    }

    private fun openManageMenu(entry: DeviceEntry) {
        HomeDialogs.showDeviceManageMenu(
            context = context,
            metrics = metrics,
            theme = theme,
            entry = entry,
            onToggleProtocol = { nextProto -> onSwitchDeviceProtocol(entry, nextProto) },
            onUpdateCredentials = { name, user, pass ->
                onUpdateDeviceCredentials(entry, name, user, pass)
            },
            onClearFingerprint = { onClearDeviceFingerprint(entry) },
            onDelete = { onDeleteDevice(entry) }
        )
    }

    private fun makeHairline(): View = View(context).apply {
        setBackgroundColor(theme.borderHairline)
        layoutParams = LayoutParams(-1, metrics.dp(1f).coerceAtLeast(1))
    }

    private fun makeVerticalHairline(): View = View(context).apply {
        setBackgroundColor(theme.borderHairline)
        layoutParams = LayoutParams(metrics.dp(1f).coerceAtLeast(1), -1)
    }

    private fun makeFormInput(
        parent: LinearLayout,
        label: String,
        hint: String,
        inputType: Int
    ): EditText {
        parent.addView(TextView(context).apply {
            text = label
            textSize = 12f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.textSecondary)
            setPadding(0, 0, 0, metrics.dp(5f))
        })
        return EditText(context).apply {
            this.hint = hint
            this.inputType = inputType
            isSingleLine = true
            textSize = 13.5f
            setTextColor(theme.textPrimary)
            setHintTextColor(theme.textMuted)
            setPadding(metrics.dp(11f), metrics.dp(9f), metrics.dp(11f), metrics.dp(9f))
            background = qdInputBg(theme, metrics)
        }.also {
            parent.addView(it, LayoutParams(-1, metrics.dp(38f)).apply { bottomMargin = metrics.dp(12f) })
        }
    }

    private fun makeCard(): LinearLayout = LinearLayout(context).apply {
        orientation = VERTICAL
        background = qdSurfaceCard(theme, metrics, 14f)
        setPadding(metrics.dp(16f), metrics.dp(14f), metrics.dp(16f), metrics.dp(14f))
    }

    private fun makeCardTitle(title: String): TextView = TextView(context).apply {
        text = title
        textSize = 14f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(theme.textPrimary)
        setPadding(0, 0, 0, metrics.dp(8f))
    }

    private fun makeKeyValueRow(
        parent: LinearLayout,
        key: String,
        initialValue: String,
        mono: Boolean = false
    ): TextView {
        val row = LinearLayout(context).apply {
            orientation = HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, metrics.dp(5f), 0, metrics.dp(5f))
        }
        row.addView(TextView(context).apply {
            text = key
            textSize = 12.5f
            setTextColor(theme.textSecondary)
        }, LayoutParams(0, -2, 1f))
        val valueView = TextView(context).apply {
            text = initialValue
            textSize = 12.5f
            if (mono) typeface = Typeface.MONOSPACE
            setTextColor(theme.textPrimary)
            maxLines = 1
            ellipsize = TextUtils.TruncateAt.MIDDLE
        }
        row.addView(valueView, LayoutParams(-2, -2))
        parent.addView(row, LayoutParams(-1, -2))
        return valueView
    }

    private fun makeSecBtn(label: String, onClick: () -> Unit): TextView = TextView(context).apply {
        text = label
        textSize = 12.5f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(theme.textPrimary)
        gravity = Gravity.CENTER
        isClickable = true
        isFocusable = true
        background = qdSecondaryButtonRipple(theme, metrics, 8f)
        setOnClickListener {
            it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            onClick()
        }
    }

    private fun makePrefLabel(title: String, topMarginDp: Float = 0f): TextView = TextView(context).apply {
        text = title
        textSize = 11.5f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(theme.textSecondary)
        setPadding(0, metrics.dp(topMarginDp), 0, metrics.dp(5f))
    }

    private fun makeSegmentedControl(
        options: List<Pair<String, String>>,
        onSelect: (String) -> Unit
    ): LinearLayout {
        val track = LinearLayout(context).apply {
            orientation = HORIZONTAL
            background = qdSegmentedTrackBg(theme, metrics)
            setPadding(metrics.dp(3f), metrics.dp(3f), metrics.dp(3f), metrics.dp(3f))
        }
        options.forEachIndexed { idx, (key, label) ->
            val btn = TextView(context).apply {
                text = label
                textSize = 12f
                gravity = Gravity.CENTER
                isClickable = true
                isFocusable = true
                setPadding(metrics.dp(6f), metrics.dp(7f), metrics.dp(6f), metrics.dp(7f))
                setOnClickListener {
                    it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                    onSelect(key)
                }
            }
            segButtons[key] = btn
            track.addView(btn, LayoutParams(0, -2, 1f).apply {
                if (idx > 0) marginStart = metrics.dp(2f)
            })
        }
        return track
    }

    private fun applySegStyle(key: String, selected: Boolean) {
        val btn = segButtons[key] ?: return
        btn.setTextColor(if (selected) theme.textPrimary else theme.textMuted)
        btn.typeface = if (selected) Typeface.DEFAULT_BOLD else Typeface.DEFAULT
        btn.background = qdRipple(
            if (selected) qdSegmentedActiveBg(theme, metrics) else null,
            theme,
            metrics.dpf(6f)
        )
    }
}
