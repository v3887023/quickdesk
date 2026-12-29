import AppKit
import ApplicationServices
import AVFoundation
import CryptoKit
import UniformTypeIdentifiers

final class QuickDeskLauncher: NSObject, NSApplicationDelegate {
    private let workspace = NSWindow(
        contentRect: NSRect(x: 0, y: 0, width: 520, height: 485),
        styleMask: [.titled, .closable, .miniaturizable],
        backing: .buffered,
        defer: false
    )

    // Host (controlled) UI
    private let hostEnabled = NSButton(
        checkboxWithTitle: "允许远程控制这台 Mac（中继 + 局域网）",
        target: nil,
        action: nil
    )
    private let launchAtLogin = NSButton(
        checkboxWithTitle: "登录 macOS 时自动启动 QuickDesk",
        target: nil,
        action: nil
    )
    private let hostStatusLabel = NSTextField(labelWithString: "未开启被控")
    private let screenPermLabel = NSTextField(labelWithString: "录屏检查中")
    private let screenPermBtn = NSButton(title: "去授权", target: nil, action: nil)
    private let axPermLabel = NSTextField(labelWithString: "辅助功能检查中")
    private let axPermBtn = NSButton(title: "去授权", target: nil, action: nil)
    private let hostIdValue = NSTextField(labelWithString: "-")
    private let copyIdBtn = NSButton(title: "复制 ID", target: nil, action: nil)
    private let pairCodeValue = NSTextField(labelWithString: "------")
    private let genPairBtn = NSButton(title: "生成配对码", target: nil, action: nil)
    private let copyPairBtn = NSButton(title: "复制配对信息", target: nil, action: nil)
    private let bitratePopup = NSPopUpButton()
    private let serverBtn = NSButton(title: "中继服务器设置…", target: nil, action: nil)
    private let trustedBtn = NSButton(title: "已信任设备 (0)…", target: nil, action: nil)

    // Outbound (controller) UI
    private let address = NSTextField()
    private let system = NSPopUpButton()
    private let audio = NSButton(checkboxWithTitle: "系统声音", target: nil, action: nil)
    private let microphone = NSButton(checkboxWithTitle: "回传麦克风", target: nil, action: nil)
    private let retina = NSButton(checkboxWithTitle: "Retina", target: nil, action: nil)

    private let upgradeMarker: String?
    private var viewer: Viewer?
    private var rdp: Process?

    private var statusItem: NSStatusItem?
    private var permTimer: Timer?
    private var permPromptedOnLaunch = false
    private var lastAgentOnline = false
    private var lastSessionCount = 0
    private var agentProcess: Process?
    private var agentStdin: FileHandle?
    private var agentHostId: String = ""
    private var agentHostname: String = ""
    private var agentPairCode: String?
    private var agentServer: (id: String, relay: String, key: String) = ("", "", "")
    private var agentTrusted: [(name: String, publicKey: String)] = []
    private var agentBitrateKbps: Int = 0

    private let bitrateChoices: [(title: String, kbps: Int)] = [
        ("自动（直连原画 / 中继省流）", 0),
        ("流畅 · 4 Mbps", 4000),
        ("高清 · 8 Mbps", 8000),
        ("超清 · 16 Mbps", 16000),
        ("原画 · 28 Mbps", 28000),
    ]

    init(upgradeMarker: String?) {
        self.upgradeMarker = upgradeMarker
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        workspace.title = "QuickDesk"
        workspace.isReleasedWhenClosed = false

        hostEnabled.target = self
        hostEnabled.action = #selector(setHostEnabled)
        hostEnabled.state = UserDefaults.standard.bool(forKey: "HostEnabled") ? .on : .off

        launchAtLogin.target = self
        launchAtLogin.action = #selector(toggleLaunchAtLogin)
        launchAtLogin.state = FileManager.default.fileExists(atPath: launchAgentURL().path) ? .on : .off

        hostStatusLabel.textColor = .secondaryLabelColor
        hostStatusLabel.font = NSFont.systemFont(ofSize: 12)

        screenPermLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        screenPermBtn.target = self
        screenPermBtn.action = #selector(requestScreenPermission)
        screenPermBtn.bezelStyle = .rounded
        screenPermBtn.controlSize = .small

        axPermLabel.font = NSFont.systemFont(ofSize: 12, weight: .medium)
        axPermBtn.target = self
        axPermBtn.action = #selector(requestAccessibilityPermission)
        axPermBtn.bezelStyle = .rounded
        axPermBtn.controlSize = .small

        hostIdValue.isSelectable = true
        hostIdValue.font = NSFont.monospacedSystemFont(ofSize: 13, weight: .medium)
        copyIdBtn.target = self
        copyIdBtn.action = #selector(copyHostId)
        copyIdBtn.isEnabled = false

        pairCodeValue.isSelectable = true
        pairCodeValue.font = NSFont.monospacedSystemFont(ofSize: 15, weight: .bold)
        genPairBtn.target = self
        genPairBtn.action = #selector(generatePairCode)
        genPairBtn.isEnabled = false
        copyPairBtn.target = self
        copyPairBtn.action = #selector(copyPairInfo)
        copyPairBtn.isEnabled = false

        for item in bitrateChoices {
            bitratePopup.addItem(withTitle: item.title)
        }
        bitratePopup.selectItem(at: 0)
        bitratePopup.target = self
        bitratePopup.action = #selector(changeBitrate)
        bitratePopup.isEnabled = false

        serverBtn.target = self
        serverBtn.action = #selector(configureServer)
        serverBtn.isEnabled = false

        trustedBtn.target = self
        trustedBtn.action = #selector(manageTrustedClients)
        trustedBtn.isEnabled = false

        let hostHeader = NSTextField(labelWithString: "本机被控（中继配对 / 局域网）")
        hostHeader.font = NSFont.systemFont(ofSize: 13, weight: .semibold)
        let permRow = NSStackView(views: [
            NSTextField(labelWithString: "系统权限:"),
            screenPermLabel,
            screenPermBtn,
            axPermLabel,
            axPermBtn,
        ])
        permRow.spacing = 8
        let idRow = NSStackView(views: [NSTextField(labelWithString: "设备 ID:"), hostIdValue, copyIdBtn])
        idRow.spacing = 8
        let pairRow = NSStackView(views: [NSTextField(labelWithString: "配对码:"), pairCodeValue, genPairBtn, copyPairBtn])
        pairRow.spacing = 8
        let hostActionRow = NSStackView(views: [NSTextField(labelWithString: "编码码率:"), bitratePopup, serverBtn, trustedBtn])
        hostActionRow.spacing = 8

        let divider = NSBox()
        divider.boxType = .separator
        divider.widthAnchor.constraint(equalToConstant: 468).isActive = true

        let outHeader = NSTextField(labelWithString: "主动连接其他设备（局域网）")
        outHeader.font = NSFont.systemFont(ofSize: 13, weight: .semibold)
        address.placeholderString = "IP 地址或 SSH 主机名"
        address.widthAnchor.constraint(equalToConstant: 235).isActive = true
        system.addItems(withTitles: ["Mac", "Windows"])
        let connect = NSButton(title: "连接", target: self, action: #selector(connect))
        connect.keyEquivalent = "\r"
        microphone.target = self
        microphone.action = #selector(requestMicrophone)
        let update = NSButton(title: "安装新版…", target: self, action: #selector(installUpdate))
        let target = NSStackView(views: [system, address, connect])
        let media = NSStackView(views: [NSTextField(labelWithString: "Mac 连接:"), audio, microphone, retina])
        let footerRow = NSStackView(views: [update])

        let stack = NSStackView(views: [
            hostHeader,
            hostEnabled,
            launchAtLogin,
            hostStatusLabel,
            permRow,
            idRow,
            pairRow,
            hostActionRow,
            divider,
            outHeader,
            target,
            media,
            footerRow,
        ])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 12
        stack.translatesAutoresizingMaskIntoConstraints = false

        let container = NSView()
        container.addSubview(stack)
        workspace.contentView = container
        NSLayoutConstraint.activate([
            stack.leadingAnchor.constraint(equalTo: container.leadingAnchor, constant: 24),
            stack.trailingAnchor.constraint(lessThanOrEqualTo: container.trailingAnchor, constant: -24),
            stack.topAnchor.constraint(equalTo: container.topAnchor, constant: 20),
        ])
        workspace.center()
        workspace.makeKeyAndOrderFront(nil)

        if let upgradeMarker {
            try? Data("ready\n".utf8).write(to: URL(fileURLWithPath: upgradeMarker), options: .withoutOverwriting)
        }

        refreshPermissions()
        permTimer = Timer.scheduledTimer(withTimeInterval: 1.5, repeats: true) { [weak self] _ in
            self?.refreshPermissions()
        }

        if hostEnabled.state == .on {
            ensureStatusItem()
            startHostAgent()
            if (!CGPreflightScreenCaptureAccess() || !AXIsProcessTrusted()) && !permPromptedOnLaunch {
                permPromptedOnLaunch = true
                DispatchQueue.main.asyncAfter(deadline: .now() + 0.8) { [weak self] in
                    self?.promptMissingPermissionsIfNeeded(bringWindowFront: true)
                }
            }
        }
    }

    func applicationShouldHandleReopen(_ sender: NSApplication, hasVisibleWindows flag: Bool) -> Bool {
        if viewer == nil && rdp == nil { workspace.makeKeyAndOrderFront(nil) }
        return true
    }

    func applicationShouldTerminateAfterLastWindowClosed(_ sender: NSApplication) -> Bool {
        return !UserDefaults.standard.bool(forKey: "HostEnabled")
    }

    func applicationWillTerminate(_ notification: Notification) {
        permTimer?.invalidate()
        permTimer = nil
        stopHostAgent()
        viewer?.transport.stop()
        if let rdp, rdp.isRunning { rdp.terminate() }
    }

    private func ensureStatusItem() {
        if statusItem != nil { return }
        let item = NSStatusBar.system.statusItem(withLength: NSStatusItem.variableLength)
        item.button?.title = "QuickDesk"
        let menu = NSMenu()
        menu.addItem(withTitle: "打开 QuickDesk 主窗口", action: #selector(showMainWindow), keyEquivalent: "")
        menu.addItem(withTitle: "生成 6 位配对码", action: #selector(generatePairCode), keyEquivalent: "")
        menu.addItem(withTitle: "检查并授予录屏/辅助功能权限…", action: #selector(openPermissionGuide), keyEquivalent: "")
        menu.addItem(.separator())
        menu.addItem(withTitle: "退出 QuickDesk", action: #selector(NSApplication.terminate(_:)), keyEquivalent: "q")
        for mi in menu.items where mi.action == #selector(showMainWindow) || mi.action == #selector(generatePairCode) || mi.action == #selector(openPermissionGuide) {
            mi.target = self
        }
        item.menu = menu
        statusItem = item
    }

    private func removeStatusItem() {
        if let item = statusItem {
            NSStatusBar.system.removeStatusItem(item)
            statusItem = nil
        }
    }

    @objc private func showMainWindow() {
        NSApp.activate(ignoringOtherApps: true)
        workspace.makeKeyAndOrderFront(nil)
    }

    private func launchAgentURL() -> URL {
        FileManager.default.homeDirectoryForCurrentUser
            .appendingPathComponent("Library/LaunchAgents/com.quickdesk.app.macos.plist")
    }

    @objc private func toggleLaunchAtLogin() {
        let url = launchAgentURL()
        if launchAtLogin.state == .on {
            let dir = url.deletingLastPathComponent()
            try? FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            let plist: [String: Any] = [
                "Label": "com.quickdesk.app.macos",
                "ProgramArguments": ["/usr/bin/open", "-g", Bundle.main.bundlePath],
                "RunAtLoad": true,
            ]
            if let data = try? PropertyListSerialization.data(fromPropertyList: plist, format: .xml, options: 0) {
                try? data.write(to: url, options: .atomic)
            }
        } else {
            try? FileManager.default.removeItem(at: url)
        }
        launchAtLogin.state = FileManager.default.fileExists(atPath: url.path) ? .on : .off
    }

    @objc private func setHostEnabled() {
        let enabled = hostEnabled.state == .on
        UserDefaults.standard.set(enabled, forKey: "HostEnabled")
        if enabled {
            ensureStatusItem()
            startHostAgent()
            refreshPermissions()
            promptMissingPermissionsIfNeeded(bringWindowFront: false)
        } else {
            stopHostAgent()
            removeStatusItem()
            refreshPermissions()
        }
    }

    private func refreshPermissions() {
        let screenOk = CGPreflightScreenCaptureAccess()
        let axOk = AXIsProcessTrusted()

        screenPermLabel.stringValue = screenOk ? "录屏 ✓" : "录屏 未授权"
        screenPermLabel.textColor = screenOk ? .systemGreen : .systemOrange
        screenPermBtn.isHidden = screenOk

        axPermLabel.stringValue = axOk ? "辅助功能 ✓" : "辅助功能 未授权"
        axPermLabel.textColor = axOk ? .systemGreen : .systemOrange
        axPermBtn.isHidden = axOk

        if lastSessionCount > 0 {
            statusItem?.button?.title = "● QuickDesk"
        } else if hostEnabled.state == .on && (!screenOk || !axOk) {
            statusItem?.button?.title = "⚠ QuickDesk"
        } else {
            statusItem?.button?.title = "QuickDesk"
        }
    }

    private func openPrivacyPane(_ anchor: String) {
        if let url = URL(string: "x-apple.systempreferences:com.apple.preference.security?\(anchor)") {
            NSWorkspace.shared.open(url)
        }
    }

    @objc private func requestScreenPermission() {
        _ = CGRequestScreenCaptureAccess()
        openPrivacyPane("Privacy_ScreenCapture")
    }

    @objc private func requestAccessibilityPermission() {
        let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        _ = AXIsProcessTrustedWithOptions([key: true] as CFDictionary)
        openPrivacyPane("Privacy_Accessibility")
    }

    @objc private func openPermissionGuide() {
        promptMissingPermissionsIfNeeded(bringWindowFront: true, showAlreadyGrantedHint: true)
    }

    private func promptMissingPermissionsIfNeeded(bringWindowFront: Bool, showAlreadyGrantedHint: Bool = false) {
        let screenOk = CGPreflightScreenCaptureAccess()
        let axOk = AXIsProcessTrusted()
        if screenOk && axOk {
            if showAlreadyGrantedHint {
                let alert = NSAlert()
                alert.messageText = "系统权限已就绪"
                alert.informativeText = "录屏与辅助功能权限均已开启，可以正常被远程控制。"
                alert.addButton(withTitle: "好的")
                alert.runModal()
            }
            return
        }
        if !screenOk {
            _ = CGRequestScreenCaptureAccess()
        }
        if !axOk {
            let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
            _ = AXIsProcessTrustedWithOptions([key: true] as CFDictionary)
        }
        if bringWindowFront {
            NSApp.activate(ignoringOtherApps: true)
            workspace.makeKeyAndOrderFront(nil)
        }
        var missing: [String] = []
        if !screenOk { missing.append("• 录屏与系统录音（用于远程查看画面）") }
        if !axOk { missing.append("• 辅助功能（用于远程鼠标与键盘控制）") }
        let alert = NSAlert()
        alert.messageText = "需要授予 QuickDesk 系统权限"
        alert.informativeText = "检测到以下权限尚未开启，已自动将 QuickDesk 加入系统授权列表：\n\n"
            + missing.joined(separator: "\n")
            + "\n\n点击下方按钮直达系统设置开启开关即可。"
        if !screenOk {
            alert.addButton(withTitle: "打开录屏设置")
        }
        if !axOk {
            alert.addButton(withTitle: "打开辅助功能设置")
        }
        alert.addButton(withTitle: "稍后再说")
        let resp = alert.runModal()
        if !screenOk && !axOk {
            if resp == .alertFirstButtonReturn {
                openPrivacyPane("Privacy_ScreenCapture")
            } else if resp == .alertSecondButtonReturn {
                openPrivacyPane("Privacy_Accessibility")
            }
        } else if !screenOk && resp == .alertFirstButtonReturn {
            openPrivacyPane("Privacy_ScreenCapture")
        } else if !axOk && resp == .alertFirstButtonReturn {
            openPrivacyPane("Privacy_Accessibility")
        }
    }

    private func startHostAgent() {
        if agentProcess?.isRunning == true { return }
        let helper = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/quickdesk-mac-agent")
        guard FileManager.default.isExecutableFile(atPath: helper.path) else {
            hostStatusLabel.stringValue = "缺少 quickdesk-mac-agent 组件"
            return
        }
        let proc = Process()
        proc.executableURL = helper
        let stdinPipe = Pipe()
        let stdoutPipe = Pipe()
        proc.standardInput = stdinPipe
        proc.standardOutput = stdoutPipe
        proc.standardError = FileHandle.nullDevice
        proc.terminationHandler = { [weak self] _ in
            DispatchQueue.main.async {
                guard let self else { return }
                self.agentProcess = nil
                self.agentStdin = nil
                self.setHostControlsEnabled(false)
                if UserDefaults.standard.bool(forKey: "HostEnabled") {
                    self.hostStatusLabel.stringValue = "被控服务已停止"
                } else {
                    self.hostStatusLabel.stringValue = "未开启被控"
                }
            }
        }
        do {
            try proc.run()
            agentProcess = proc
            agentStdin = stdinPipe.fileHandleForWriting
            setHostControlsEnabled(true)
            hostStatusLabel.stringValue = "正在启动中继服务…"
            readAgentOutput(stdoutPipe.fileHandleForReading)
            sendAgentCommand(["cmd": "get_state"])
        } catch {
            hostStatusLabel.stringValue = "启动被控服务失败：\(error.localizedDescription)"
        }
    }

    private func stopHostAgent() {
        if agentProcess?.isRunning == true {
            sendAgentCommand(["cmd": "quit"])
            agentProcess?.terminate()
        }
        agentProcess = nil
        agentStdin = nil
        setHostControlsEnabled(false)
        hostStatusLabel.stringValue = "未开启被控"
    }

    private func setHostControlsEnabled(_ enabled: Bool) {
        copyIdBtn.isEnabled = enabled
        genPairBtn.isEnabled = enabled
        bitratePopup.isEnabled = enabled
        serverBtn.isEnabled = enabled
        trustedBtn.isEnabled = enabled
        if !enabled {
            copyPairBtn.isEnabled = false
        }
    }

    private func sendAgentCommand(_ payload: [String: Any]) {
        guard let stdin = agentStdin,
              let data = try? JSONSerialization.data(withJSONObject: payload),
              var line = String(data: data, encoding: .utf8) else { return }
        line.append("\n")
        if let bytes = line.data(using: .utf8) {
            try? stdin.write(contentsOf: bytes)
        }
    }

    private func readAgentOutput(_ handle: FileHandle) {
        DispatchQueue.global(qos: .utility).async { [weak self] in
            var buffer = Data()
            while true {
                let chunk = handle.availableData
                if chunk.isEmpty { break }
                buffer.append(chunk)
                while let newline = buffer.firstIndex(of: 0x0A) {
                    let lineData = buffer.subdata(in: buffer.startIndex..<newline)
                    buffer.removeSubrange(buffer.startIndex...newline)
                    if let obj = try? JSONSerialization.jsonObject(with: lineData) as? [String: Any] {
                        DispatchQueue.main.async {
                            self?.handleAgentEvent(obj)
                        }
                    }
                }
            }
        }
    }

    private func handleAgentEvent(_ obj: [String: Any]) {
        guard let event = obj["event"] as? String else { return }
        if event == "state" {
            let online = obj["online"] as? Bool ?? false
            let status = obj["status"] as? String ?? ""
            let hostId = obj["host_id"] as? String ?? ""
            let hostname = obj["hostname"] as? String ?? ""
            let pairCode = obj["pair_code"] as? String
            let pairTtl = obj["pair_ttl_secs"] as? Int ?? 0
            let kbps = obj["bitrate_kbps"] as? Int ?? 18000
            let sessions = (obj["active_sessions"] as? [[String: Any]]) ?? []

            agentHostId = hostId
            agentHostname = hostname
            agentPairCode = pairCode
            agentBitrateKbps = kbps

            if let srv = obj["server"] as? [String: Any] {
                agentServer = (
                    srv["id_server"] as? String ?? "",
                    srv["relay_server"] as? String ?? "",
                    srv["key"] as? String ?? ""
                )
            }
            if let list = obj["trusted_clients"] as? [[String: Any]] {
                agentTrusted = list.compactMap { item in
                    guard let pk = item["public_key"] as? String else { return nil }
                    let name = item["name"] as? String ?? "主控设备"
                    return (name, pk)
                }
            }

            hostIdValue.stringValue = hostId.isEmpty ? "-" : hostId
            if let code = pairCode, !code.isEmpty {
                pairCodeValue.stringValue = "\(code)  (\(pairTtl)s)"
                copyPairBtn.isEnabled = true
            } else {
                pairCodeValue.stringValue = "未生成"
                copyPairBtn.isEnabled = false
            }

            if let idx = bitrateChoices.firstIndex(where: { $0.kbps == kbps }) {
                bitratePopup.selectItem(at: idx)
            }
            trustedBtn.title = "已信任设备 (\(agentTrusted.count))…"

            lastSessionCount = sessions.count
            lastAgentOnline = online
            if !sessions.isEmpty {
                hostStatusLabel.stringValue = "● 正在被远程控制（\(sessions.count) 个会话）"
                hostStatusLabel.textColor = .systemGreen
            } else if online {
                hostStatusLabel.stringValue = "在线 · \(status)"
                hostStatusLabel.textColor = .systemGreen
            } else {
                hostStatusLabel.stringValue = status.isEmpty ? "离线" : status
                hostStatusLabel.textColor = .secondaryLabelColor
            }
            refreshPermissions()
        }
    }

    @objc private func copyHostId() {
        guard !agentHostId.isEmpty else { return }
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(agentHostId, forType: .string)
    }

    @objc private func generatePairCode() {
        sendAgentCommand(["cmd": "generate_pair_code"])
    }

    @objc private func copyPairInfo() {
        guard !agentHostId.isEmpty, let code = agentPairCode, !code.isEmpty else { return }
        let text = "QD-\(agentHostId)-\(code)"
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    @objc private func changeBitrate() {
        let idx = bitratePopup.indexOfSelectedItem
        guard idx >= 0, idx < bitrateChoices.count else { return }
        sendAgentCommand(["cmd": "set_bitrate", "bitrate_kbps": bitrateChoices[idx].kbps])
    }

    @objc private func configureServer() {
        let alert = NSAlert()
        alert.messageText = "中继服务器设置"
        alert.informativeText = "填写与 Windows / Android 端一致的 QuickDesk 中继服务器地址和 Key，或直接导入 quickdesk.json。"

        let idField = NSTextField(string: agentServer.id)
        idField.placeholderString = "ID 服务器 (例如 1.2.3.4:21116)"
        let relayField = NSTextField(string: agentServer.relay)
        relayField.placeholderString = "中继服务器 (可留空自动推导 21117)"
        let keyField = NSTextField(string: agentServer.key)
        keyField.placeholderString = "服务器公钥 Key"
        for f in [idField, relayField, keyField] {
            f.widthAnchor.constraint(equalToConstant: 360).isActive = true
        }
        let stack = NSStackView(views: [idField, relayField, keyField])
        stack.orientation = .vertical
        stack.alignment = .leading
        stack.spacing = 8
        stack.frame = NSRect(x: 0, y: 0, width: 360, height: 86)
        alert.accessoryView = stack

        alert.addButton(withTitle: "保存")
        alert.addButton(withTitle: "导入 quickdesk.json…")
        alert.addButton(withTitle: "取消")
        let res = alert.runModal()
        if res == .alertFirstButtonReturn {
            sendAgentCommand([
                "cmd": "set_server",
                "id_server": idField.stringValue,
                "relay_server": relayField.stringValue,
                "key": keyField.stringValue,
            ])
        } else if res == .alertSecondButtonReturn {
            let panel = NSOpenPanel()
            panel.message = "选择导出的 quickdesk.json 配置文件"
            panel.allowedContentTypes = [.json]
            if panel.runModal() == .OK, let url = panel.url {
                sendAgentCommand(["cmd": "import_quickdesk_config", "path": url.path])
            }
        }
    }

    @objc private func manageTrustedClients() {
        if agentTrusted.isEmpty {
            show("当前还没有已信任的主控设备。请在控制端输入本机设备 ID 与 6 位配对码进行配对。")
            return
        }
        let alert = NSAlert()
        alert.messageText = "已信任的主控设备"
        alert.informativeText = "选择设备后可移除信任授权："
        let popup = NSPopUpButton(frame: NSRect(x: 0, y: 0, width: 320, height: 28), pullsDown: false)
        for item in agentTrusted {
            let shortPk = String(item.publicKey.prefix(12))
            popup.addItem(withTitle: "\(item.name) (\(shortPk)…)")
        }
        alert.accessoryView = popup
        alert.addButton(withTitle: "移除选中信任")
        alert.addButton(withTitle: "关闭")
        if alert.runModal() == .alertFirstButtonReturn {
            let idx = popup.indexOfSelectedItem
            if idx >= 0 && idx < agentTrusted.count {
                sendAgentCommand(["cmd": "revoke_client", "public_key": agentTrusted[idx].publicKey])
            }
        }
    }

    @objc private func requestMicrophone() {
        guard microphone.state == .on else { return }
        AVCaptureDevice.requestAccess(for: .audio) { allowed in
            if !allowed {
                DispatchQueue.main.async {
                    self.microphone.state = .off
                    self.show("请在「隐私与安全性 → 麦克风」中检查 QuickDesk 的权限。")
                }
            }
        }
    }

    @objc private func installUpdate() {
        let installed = Bundle.main.bundleURL
        if let id = Bundle.main.bundleIdentifier,
           NSRunningApplication.runningApplications(withBundleIdentifier: id).count > 1 {
            show("请结束这台 Mac 上正在运行的 QuickDesk 共享或连接后再升级。")
            return
        }
        let picker = NSOpenPanel()
        picker.message = "选择解压后的新版 QuickDesk.app"
        picker.allowedContentTypes = [.applicationBundle]
        guard picker.runModal() == .OK, let candidate = picker.url else { return }
        let helper = installed.appendingPathComponent("Contents/Helpers/QuickDeskUpgrade")
        let check = Process()
        let errors = Pipe()
        check.executableURL = helper
        check.arguments = ["--check", installed.path, candidate.path]
        check.standardError = errors
        do {
            try check.run()
            check.waitUntilExit()
            guard check.terminationStatus == 0 else {
                let message = String(decoding: errors.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                show(message.trimmingCharacters(in: .whitespacesAndNewlines))
                return
            }
            let apply = Process()
            let ready = Pipe()
            let failure = Pipe()
            apply.executableURL = helper
            apply.arguments = ["--apply", installed.path, candidate.path, String(ProcessInfo.processInfo.processIdentifier)]
            apply.standardOutput = ready
            apply.standardError = failure
            try apply.run()
            if ready.fileHandleForReading.readData(ofLength: 1) == Data([1]) {
                NSApp.terminate(nil)
            } else {
                let error = String(decoding: failure.fileHandleForReading.readDataToEndOfFile(), as: UTF8.self)
                show(error.trimmingCharacters(in: .whitespacesAndNewlines))
            }
        } catch {
            show("无法启动 QuickDesk 升级组件。")
        }
    }

    @objc private func connect() {
        let value = address.stringValue.trimmingCharacters(in: .whitespacesAndNewlines)
        let windows = system.indexOfSelectedItem == 1
        let target = windows ? value.split(separator: ":", omittingEmptySubsequences: false).map(String.init) : [value]
        let port = target.count == 2 ? UInt16(target[1]) : 3389
        guard let host = target.first,
              host.range(of: "^[A-Za-z0-9][A-Za-z0-9.\\-]*$", options: .regularExpression) != nil else {
            show("请输入有效的 IP 地址或主机名。")
            return
        }
        if windows {
            guard target.count <= 2, let port, port != 0 else {
                show("请输入有效的 Windows RDP 端口。")
                return
            }
            connectWindows(host, port: port)
            return
        }
        guard let url = Bundle.main.url(forResource: "quickview-start", withExtension: "sh"),
              let script = try? String(contentsOf: url, encoding: .utf8) else {
            show("安装包缺少 Mac 连接组件。")
            return
        }
        let connection = Viewer(host: host, script: script, app: nil,
                                systemAudio: audio.state == .on, microphone: microphone.state == .on,
                                retina: retina.state == .on)
        connection.onClose = { [weak self, weak connection] error in
            guard let self else { return }
            connection?.transport.stop()
            connection?.window?.orderOut(nil)
            self.viewer = nil
            self.workspace.makeKeyAndOrderFront(nil)
            if let error {
                switch error {
                case ViewerError.hostDisabled: self.show("请在被控 Mac 的 QuickDesk 中启用被控。")
                case ViewerError.hostPermissions: self.show("请在被控 Mac 上为 QuickDesk 授权录屏及辅助功能。")
                case ViewerError.hostMissing: self.show("被控 Mac 上没有找到 QuickDesk。")
                default: self.show("Mac 连接结束，请检查 SSH 登录和连接状态。")
                }
            }
        }
        viewer = connection
        workspace.orderOut(nil)
        connection.applicationDidFinishLaunching(Notification(name: NSApplication.didFinishLaunchingNotification))
    }

    private func connectWindows(_ host: String, port: UInt16) {
        let login = NSAlert()
        login.messageText = "连接 Windows"
        login.informativeText = "输入 Windows 用户名和密码，并核对目标的 RDP 证书 SHA-256 指纹。"
        let user = NSTextField()
        user.placeholderString = "用户名或 域\\用户名"
        let password = NSSecureTextField()
        password.placeholderString = "密码"
        let fingerprint = NSTextField()
        fingerprint.placeholderString = "证书 SHA-256 指纹"
        let fields = NSStackView(views: [user, password, fingerprint])
        fields.orientation = .vertical
        fields.alignment = .leading
        for field in [user, password, fingerprint] {
            field.widthAnchor.constraint(equalToConstant: 330).isActive = true
        }
        fields.frame = NSRect(x: 0, y: 0, width: 330, height: 82)
        login.accessoryView = fields
        login.addButton(withTitle: "连接")
        login.addButton(withTitle: "取消")
        guard login.runModal() == .alertFirstButtonReturn else { return }
        let pin = fingerprint.stringValue.filter { !$0.isWhitespace && $0 != ":" }.uppercased()
        let names = user.stringValue.split(separator: "\\", maxSplits: 1)
        guard pin.range(of: "^[0-9A-F]{64}$", options: .regularExpression) != nil,
              let username = names.last, !username.isEmpty else {
            show("请输入 Windows 用户名及 64 位十六进制证书指纹。")
            return
        }
        do {
            let fileManager = FileManager.default
            let support = try fileManager.url(for: .applicationSupportDirectory, in: .userDomainMask,
                                              appropriateFor: nil, create: true)
            let trust = support.appendingPathComponent("QuickDesk/rdp-trust", isDirectory: true)
            try fileManager.createDirectory(at: trust, withIntermediateDirectories: true,
                                            attributes: [.posixPermissions: 0o700])
            let endpoint = "rdp:\(host):\(port)"
            let key = SHA256.hash(data: Data(endpoint.utf8)).map { String(format: "%02X", $0) }.joined()
            let pinURL = trust.appendingPathComponent(key)
            if fileManager.fileExists(atPath: pinURL.path) {
                guard try String(contentsOf: pinURL, encoding: .utf8) == pin else {
                    show("此地址的证书指纹与已保存的指纹不同。")
                    return
                }
            } else {
                try Data(pin.utf8).write(to: pinURL, options: [.withoutOverwriting])
            }
            let child = Process()
            child.executableURL = Bundle.main.bundleURL.appendingPathComponent("Contents/Helpers/quickrdp")
            var args = ["--username", String(username), "--port", String(port), "--strict-cert", "--no-audio", "--clipboard"]
            if names.count == 2 { args += ["--domain", String(names[0])] }
            child.arguments = args + ["--", host]
            var env = ProcessInfo.processInfo.environment
            env.removeValue(forKey: "QUICKDESK_RDP_SIDECAR")
            env["RDP_PASSWORD"] = password.stringValue
            env["QUICKDESK_RDP_ENDPOINT"] = endpoint
            env["QUICKDESK_RDP_TRUST_DIR"] = trust.path
            child.environment = env
            child.terminationHandler = { [weak self] process in
                DispatchQueue.main.async {
                    guard let self else { return }
                    self.rdp = nil
                    self.workspace.makeKeyAndOrderFront(nil)
                    if process.terminationStatus != 0 { self.show("Windows 连接结束，请核对地址、证书和登录信息。") }
                }
            }
            try child.run()
            rdp = child
            workspace.orderOut(nil)
        } catch {
            show("无法启动内置 Windows 查看器。")
        }
    }

    private func show(_ message: String) {
        let alert = NSAlert()
        alert.messageText = message
        alert.runModal()
    }
}
