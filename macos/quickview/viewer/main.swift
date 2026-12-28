import AppKit
import ApplicationServices
import AVFoundation
import CoreGraphics
import Darwin

final class RemoteView: NSView {
    let display = AVSampleBufferDisplayLayer()
    let transport: Transport
    let remoteSize: CGSize
    private let nativeKeys = ProcessInfo.processInfo.environment["QUICKVIEW_NATIVE_KEYS"] == "1"
    private var keys = Set<UInt16>()

    init(transport: Transport, remoteSize: CGSize) {
        self.transport = transport
        self.remoteSize = remoteSize
        super.init(frame: NSRect(origin: .zero, size: remoteSize))
        wantsLayer = true
        layer?.backgroundColor = NSColor.black.cgColor
        display.videoGravity = .resizeAspect
        layer?.addSublayer(display)
    }

    required init?(coder: NSCoder) { nil }
    override var acceptsFirstResponder: Bool { true }
    override var isFlipped: Bool { true }

    override func layout() {
        super.layout()
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        display.frame = bounds
        CATransaction.commit()
    }

    private func move(_ event: NSEvent) {
        let point = convert(event.locationInWindow, from: nil)
        guard let (x, y) = remoteCoordinates(point, in: bounds, remoteSize: remoteSize) else { return }
        transport.send("m \(x) \(y)\n")
    }

    private func button(_ event: NSEvent, _ index: Int, _ down: Bool) {
        if down { window?.makeFirstResponder(self) }
        move(event)
        transport.send("b \(index) \(down ? 1 : 0)\n")
    }

    override func mouseMoved(with event: NSEvent) { move(event) }
    override func mouseDragged(with event: NSEvent) { move(event) }
    override func rightMouseDragged(with event: NSEvent) { move(event) }
    override func otherMouseDragged(with event: NSEvent) { move(event) }
    override func mouseDown(with event: NSEvent) { button(event, 0, true) }
    override func mouseUp(with event: NSEvent) { button(event, 0, false) }
    override func rightMouseDown(with event: NSEvent) { button(event, 1, true) }
    override func rightMouseUp(with event: NSEvent) { button(event, 1, false) }
    override func otherMouseDown(with event: NSEvent) { if event.buttonNumber == 2 { button(event, 2, true) } }
    override func otherMouseUp(with event: NSEvent) { if event.buttonNumber == 2 { button(event, 2, false) } }
    override func scrollWheel(with event: NSEvent) {
        let delta = event.hasPreciseScrollingDeltas ? event.scrollingDeltaY / 8 : event.scrollingDeltaY
        let units = min(32, max(-32, Int(delta.rounded(.awayFromZero))))
        if units != 0 { transport.send("w \(units)\n") }
    }

    private func key(_ code: UInt16, down: Bool) {
        let wire: Int
        if nativeKeys, code < 128 { wire = Int(code) }
        else if !nativeKeys, let legacy = virtualKey[code] { wire = legacy }
        else { return }
        if down { keys.insert(code) }
        else if keys.remove(code) == nil { return }
        transport.send("\(nativeKeys ? "K" : "k") \(wire) \(down ? 1 : 0)\n")
    }

    override func keyDown(with event: NSEvent) { key(event.keyCode, down: true) }
    override func keyUp(with event: NSEvent) { key(event.keyCode, down: false) }
    override func flagsChanged(with event: NSEvent) {
        guard let flag = modifierFlag(event.keyCode) else { return }
        let otherSideHeld = keys.contains { $0 != event.keyCode && modifierFlag($0) == flag }
        let down = event.modifierFlags.contains(flag) &&
            (!otherSideHeld || CGEventSource.keyState(.combinedSessionState, key: event.keyCode))
        key(event.keyCode, down: down)
    }

    func releaseInput() {
        keys.removeAll()
        transport.send("r\n")
    }
}

private func modifierFlag(_ code: UInt16) -> NSEvent.ModifierFlags? {
    switch code {
    case 54, 55: .command
    case 56, 60: .shift
    case 57: .capsLock
    case 58, 61: .option
    case 59, 62: .control
    case 63: .function
    default: nil
    }
}

// Invert the host's existing virtual-key map. Native Command maps through VK_CONTROL,
// and native Control maps through VK_LWIN; the host converts them back to Mac key codes.
private let virtualKey: [UInt16: Int] = {
    let letters: [UInt16] = [0,11,8,2,14,3,5,4,34,38,40,37,46,45,31,35,12,15,1,17,32,9,13,7,16,6]
    let digits: [UInt16] = [29,18,19,20,21,23,22,26,28,25]
    let functions: [UInt16] = [122,120,99,118,96,97,98,100,101,109,103,111]
    var map: [UInt16: Int] = [51:8, 48:9, 36:13, 56:160, 60:161, 55:162, 54:163, 58:164,
                             61:165, 59:91, 62:92, 53:27, 49:32, 116:33, 121:34, 119:35, 115:36,
                             123:37, 126:38, 124:39, 125:40, 117:46, 41:186, 24:187, 43:188,
                             27:189, 47:190, 44:191, 50:192, 33:219, 42:220, 30:221, 39:222]
    for (index, key) in letters.enumerated() { map[key] = 65 + index }
    for (index, key) in digits.enumerated() { map[key] = 48 + index }
    for (index, key) in functions.enumerated() { map[key] = 112 + index }
    return map
}()

final class Viewer: NSObject, NSApplicationDelegate, NSWindowDelegate {
    let transport: Transport
    let host: String
    let script: String
    let app: String?
    let forwarded: (port: UInt16, token: String)?
    private let systemAudio: Bool
    private let microphone: Bool
    private let retina: Bool
    var onClose: ((Error?) -> Void)?
    private var closedByUser = false
    var window: NSWindow?
    var view: RemoteView?

    init(host: String, script: String, app: String?, forwarded: (UInt16, String)? = nil,
         systemAudio: Bool? = nil, microphone: Bool? = nil, retina: Bool? = nil) {
        self.host = host
        self.script = script
        self.app = app
        self.forwarded = forwarded
        let env = ProcessInfo.processInfo.environment
        self.systemAudio = systemAudio ?? (env["QUICKVIEW_SYSTEM_AUDIO"] == "1")
        self.microphone = microphone ?? (env["QUICKVIEW_MICROPHONE"] == "1")
        self.retina = retina ?? (env["QUICKVIEW_RETINA"] == "1")
        transport = Transport(host: host)
    }

    func applicationDidFinishLaunching(_ notification: Notification) {
        DispatchQueue.global(qos: .userInitiated).async { [self] in
            do { try run() }
            catch {
                fputs("QuickView: \(error)\n", stderr)
                DispatchQueue.main.async {
                    guard !self.closedByUser else { return }
                    if let close = self.onClose { close(error) }
                    else { NSApp.terminate(nil) }
                }
            }
        }
    }

    private func run() throws {
        if let forwarded {
            try transport.startForwarded(port: forwarded.port, token: forwarded.token)
        } else {
            try transport.start(script: script, app: app, audio: systemAudio, microphone: microphone, retina: retina)
        }
        let size = try transport.read(8)
        let width = bigEndianWord(size, at: 0)
        let height = bigEndianWord(size, at: 4)
        guard (1...8192).contains(width), (1...8192).contains(height) else { throw ViewerError.protocolError }
        let remote = CGSize(width: CGFloat(width), height: CGFloat(height))
        DispatchQueue.main.sync {
            let available = NSScreen.main?.visibleFrame.size ?? CGSize(width: 1280, height: 800)
            let scale = min(1, 0.85 * available.width / remote.width, 0.85 * available.height / remote.height)
            let frame = NSRect(x: 0, y: 0, width: remote.width * scale, height: remote.height * scale)
            let win = NSWindow(contentRect: frame, styleMask: [.titled, .closable, .miniaturizable, .resizable],
                               backing: .buffered, defer: false)
            let surface = RemoteView(transport: transport, remoteSize: remote)
            win.title = "QuickDesk · \(host)"
            win.contentView = surface
            win.acceptsMouseMovedEvents = true
            win.delegate = self
            win.center()
            win.makeKeyAndOrderFront(nil)
            win.makeFirstResponder(surface)
            NSApp.activate(ignoringOtherApps: true)
            window = win
            view = surface
        }
        let decoder = VideoDecoder()
        var audio: SystemAudioPlayer?
        var mic: RemoteMicrophone?
        defer { withExtendedLifetime(mic) {} }
        if microphone {
            do { mic = try RemoteMicrophone(transport: transport) }
            catch { fputs("QuickView: microphone unavailable: \(error)\n", stderr) }
        }
        var firstFrame = true
        while true {
            let header = try transport.read(16)
            let encodedLength = bigEndianWord(header, at: 0)
            let isAudio = encodedLength & 0x8000_0000 != 0
            let isSideband = encodedLength & 0x6000_0000 != 0
            let length = encodedLength & 0x1fff_ffff
            let maxLength: UInt32 = isAudio ? 4800 * 8 : (isSideband ? 1024 * 1024 : 32 * 1024 * 1024)
            guard (1...maxLength).contains(length), !isAudio || systemAudio else { throw ViewerError.protocolError }
            let packet = try transport.read(Int(length))
            if isSideband && !isAudio {
                continue
            }
            if isAudio {
                if audio == nil {
                    audio = try SystemAudioPlayer()
                    fputs("QuickView: system audio started\n", stderr)
                }
                try audio?.enqueue(packet)
                continue
            }
            if let sample = try decoder.sample(from: packet) {
                DispatchQueue.main.sync {
                    if #available(macOS 14.0, *) {
                        view?.display.sampleBufferRenderer.enqueue(sample)
                    } else {
                        view?.display.enqueue(sample)
                    }
                }
                if firstFrame {
                    firstFrame = false
                    fputs("QuickView: first frame \(width)x\(height)\n", stderr)
                }
            }
        }
    }

    func windowDidResignKey(_ notification: Notification) { view?.releaseInput() }
    func windowWillClose(_ notification: Notification) {
        if let onClose {
            closedByUser = true
            view?.releaseInput()
            transport.stop()
            self.onClose = nil
            onClose(nil)
        }
    }
    func applicationShouldTerminateAfterLastWindowClosed(_ application: NSApplication) -> Bool { onClose == nil }
    func applicationWillTerminate(_ notification: Notification) { transport.stop() }
}

signal(SIGPIPE, SIG_IGN)
let arguments = CommandLine.arguments
#if QUICKDESK_UNIFIED
if arguments.count > 1 && arguments[1] == "--host" {
    exit(QDRunHost(CommandLine.argc - 1, CommandLine.unsafeArgv.advanced(by: 1)))
}
if arguments.count == 2 && arguments[1] == "--permission-status" {
    print("screen=\(CGPreflightScreenCaptureAccess() ? 1 : 0)")
    print("accessibility=\(AXIsProcessTrusted() ? 1 : 0)")
    print("microphone=\(AVCaptureDevice.authorizationStatus(for: .audio) == .authorized ? 1 : 0)")
    exit(0)
}
let upgradeMarker = arguments.count == 3 && arguments[1] == "--upgrade-ready" ? arguments[2] : nil
if arguments.count == 1 || upgradeMarker != nil || (arguments.count == 2 && arguments[1].hasPrefix("-psn_")) {
    let launcher = QuickDeskLauncher(upgradeMarker: upgradeMarker)
    NSApplication.shared.delegate = launcher
    NSApplication.shared.setActivationPolicy(.regular)
    NSApplication.shared.run()
    exit(0)
}
#endif
if arguments.count == 2 && arguments[1] == "--microphone-status" {
    print(AVCaptureDevice.authorizationStatus(for: .audio) == .authorized ? "microphone=1" : "microphone=0")
    print(RemoteMicrophone.hasInputDevice ? "input_device=1" : "input_device=0")
    exit(0)
}
if arguments.count == 2 && arguments[1] == "--request-microphone" {
    AVCaptureDevice.requestAccess(for: .audio) { allowed in
        fputs(allowed ? "Microphone permission granted\n" : "Microphone permission unavailable\n", stderr)
        exit(allowed ? 0 : 1)
    }
    RunLoop.main.run()
}
let delegate: Viewer
if arguments.count == 3, arguments[1] == "--loopback", let port = UInt16(arguments[2]),
   let token = readLine() {
    delegate = Viewer(host: "SSH", script: "", app: nil, forwarded: (port, token))
} else if (3...4).contains(arguments.count),
          arguments[1].range(of: "^[A-Za-z0-9][A-Za-z0-9.\\-]*$", options: .regularExpression) != nil,
          let script = try? String(contentsOfFile: arguments[2], encoding: .utf8) {
    delegate = Viewer(host: arguments[1], script: script, app: arguments.count == 4 ? arguments[3] : nil)
} else {
    fputs("Usage: quickview-mac HOST START_SCRIPT [HOST_APP_PATH] | --loopback PORT\n", stderr)
    exit(2)
}
NSApplication.shared.delegate = delegate
NSApplication.shared.setActivationPolicy(.regular)
NSApplication.shared.run()
