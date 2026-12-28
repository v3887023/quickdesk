import AppKit
import Darwin
import Security

private struct UpgradeError: Error {
    let message: String
    init(_ message: String) { self.message = message }
}

private let files = FileManager.default
private let identifier = "com.quickdesk.app.macos"

private func code(_ bundle: URL) throws -> SecStaticCode {
    var value: SecStaticCode?
    guard SecStaticCodeCreateWithPath(bundle as CFURL, [], &value) == errSecSuccess,
          let value else { throw UpgradeError("无法读取应用签名。") }
    return value
}

private func manifest(_ app: URL) throws -> [String: Any] {
    let plist = app.appendingPathComponent("Contents/Info.plist")
    let resources = try app.resourceValues(forKeys: [.isDirectoryKey, .isSymbolicLinkKey])
    guard resources.isDirectory == true, resources.isSymbolicLink != true,
          let values = NSDictionary(contentsOf: plist) as? [String: Any],
          values["CFBundleIdentifier"] as? String == identifier,
          values["CFBundleExecutable"] as? String == "QuickDesk",
          ["MacOS/QuickDesk", "Helpers/quickrdp", "Helpers/QuickDeskCursor"].allSatisfy({
              files.isExecutableFile(atPath: app.appendingPathComponent("Contents/" + $0).path)
          }) else { throw UpgradeError("请选择完整的 QuickDesk.app。") }
    return values
}

private func validate(installed: URL, candidate: URL, localTest: Bool) throws {
    guard installed != candidate else { throw UpgradeError("请选择解压后的新版应用。") }
    let current = try manifest(installed)
    let next = try manifest(candidate)
    let oldVersion = current["CFBundleShortVersionString"] as? String ?? ""
    let newVersion = next["CFBundleShortVersionString"] as? String ?? ""
    let oldBuild = current["CFBundleVersion"] as? String ?? ""
    let newBuild = next["CFBundleVersion"] as? String ?? ""
    guard newVersion.compare(oldVersion, options: .numeric) == .orderedDescending ||
          (newVersion == oldVersion && newBuild.compare(oldBuild, options: .numeric) == .orderedDescending)
    else { throw UpgradeError("请选择比已安装版本更新的应用。") }
    let oldCode = try code(installed)
    let newCode = try code(candidate)
    let flags = SecCSFlags(rawValue: kSecCSStrictValidate | kSecCSCheckAllArchitectures | kSecCSCheckNestedCode)
    guard SecStaticCodeCheckValidity(oldCode, flags, nil) == errSecSuccess,
          SecStaticCodeCheckValidity(newCode, flags, nil) == errSecSuccess
    else { throw UpgradeError("应用签名校验失败。") }
#if QUICKDESK_LOCAL_BUILD
    if localTest { return }
#endif
    var requirement: SecRequirement?
    var signing: CFDictionary?
    guard SecCodeCopySigningInformation(oldCode, SecCSFlags(rawValue: kSecCSSigningInformation), &signing) == errSecSuccess,
          let identity = signing as? [String: Any],
          let team = identity[kSecCodeInfoTeamIdentifier as String] as? String,
          !team.isEmpty,
          SecCodeCopyDesignatedRequirement(oldCode, [], &requirement) == errSecSuccess,
          let requirement,
          SecStaticCodeCheckValidity(newCode, flags, requirement) == errSecSuccess
    else { throw UpgradeError("新版需要与已安装应用使用相同的正式签名身份。") }
}

private func swap(_ first: URL, _ second: URL) throws {
    let result = first.path.withCString { a in
        second.path.withCString { b in renameatx_np(AT_FDCWD, a, AT_FDCWD, b, UInt32(RENAME_SWAP)) }
    }
    guard result == 0 else { throw UpgradeError("无法替换应用，请检查安装目录是否可写。") }
}

private func launch(_ path: URL, marker: URL? = nil) throws {
    let process = Process()
    process.executableURL = URL(fileURLWithPath: "/usr/bin/open")
    process.arguments = ["-n", "-a", path.path] + (marker.map { ["--args", "--upgrade-ready", $0.path] } ?? [])
    try process.run()
    process.waitUntilExit()
    guard process.terminationStatus == 0 else { throw UpgradeError("无法重新打开 QuickDesk。") }
}

private func apply(installed: URL, candidate: URL, parent: pid_t, localTest: Bool) throws {
    _ = setsid()
    let root = installed.deletingLastPathComponent().appendingPathComponent(".quickdesk-upgrade-" + UUID().uuidString)
    try files.createDirectory(at: root, withIntermediateDirectories: false,
                              attributes: [.posixPermissions: 0o700])
    let next = root.appendingPathComponent("QuickDesk.app")
    let marker = root.appendingPathComponent("ready")
    var keepBackup = false
    defer { if !keepBackup { try? files.removeItem(at: root) } }
    try files.copyItem(at: candidate, to: next)
    try validate(installed: installed, candidate: next, localTest: localTest)
    if !localTest { FileHandle.standardOutput.write(Data([1])) }
    for _ in 0..<100 where kill(parent, 0) == 0 { Thread.sleep(forTimeInterval: 0.1) }
    guard kill(parent, 0) != 0 else { throw UpgradeError("请退出 QuickDesk 后重试。") }
    let stillRunning = NSRunningApplication.runningApplications(withBundleIdentifier: identifier)
        .contains { $0.bundleURL?.standardizedFileURL == installed }
    guard !stillRunning else { throw UpgradeError("请结束这台 Mac 上正在运行的共享后再升级。") }
    try swap(installed, next)
    do {
        try launch(installed, marker: marker)
        for _ in 0..<120 {
            if files.fileExists(atPath: marker.path) { return }
            Thread.sleep(forTimeInterval: 0.1)
        }
        throw UpgradeError("新版未成功启动，已恢复上一版。")
    } catch {
        keepBackup = true
        let running = NSRunningApplication.runningApplications(withBundleIdentifier: identifier)
            .filter { $0.bundleURL?.standardizedFileURL == installed }
        for app in running { _ = app.forceTerminate() }
        try swap(installed, next)
        keepBackup = false
        try launch(installed)
        throw error
    }
}

do {
    let args = CommandLine.arguments
    guard (4...5).contains(args.count) else { throw UpgradeError("缺少升级参数。") }
    let installed = URL(fileURLWithPath: args[2], isDirectory: true).standardizedFileURL
    let candidate = URL(fileURLWithPath: args[3], isDirectory: true).standardizedFileURL
    if args[1] == "--check" && args.count == 4 {
        try validate(installed: installed, candidate: candidate, localTest: false)
    } else if ["--apply", "--test-apply"].contains(args[1]), args.count == 5,
              let parent = Int32(args[4]), parent > 0 {
        try apply(installed: installed, candidate: candidate, parent: parent,
                  localTest: args[1] == "--test-apply")
    } else {
        throw UpgradeError("无效的升级参数。")
    }
} catch {
    fputs(((error as? UpgradeError)?.message ?? error.localizedDescription) + "\n", stderr)
    exit(1)
}
