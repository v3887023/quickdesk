package com.quickdesk.androiddev.home

import android.app.Dialog
import android.content.Context
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.ColorDrawable
import android.text.InputType
import android.view.Gravity
import android.view.HapticFeedbackConstants
import android.view.View
import android.view.Window
import android.view.WindowManager
import android.widget.CheckBox
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import android.widget.Toast
import com.quickdesk.androiddev.hud.UiMetrics
import com.quickdesk.androiddev.session.DeviceEntry
import com.quickdesk.androiddev.session.DeviceStore
import com.quickdesk.androiddev.session.RelaySettings
import com.quickdesk.androiddev.session.RelaySettingsStore
import com.quickdesk.androiddev.update.UpdateInfo
import kotlin.math.min

/**
 * Custom `.modal-card` dialogs matching QuickDesk Desktop (`ui/src/styles/forms.css`).
 */
internal object HomeDialogs {

    private fun buildModal(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        title: String,
        buildBody: (Dialog, LinearLayout) -> Unit,
        buildFooter: ((Dialog, LinearLayout) -> Unit)? = null
    ): Dialog {
        val dialog = Dialog(context)
        dialog.requestWindowFeature(Window.FEATURE_NO_TITLE)
        dialog.setCanceledOnTouchOutside(true)

        val card = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            background = qdSurfaceCard(theme, metrics, 16f)
            elevation = metrics.dpf(16f)
        }

        // .modal-head
        val head = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            setPadding(metrics.dp(20f), metrics.dp(15f), metrics.dp(14f), metrics.dp(15f))
        }
        head.addView(TextView(context).apply {
            text = title
            textSize = 15f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(theme.textPrimary)
        }, LinearLayout.LayoutParams(0, -2, 1f))

        val closeBtn = ImageView(context).apply {
            setImageDrawable(qdIcon(context, QdIcon.CLOSE, theme.textMuted))
            isClickable = true
            isFocusable = true
            setPadding(metrics.dp(6f), metrics.dp(6f), metrics.dp(6f), metrics.dp(6f))
            background = qdRipple(null, theme, metrics.dpf(8f))
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                dialog.dismiss()
            }
        }
        head.addView(closeBtn, LinearLayout.LayoutParams(metrics.dp(30f), metrics.dp(30f)))
        card.addView(head, LinearLayout.LayoutParams(-1, -2))
        card.addView(hairline(context, theme, metrics))

        // .modal-body
        val scroll = ScrollView(context)
        val body = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(metrics.dp(20f), metrics.dp(16f), metrics.dp(20f), metrics.dp(16f))
        }
        buildBody(dialog, body)
        scroll.addView(body, LinearLayout.LayoutParams(-1, -2))
        card.addView(scroll, LinearLayout.LayoutParams(-1, 0, 1f))

        // .modal-foot
        if (buildFooter != null) {
            card.addView(hairline(context, theme, metrics))
            val foot = LinearLayout(context).apply {
                orientation = LinearLayout.HORIZONTAL
                gravity = Gravity.END or Gravity.CENTER_VERTICAL
                setPadding(metrics.dp(20f), metrics.dp(12f), metrics.dp(20f), metrics.dp(12f))
            }
            buildFooter(dialog, foot)
            card.addView(foot, LinearLayout.LayoutParams(-1, -2))
        }

        dialog.setContentView(card)
        dialog.window?.apply {
            setBackgroundDrawable(ColorDrawable(Color.TRANSPARENT))
            setDimAmount(0.42f)
            addFlags(WindowManager.LayoutParams.FLAG_DIM_BEHIND)
            val screenW = context.resources.displayMetrics.widthPixels
            val targetW = min((screenW * 0.92f).toInt(), metrics.dp(440f))
            setLayout(targetW, WindowManager.LayoutParams.WRAP_CONTENT)
        }
        return dialog
    }

    fun showAddDeviceSheet(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        onRelayPair: () -> Unit,
        onDirectAdd: () -> Unit,
        onImportJson: () -> Unit,
        onClaimInvite: () -> Unit
    ) {
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "添加设备",
            buildBody = { dialog, body ->
                val items = listOf(
                    Triple(QdIcon.LINK, "中继配对连接" to "使用设备 ID 与 6 位配对码", onRelayPair),
                    Triple(QdIcon.LAN, "局域网直连 Windows" to "通过内网 IP 与端口直连", onDirectAdd),
                    Triple(QdIcon.IMPORT_FILE, "导入配置文件 (JSON)" to "从本地导入设备配置", onImportJson),
                    Triple(QdIcon.CLIPBOARD_PASTE, "粘贴邀请链接" to "领取一次性中继邀请", onClaimInvite)
                )
                items.forEachIndexed { idx, (icon, texts, action) ->
                    val row = makeActionRow(context, metrics, theme, icon, texts.first, texts.second, false) {
                        dialog.dismiss()
                        action()
                    }
                    body.addView(row, LinearLayout.LayoutParams(-1, -2).apply {
                        if (idx > 0) topMargin = metrics.dp(8f)
                    })
                }
            }
        ).show()
    }

    fun showDirectDeviceDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        onSave: (entry: DeviceEntry, connectNow: Boolean) -> Unit,
        onError: (String) -> Unit
    ) {
        lateinit var nameEdit: EditText
        lateinit var hostEdit: EditText
        lateinit var userEdit: EditText
        lateinit var passEdit: EditText
        lateinit var fpEdit: EditText

        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "添加局域网直连 Windows",
            buildBody = { _, body ->
                nameEdit = modalField(context, body, metrics, theme, "设备名称（可选）", "如 公司电脑", InputType.TYPE_CLASS_TEXT)
                hostEdit = modalField(context, body, metrics, theme, "Windows 地址", "地址 或 地址:端口", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI)
                userEdit = modalField(context, body, metrics, theme, "Windows 用户名", "如 admin", InputType.TYPE_CLASS_TEXT)
                passEdit = modalField(context, body, metrics, theme, "Windows 密码", "可留空", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD)
                fpEdit = modalField(context, body, metrics, theme, "RDP 证书指纹（可选）", "留空则首次连接时核对", InputType.TYPE_CLASS_TEXT, isLast = true)
            },
            buildFooter = { dialog, foot ->
                val saveAction = { connectNow: Boolean ->
                    try {
                        val entry = DeviceStore.createDirectEntry(
                            name = nameEdit.text.toString(),
                            hostInput = hostEdit.text.toString(),
                            username = userEdit.text.toString(),
                            password = passEdit.text.toString(),
                            fingerprintInput = fpEdit.text.toString()
                        )
                        dialog.dismiss()
                        onSave(entry, connectNow)
                    } catch (e: Exception) {
                        onError(e.message ?: "请检查直连配置参数")
                        dialog.dismiss()
                    }
                }
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makeSecBtn(context, metrics, theme, "仅保存") { saveAction(false) }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
                foot.addView(makePrimBtn(context, metrics, theme, "保存并连接") { saveAction(true) }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showInviteDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        onClaim: (String) -> Unit
    ) {
        lateinit var input: EditText
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "通过邀请链接添加",
            buildBody = { _, body ->
                input = modalField(
                    context, body, metrics, theme,
                    "邀请链接或口令",
                    "粘贴 quickdesk-invite://enroll/... 或口令",
                    InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                    singleLine = false,
                    isLast = true
                )
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "领取配置") {
                    dialog.dismiss()
                    onClaim(input.text.toString())
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showRelayServerDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        current: RelaySettings,
        onSave: (RelaySettings) -> Unit,
        onError: (String) -> Unit
    ) {
        lateinit var idEdit: EditText
        lateinit var relayEdit: EditText
        lateinit var keyEdit: EditText

        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "配置中继服务器",
            buildBody = { _, body ->
                idEdit = modalField(context, body, metrics, theme, "ID 服务器", "如 remote.galasports.com", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI).apply {
                    setText(current.idServer)
                }
                relayEdit = modalField(context, body, metrics, theme, "中继服务器（可留空）", "默认同 ID 服务器", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_URI).apply {
                    setText(current.relayServer)
                }
                keyEdit = modalField(context, body, metrics, theme, "服务器 Key", "Base64 公钥", InputType.TYPE_CLASS_TEXT, isLast = true).apply {
                    setText(current.serverKey)
                }
                val pasteBtn = makeSecBtn(context, metrics, theme, "粘贴配置串一键填入") {
                    showPasteConfigStringDialog(context, metrics, theme, onError) { id, relay, key ->
                        idEdit.setText(id)
                        relayEdit.setText(relay)
                        keyEdit.setText(key)
                    }
                }
                body.addView(pasteBtn, LinearLayout.LayoutParams(-1, metrics.dp(36f)).apply { topMargin = metrics.dp(10f) })
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "保存") {
                    val id = idEdit.text.toString().trim()
                    val relay = relayEdit.text.toString().trim().ifEmpty { id }
                    val key = keyEdit.text.toString().trim()
                    dialog.dismiss()
                    if (id.isEmpty() || key.isEmpty()) {
                        onError("ID 服务器和服务器 Key 不能为空")
                    } else {
                        onSave(current.copy(idServer = id, relayServer = relay, serverKey = key))
                    }
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showPasteConfigStringDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        onError: (String) -> Unit,
        onParsed: (idServer: String, relayServer: String, serverKey: String) -> Unit
    ) {
        lateinit var input: EditText
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "导入服务器配置串",
            buildBody = { _, body ->
                input = modalField(
                    context, body, metrics, theme,
                    "配置串",
                    "粘贴从桌面端或 RustDesk 导出的配置串",
                    InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE,
                    singleLine = false,
                    isLast = true
                )
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "解析并填入") {
                    runCatching { RelaySettingsStore.parseRustDeskConfigString(input.text.toString()) }
                        .onSuccess { (id, relay, key) ->
                            dialog.dismiss()
                            onParsed(id, relay, key)
                        }
                        .onFailure { err ->
                            dialog.dismiss()
                            onError(err.message ?: "无法解析配置串")
                        }
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showClientNameDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        currentName: String,
        onSave: (String) -> Unit
    ) {
        lateinit var input: EditText
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "修改本机名称",
            buildBody = { _, body ->
                input = modalField(context, body, metrics, theme, "本机显示名称", "如 Pixel 4", InputType.TYPE_CLASS_TEXT, isLast = true).apply {
                    setText(currentName)
                    setSelection(currentName.length)
                }
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "保存") {
                    val clean = input.text.toString().trim()
                    dialog.dismiss()
                    if (clean.isNotEmpty()) onSave(clean)
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showDeviceManageMenu(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        entry: DeviceEntry,
        onToggleProtocol: (nextProtocol: String) -> Unit,
        onUpdateCredentials: (name: String, username: String, password: String) -> Unit,
        onClearFingerprint: () -> Unit,
        onDelete: () -> Unit
    ) {
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = entry.name,
            buildBody = { dialog, body ->
                var hasRow = false
                if (entry.mode == DeviceEntry.MODE_RELAY && entry.os == DeviceEntry.OS_WINDOWS) {
                    val nextProto = if (entry.isQuickView()) DeviceEntry.PROTO_RDP else DeviceEntry.PROTO_QUICKVIEW
                    val title = if (entry.isQuickView()) "切换为 RDP 桌面模式" else "切换为 QuickView 模式"
                    val sub = if (entry.isQuickView()) "使用 Windows 原生 RDP 协议连接" else "60fps 低延迟硬解，支持直接解锁与免密码"
                    body.addView(makeActionRow(context, metrics, theme, QdIcon.MONITOR, title, sub, false) {
                        dialog.dismiss()
                        onToggleProtocol(nextProto)
                    })
                    hasRow = true
                }
                body.addView(makeActionRow(context, metrics, theme, QdIcon.EDIT, "编辑账号与名称", "修改备注名或 Windows 登录凭据", false) {
                    dialog.dismiss()
                    showEditCredentialsDialog(context, metrics, theme, entry, onUpdateCredentials)
                }, LinearLayout.LayoutParams(-1, -2).apply { if (hasRow) topMargin = metrics.dp(8f) })
                if (!entry.isQuickView()) {
                    body.addView(makeActionRow(context, metrics, theme, QdIcon.SHIELD, "清除已信任证书指纹", "下次连接时重新核对远端指纹", false) {
                        dialog.dismiss()
                        onClearFingerprint()
                    }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = metrics.dp(8f) })
                }
                body.addView(makeActionRow(context, metrics, theme, QdIcon.TRASH, "删除设备", "从本地设备列表中移除", true) {
                    dialog.dismiss()
                    showDeleteConfirmDialog(context, metrics, theme, entry.name, onDelete)
                }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = metrics.dp(8f) })
            }
        ).show()
    }

    fun showDeleteConfirmDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        deviceName: String,
        onConfirm: () -> Unit
    ) {
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "删除设备",
            buildBody = { _, body ->
                body.addView(TextView(context).apply {
                    text = "确定要从已保存列表中移除「$deviceName」吗？此操作无法撤销。"
                    textSize = 13f
                    setTextColor(theme.textSecondary)
                })
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makeDangerBtn(context, metrics, theme, "确认删除") {
                    dialog.dismiss()
                    onConfirm()
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showEditCredentialsDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        entry: DeviceEntry,
        onSave: (name: String, username: String, password: String) -> Unit
    ) {
        lateinit var nameEdit: EditText
        lateinit var userEdit: EditText
        lateinit var passEdit: EditText
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "Windows 登录凭据",
            buildBody = { _, body ->
                nameEdit = modalField(context, body, metrics, theme, "设备名称", "设备备注名", InputType.TYPE_CLASS_TEXT).apply {
                    setText(entry.name)
                }
                userEdit = modalField(context, body, metrics, theme, "Windows 用户名", "如 admin", InputType.TYPE_CLASS_TEXT).apply {
                    setText(entry.username)
                }
                passEdit = modalField(context, body, metrics, theme, "Windows 密码", "可留空", InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD, isLast = true).apply {
                    setText(entry.password)
                }
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "保存") {
                    dialog.dismiss()
                    onSave(nameEdit.text.toString(), userEdit.text.toString(), passEdit.text.toString())
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showQuickUnlockPasswordDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        deviceName: String,
        isMac: Boolean,
        onConfirm: (password: String, remember: Boolean) -> Unit
    ) {
        lateinit var passEdit: EditText
        lateinit var rememberCheck: CheckBox
        val targetLabel = if (isMac) "Mac 锁屏密码" else "Windows 锁屏密码"
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "输入登录密码",
            buildBody = { _, body ->
                body.addView(TextView(context).apply {
                    text = "用于「$deviceName」锁屏一键输入登录（$targetLabel）"
                    textSize = 13f
                    setTextColor(theme.textSecondary)
                }, LinearLayout.LayoutParams(-1, -2).apply { bottomMargin = metrics.dp(10f) })
                passEdit = modalField(
                    context,
                    body,
                    metrics,
                    theme,
                    targetLabel,
                    "请输入密码",
                    InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_VARIATION_PASSWORD,
                    isLast = true
                )
                rememberCheck = CheckBox(context).apply {
                    text = "记住密码（加密保存在本机）"
                    isChecked = true
                    textSize = 13f
                    setTextColor(theme.textSecondary)
                }
                body.addView(rememberCheck, LinearLayout.LayoutParams(-1, -2).apply {
                    topMargin = metrics.dp(10f)
                })
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "立即登录") {
                    val pwd = passEdit.text.toString()
                    if (pwd.isEmpty()) {
                        Toast.makeText(context, "请输入密码", Toast.LENGTH_SHORT).show()
                        return@makePrimBtn
                    }
                    val remember = rememberCheck.isChecked
                    dialog.dismiss()
                    onConfirm(pwd, remember)
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    fun showFingerprintVerifyDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        deviceName: String,
        fingerprintHex: String,
        onTrust: () -> Unit
    ) {
        val upper = fingerprintHex.uppercase()
        val line1 = if (upper.length >= 32) upper.substring(0, 32) else upper
        val line2 = if (upper.length > 32) upper.substring(32) else ""
        buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "核对远程设备证书",
            buildBody = { _, body ->
                body.addView(TextView(context).apply {
                    text = "首次连接「$deviceName」，请核对远端 Windows RDP 证书的 SHA-256 指纹："
                    textSize = 13f
                    setTextColor(theme.textSecondary)
                })
                body.addView(TextView(context).apply {
                    text = "$line1\n$line2"
                    textSize = 12f
                    typeface = Typeface.MONOSPACE
                    setTextColor(theme.textPrimary)
                    setPadding(metrics.dp(12f), metrics.dp(10f), metrics.dp(12f), metrics.dp(10f))
                    background = qdRounded(theme.bgSubtle, theme.borderHairline, metrics.dp(1f), metrics.dpf(8f))
                }, LinearLayout.LayoutParams(-1, -2).apply { topMargin = metrics.dp(10f) })
            },
            buildFooter = { dialog, foot ->
                foot.addView(makeSecBtn(context, metrics, theme, "取消") { dialog.dismiss() })
                foot.addView(makePrimBtn(context, metrics, theme, "信任并连接") {
                    dialog.dismiss()
                    onTrust()
                }, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply { marginStart = metrics.dp(8f) })
            }
        ).show()
    }

    private fun hairline(context: Context, theme: QdTheme, metrics: UiMetrics): View = View(context).apply {
        setBackgroundColor(theme.borderHairline)
        layoutParams = LinearLayout.LayoutParams(-1, metrics.dp(1f).coerceAtLeast(1))
    }

    private fun modalField(
        context: Context,
        parent: LinearLayout,
        metrics: UiMetrics,
        theme: QdTheme,
        label: String,
        hint: String,
        inputType: Int,
        singleLine: Boolean = true,
        isLast: Boolean = false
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
            isSingleLine = singleLine
            if (!singleLine) maxLines = 4
            textSize = 13.5f
            setTextColor(theme.textPrimary)
            setHintTextColor(theme.textMuted)
            setPadding(metrics.dp(11f), metrics.dp(9f), metrics.dp(11f), metrics.dp(9f))
            background = qdInputBg(theme, metrics)
        }.also {
            parent.addView(it, LinearLayout.LayoutParams(-1, if (singleLine) metrics.dp(38f) else -2).apply {
                if (!isLast) bottomMargin = metrics.dp(12f)
            })
        }
    }

    private fun makeActionRow(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        icon: QdIcon,
        title: String,
        subtitle: String,
        danger: Boolean,
        onClick: () -> Unit
    ): LinearLayout {
        val row = LinearLayout(context).apply {
            orientation = LinearLayout.HORIZONTAL
            gravity = Gravity.CENTER_VERTICAL
            isClickable = true
            isFocusable = true
            setPadding(metrics.dp(12f), metrics.dp(11f), metrics.dp(12f), metrics.dp(11f))
            background = qdRipple(
                qdRounded(
                    if (danger) theme.pillRoseBg else theme.bgSubtle,
                    theme.borderHairline,
                    metrics.dp(1f),
                    metrics.dpf(10f)
                ),
                theme,
                metrics.dpf(10f)
            )
            setOnClickListener {
                it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
                onClick()
            }
        }
        val fg = if (danger) theme.pillRoseFg else theme.textPrimary
        val iconView = ImageView(context).apply {
            setImageDrawable(qdIcon(context, icon, fg))
        }
        row.addView(iconView, LinearLayout.LayoutParams(metrics.dp(18f), metrics.dp(18f)))
        val textCol = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(metrics.dp(12f), 0, 0, 0)
        }
        textCol.addView(TextView(context).apply {
            text = title
            textSize = 13.5f
            typeface = Typeface.DEFAULT_BOLD
            setTextColor(fg)
        })
        textCol.addView(TextView(context).apply {
            text = subtitle
            textSize = 11.5f
            setTextColor(if (danger) theme.pillRoseFg else theme.textMuted)
        })
        row.addView(textCol, LinearLayout.LayoutParams(0, -2, 1f))
        return row
    }

    fun showUpdateDialog(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        info: UpdateInfo,
        onStartDownload: (
            onProgress: (downloadedBytes: Long, totalBytes: Long) -> Unit,
            onDone: (errorMessage: String?) -> Unit
        ) -> Unit
    ) {
        lateinit var progressBar: ProgressBar
        lateinit var statusText: TextView
        lateinit var downloadBtn: TextView
        lateinit var laterBtn: TextView
        var downloading = false

        val sizeLabel = if (info.assetSize > 0L) {
            String.format(java.util.Locale.US, " · %.1f MB", info.assetSize / (1024.0 * 1024.0))
        } else {
            ""
        }

        val dialog = buildModal(
            context = context,
            metrics = metrics,
            theme = theme,
            title = "发现新版本 v${info.latestVersion}",
            buildBody = { _, body ->
                body.addView(TextView(context).apply {
                    text = "当前版本 v${info.currentVersion} → 最新版本 v${info.latestVersion}$sizeLabel"
                    textSize = 13f
                    typeface = Typeface.DEFAULT_BOLD
                    setTextColor(theme.textPrimary)
                })
                if (info.releaseNotes.isNotBlank()) {
                    body.addView(TextView(context).apply {
                        text = info.releaseNotes
                        textSize = 12f
                        setTextColor(theme.textSecondary)
                        setPadding(0, metrics.dp(8f), 0, 0)
                    })
                }
                progressBar = ProgressBar(context, null, android.R.attr.progressBarStyleHorizontal).apply {
                    max = 100
                    progress = 0
                    visibility = View.GONE
                }
                body.addView(progressBar, LinearLayout.LayoutParams(-1, -2).apply {
                    topMargin = metrics.dp(12f)
                })
                statusText = TextView(context).apply {
                    text = ""
                    textSize = 12f
                    setTextColor(theme.textSecondary)
                    visibility = View.GONE
                    setPadding(0, metrics.dp(6f), 0, 0)
                }
                body.addView(statusText)
            },
            buildFooter = { d, footer ->
                laterBtn = makeSecBtn(context, metrics, theme, "稍后再说") {
                    if (!downloading) d.dismiss()
                }
                downloadBtn = makePrimBtn(context, metrics, theme, "立即下载更新") {
                    if (downloading) return@makePrimBtn
                    downloading = true
                    d.setCancelable(false)
                    laterBtn.isEnabled = false
                    laterBtn.alpha = 0.5f
                    downloadBtn.isEnabled = false
                    downloadBtn.text = "正在下载…"
                    progressBar.visibility = View.VISIBLE
                    progressBar.isIndeterminate = info.assetSize <= 0L
                    statusText.visibility = View.VISIBLE
                    statusText.setTextColor(theme.textSecondary)
                    statusText.text = "正在连接下载源…"

                    onStartDownload(
                        { downloaded, total ->
                            progressBar.post {
                                if (total > 0L) {
                                    progressBar.isIndeterminate = false
                                    val pct = ((downloaded * 100L) / total).toInt().coerceIn(0, 100)
                                    progressBar.progress = pct
                                    statusText.text = String.format(
                                        java.util.Locale.US,
                                        "已下载 %.1f / %.1f MB (%d%%)",
                                        downloaded / (1024.0 * 1024.0),
                                        total / (1024.0 * 1024.0),
                                        pct
                                    )
                                } else {
                                    progressBar.isIndeterminate = true
                                    statusText.text = String.format(
                                        java.util.Locale.US,
                                        "已下载 %.1f MB",
                                        downloaded / (1024.0 * 1024.0)
                                    )
                                }
                            }
                        },
                        { err ->
                            statusText.post {
                                downloading = false
                                d.setCancelable(true)
                                laterBtn.isEnabled = true
                                laterBtn.alpha = 1f
                                downloadBtn.isEnabled = true
                                if (err == null) {
                                    d.dismiss()
                                } else {
                                    downloadBtn.text = "重试下载"
                                    statusText.setTextColor(theme.pillRoseFg)
                                    statusText.text = err
                                }
                            }
                        }
                    )
                }
                footer.addView(laterBtn, LinearLayout.LayoutParams(-2, metrics.dp(34f)))
                footer.addView(downloadBtn, LinearLayout.LayoutParams(-2, metrics.dp(34f)).apply {
                    marginStart = metrics.dp(8f)
                })
            }
        )
        dialog.show()
    }

    private fun makePrimBtn(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        label: String,
        onClick: () -> Unit
    ): TextView = TextView(context).apply {
        text = label
        textSize = 12.5f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(theme.btnPrimaryFg)
        gravity = Gravity.CENTER
        isClickable = true
        isFocusable = true
        setPadding(metrics.dp(14f), 0, metrics.dp(14f), 0)
        minimumHeight = metrics.dp(34f)
        background = qdPrimaryButtonRipple(theme, metrics, 8f)
        setOnClickListener {
            it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            onClick()
        }
    }

    private fun makeSecBtn(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        label: String,
        onClick: () -> Unit
    ): TextView = TextView(context).apply {
        text = label
        textSize = 12.5f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(theme.textPrimary)
        gravity = Gravity.CENTER
        isClickable = true
        isFocusable = true
        setPadding(metrics.dp(14f), 0, metrics.dp(14f), 0)
        minimumHeight = metrics.dp(34f)
        background = qdSecondaryButtonRipple(theme, metrics, 8f)
        setOnClickListener {
            it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            onClick()
        }
    }

    private fun makeDangerBtn(
        context: Context,
        metrics: UiMetrics,
        theme: QdTheme,
        label: String,
        onClick: () -> Unit
    ): TextView = TextView(context).apply {
        text = label
        textSize = 12.5f
        typeface = Typeface.DEFAULT_BOLD
        setTextColor(theme.pillRoseFg)
        gravity = Gravity.CENTER
        isClickable = true
        isFocusable = true
        setPadding(metrics.dp(14f), 0, metrics.dp(14f), 0)
        minimumHeight = metrics.dp(34f)
        background = qdDangerSoftRipple(theme, metrics, 8f)
        setOnClickListener {
            it.performHapticFeedback(HapticFeedbackConstants.CLOCK_TICK)
            onClick()
        }
    }
}
