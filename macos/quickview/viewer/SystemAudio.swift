import AVFoundation
import Foundation

final class SystemAudioPlayer {
    private let engine = AVAudioEngine()
    private let player = AVAudioPlayerNode()
    private let format: AVAudioFormat
    private let lock = NSLock()
    private var queuedFrames = 0

    init() throws {
        guard let pcm = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2) else {
            throw ViewerError.protocolError
        }
        format = pcm
        engine.attach(player)
        engine.connect(player, to: engine.mainMixerNode, format: format)
        try engine.start()
        player.play()
    }

    func enqueue(_ data: Data) throws {
        let buffer = try Self.pcmBuffer(data, format: format)
        let frames = Int(buffer.frameLength)
        let room = lock.withLock {
            guard queuedFrames + frames <= 12000 else { return false }
            queuedFrames += frames
            return true
        }
        guard room else { return }
        player.scheduleBuffer(buffer, completionCallbackType: .dataPlayedBack) { [weak self] _ in
            guard let self else { return }
            self.lock.withLock { self.queuedFrames -= frames }
        }
    }

    static func pcmBuffer(_ data: Data, format: AVAudioFormat) throws -> AVAudioPCMBuffer {
        let bytesPerFrame = 2 * MemoryLayout<Float>.size
        let frames = data.count / bytesPerFrame
        guard data.count.isMultiple(of: bytesPerFrame), (1...4800).contains(frames),
              let buffer = AVAudioPCMBuffer(pcmFormat: format, frameCapacity: AVAudioFrameCount(frames)) else {
            throw ViewerError.protocolError
        }
        buffer.frameLength = AVAudioFrameCount(frames)
        guard !format.isInterleaved, format.channelCount == 2, let channels = buffer.floatChannelData else {
            throw ViewerError.protocolError
        }
        data.withUnsafeBytes { source in
            for frame in 0..<frames {
                let offset = frame * bytesPerFrame
                channels[0][frame] = source.loadUnaligned(fromByteOffset: offset, as: Float.self)
                channels[1][frame] = source.loadUnaligned(fromByteOffset: offset + MemoryLayout<Float>.size, as: Float.self)
            }
        }
        return buffer
    }
}
