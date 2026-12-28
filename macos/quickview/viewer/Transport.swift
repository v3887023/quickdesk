import Foundation

final class Transport {
    private let host: String
    private let control = Process()
    private let video = Process()
    private let heartbeat = Pipe()
    private let output = Pipe()
    private let input = Pipe()
    private let sendLock = NSLock()
    private var pulse: DispatchSourceTimer?

    init(host: String) { self.host = host }

    private func ssh(_ process: Process, arguments: [String], stdin: Pipe, stdout: Pipe) throws {
        process.executableURL = URL(fileURLWithPath: "/usr/bin/ssh")
        process.arguments = ["-T", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes",
                             "-o", "ConnectTimeout=6", "-o", "ServerAliveInterval=5"] + arguments
        process.standardInput = stdin
        process.standardOutput = stdout
        try process.run()
    }

    func start(script: String, app: String?, audio: Bool, microphone: Bool, retina: Bool) throws {
        func quoted(_ value: String) -> String {
            "'" + value.replacingOccurrences(of: "'", with: "'\\''") + "'"
        }
        let command = (app.map { "QUICKDESK_HOST_APP=\(quoted($0)) " } ?? "") +
            (audio ? "QUICKDESK_HOST_AUDIO=1 " : "") +
            (microphone ? "QUICKDESK_HOST_MIC=1 " : "") +
            (retina ? "QUICKDESK_HOST_RETINA=1 " : "")
        let reply = Pipe()
        try ssh(control, arguments: ["--", host, command + "/bin/sh -c " + quoted(script)],
                stdin: heartbeat, stdout: reply)
        var line = Data()
        while line.count < 160 {
            let byte = try read(1, from: reply.fileHandleForReading)
            if byte.first == 10 { break }
            line.append(byte)
        }
        let fields = String(decoding: line, as: UTF8.self).split(separator: " ")
        if fields == ["permission"] { throw ViewerError.hostPermissions }
        if fields == ["disabled"] { throw ViewerError.hostDisabled }
        if fields == ["missing"] { throw ViewerError.hostMissing }
        guard fields.count == 3, let port = UInt16(fields[1]), port > 0,
              fields[2].utf8.count == 32, fields[2].allSatisfy(\.isHexDigit) else {
            throw ViewerError.protocolError
        }
        try ssh(video, arguments: ["-W", "127.0.0.1:\(port)", "--", host], stdin: input, stdout: output)
        try input.fileHandleForWriting.write(contentsOf: Data(fields[2].utf8))
        let timer = DispatchSource.makeTimerSource()
        timer.schedule(deadline: .now(), repeating: .seconds(5))
        timer.setEventHandler { [weak self] in
            guard let self else { return }
            try? self.heartbeat.fileHandleForWriting.write(contentsOf: Data("alive\n".utf8))
        }
        pulse = timer
        timer.resume()
    }

    func startForwarded(port: UInt16, token: String) throws {
        guard port > 0, token.utf8.count == 32, token.allSatisfy(\.isHexDigit) else {
            throw ViewerError.protocolError
        }
        video.executableURL = URL(fileURLWithPath: "/usr/bin/nc")
        video.arguments = ["-n", "127.0.0.1", String(port)]
        video.standardInput = input
        video.standardOutput = output
        try video.run()
        try input.fileHandleForWriting.write(contentsOf: Data(token.utf8))
    }

    func stop() {
        pulse?.cancel()
        if video.isRunning { video.terminate() }
        try? heartbeat.fileHandleForWriting.close()
    }

    func send(_ command: String) {
        sendLock.lock()
        defer { sendLock.unlock() }
        try? input.fileHandleForWriting.write(contentsOf: Data(command.utf8))
    }

    func read(_ count: Int) throws -> Data {
        try read(count, from: output.fileHandleForReading)
    }

    private func read(_ count: Int, from file: FileHandle) throws -> Data {
        var result = Data()
        while result.count < count {
            guard let bytes = try file.read(upToCount: count - result.count), !bytes.isEmpty else {
                throw ViewerError.connectionEnded
            }
            result.append(bytes)
        }
        return result
    }
}

func bigEndianWord(_ data: Data, at offset: Int) -> UInt32 {
    data[offset..<(offset + 4)].reduce(0) { ($0 << 8) | UInt32($1) }
}
