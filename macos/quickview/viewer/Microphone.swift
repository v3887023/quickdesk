import AVFoundation
import CoreAudio
import Foundation

final class RemoteMicrophone {
    private let engine = AVAudioEngine()
    private let writer = DispatchQueue(label: "QuickView.microphone")
    private let transport: Transport

    static var hasInputDevice: Bool {
        var property = AudioObjectPropertyAddress(mSelector: kAudioHardwarePropertyDefaultInputDevice,
                                                   mScope: kAudioObjectPropertyScopeGlobal,
                                                   mElement: kAudioObjectPropertyElementMain)
        var device = AudioDeviceID(kAudioObjectUnknown)
        var size = UInt32(MemoryLayout<AudioDeviceID>.size)
        let result = AudioObjectGetPropertyData(AudioObjectID(kAudioObjectSystemObject), &property, 0, nil,
                                                &size, &device)
        return result == noErr && device != kAudioObjectUnknown
    }

    init(transport: Transport) throws {
        self.transport = transport
        guard Self.hasInputDevice else { throw ViewerError.microphoneInputMissing }
        guard AVCaptureDevice.authorizationStatus(for: .audio) == .authorized else {
            throw ViewerError.microphonePermission
        }
        let input = engine.inputNode
        let deviceFormat = input.outputFormat(forBus: 0)
        guard deviceFormat.channelCount > 0, deviceFormat.sampleRate > 0,
              let pcm = AVAudioFormat(commonFormat: .pcmFormatInt16, sampleRate: 48000,
                                      channels: 1, interleaved: false),
              let converter = AVAudioConverter(from: deviceFormat, to: pcm) else {
            throw ViewerError.protocolError
        }
        let writer = self.writer
        let pendingWrites = DispatchSemaphore(value: 4)
        var frames = MicrophoneFrames()
        input.installTap(onBus: 0, bufferSize: 1024, format: deviceFormat) { buffer, _ in
            let capacity = AVAudioFrameCount(ceil(Double(buffer.frameLength) * 48000 / deviceFormat.sampleRate)) + 16
            guard let output = AVAudioPCMBuffer(pcmFormat: pcm, frameCapacity: capacity) else { return }
            var supplied = false
            var error: NSError?
            let result = converter.convert(to: output, error: &error) { _, status in
                status.pointee = supplied ? .noDataNow : .haveData
                if supplied { return nil }
                supplied = true
                return buffer
            }
            guard result != .error, let samples = output.int16ChannelData?.pointee else { return }
            let bytes = UnsafeRawBufferPointer(start: samples, count: Int(output.frameLength) * 2)
            frames.append(bytes) { frame in
                if pendingWrites.wait(timeout: .now()) == .success {
                    writer.async {
                        defer { pendingWrites.signal() }
                        transport.send("M \(frame.base64EncodedString())\n")
                    }
                }
            }
        }
        transport.send("M 1\n")
        do { try engine.start() }
        catch {
            transport.send("M 0\n")
            input.removeTap(onBus: 0)
            throw error
        }
    }

    deinit {
        engine.stop()
        engine.inputNode.removeTap(onBus: 0)
        writer.async { [transport] in transport.send("M 0\n") }
    }
}

struct MicrophoneFrames {
    static let size = 960 * MemoryLayout<Int16>.size
    private var pending = Data()

    mutating func append(_ bytes: UnsafeRawBufferPointer, frame: (Data) -> Void) {
        pending.append(bytes.bindMemory(to: UInt8.self))
        while pending.count >= Self.size {
            frame(Data(pending.prefix(Self.size)))
            pending.removeFirst(Self.size)
        }
    }
}
