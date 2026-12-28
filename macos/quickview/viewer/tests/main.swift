import AVFoundation
import CoreGraphics
import Foundation

let retina = CGSize(width: 2880, height: 1800)
let canvas = CGRect(x: 0, y: 0, width: 1440, height: 960)
precondition(remoteCoordinates(CGPoint(x: 720, y: 480), in: canvas, remoteSize: retina)! == (1440, 900))
precondition(remoteCoordinates(CGPoint(x: 0, y: 30), in: canvas, remoteSize: retina)! == (0, 0))
precondition(remoteCoordinates(CGPoint(x: 1440, y: 960), in: canvas, remoteSize: retina)! == (2879, 1799))
precondition(remoteCoordinates(.zero, in: .zero, remoteSize: retina) == nil)
print("Retina: point-to-pixel mapping and letterbox bounds passed")

var frameHandler = MicrophoneFrames()
var frames: [Data] = []
let input = Data((0..<4000).map { UInt8(truncatingIfNeeded: $0) })
input.prefix(1500).withUnsafeBytes { frameHandler.append($0) { frames.append($0) } }
precondition(frames.isEmpty)
input.dropFirst(1500).withUnsafeBytes { frameHandler.append($0) { frames.append($0) } }
precondition(frames.count == 2)
precondition(frames[0] + frames[1] == input.prefix(2 * MicrophoneFrames.size))
print("Microphone: splits irregular callback data into lossless 20 ms frames")

let format = AVAudioFormat(standardFormatWithSampleRate: 48000, channels: 2)!
let samples: [Float] = [0.25, -0.125, -0.25, 0.125]
let packet = samples.withUnsafeBytes { Data($0) }
let buffer = try SystemAudioPlayer.pcmBuffer(packet, format: format)
precondition(buffer.frameLength == 2)
let actual = buffer.floatChannelData!
precondition(actual[0][0] == 0.25 && actual[0][1] == -0.25)
precondition(actual[1][0] == -0.125 && actual[1][1] == 0.125)
precondition((try? SystemAudioPlayer.pcmBuffer(Data([1, 2, 3]), format: format)) == nil)
print("System audio: playback buffer preserves both channels and rejects truncated PCM")
