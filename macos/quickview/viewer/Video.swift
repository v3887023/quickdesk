import AVFoundation
import Foundation

enum ViewerError: Error {
    case hostPermissions
    case hostMissing
    case hostDisabled
    case microphoneInputMissing
    case microphonePermission
    case protocolError
    case connectionEnded
    case videoError(OSStatus)
}

/// The host sends Annex B H.264 access units with four-byte start codes.
final class VideoDecoder {
    private var format: CMVideoFormatDescription?

    func sample(from packet: Data) throws -> CMSampleBuffer? {
        let startCode = Data([0, 0, 0, 1])
        guard packet.starts(with: startCode) else { throw ViewerError.protocolError }
        var offset = 4
        var avcc = Data()
        var sps: Data?
        var pps: Data?
        var hasPicture = false
        while offset < packet.count {
            let next = packet.range(of: startCode, in: offset..<packet.count)
            let end = next?.lowerBound ?? packet.count
            guard end > offset else { throw ViewerError.protocolError }
            let unit = packet[offset..<end]
            let type = unit[unit.startIndex] & 0x1f
            switch type {
            case 7: sps = Data(unit)
            case 8: pps = Data(unit)
            default:
                hasPicture = hasPicture || (1...5).contains(type)
                var length = UInt32(unit.count).bigEndian
                withUnsafeBytes(of: &length) { avcc.append(contentsOf: $0) }
                avcc.append(unit)
            }
            offset = next?.upperBound ?? packet.count
        }
        if let sps, let pps {
            let result = sps.withUnsafeBytes { first in
                pps.withUnsafeBytes { second in
                    let pointers = [first.baseAddress!.assumingMemoryBound(to: UInt8.self),
                                    second.baseAddress!.assumingMemoryBound(to: UInt8.self)]
                    return CMVideoFormatDescriptionCreateFromH264ParameterSets(
                        allocator: nil, parameterSetCount: 2, parameterSetPointers: pointers,
                        parameterSetSizes: [sps.count, pps.count], nalUnitHeaderLength: 4,
                        formatDescriptionOut: &format)
                }
            }
            if result != noErr { throw ViewerError.videoError(result) }
        }
        guard hasPicture, let format else { return nil }
        var block: CMBlockBuffer?
        let allocation = CMBlockBufferCreateWithMemoryBlock(
            allocator: nil, memoryBlock: nil, blockLength: avcc.count, blockAllocator: nil,
            customBlockSource: nil, offsetToData: 0, dataLength: avcc.count,
            flags: kCMBlockBufferAssureMemoryNowFlag, blockBufferOut: &block)
        guard allocation == noErr, let block else { throw ViewerError.videoError(allocation) }
        let copy = avcc.withUnsafeBytes {
            CMBlockBufferReplaceDataBytes(with: $0.baseAddress!, blockBuffer: block,
                                          offsetIntoDestination: 0, dataLength: avcc.count)
        }
        if copy != noErr { throw ViewerError.videoError(copy) }
        var sample: CMSampleBuffer?
        let result = CMSampleBufferCreateReady(
            allocator: nil, dataBuffer: block, formatDescription: format,
            sampleCount: 1, sampleTimingEntryCount: 0, sampleTimingArray: nil,
            sampleSizeEntryCount: 1, sampleSizeArray: [avcc.count], sampleBufferOut: &sample)
        guard result == noErr, let sample else { throw ViewerError.videoError(result) }
        if let attachments = CMSampleBufferGetSampleAttachmentsArray(sample, createIfNecessary: true),
           let entry = CFArrayGetValueAtIndex(attachments, 0) {
            let dict = Unmanaged<CFMutableDictionary>.fromOpaque(entry).takeUnretainedValue()
            CFDictionarySetValue(dict,
                Unmanaged.passUnretained(kCMSampleAttachmentKey_DisplayImmediately).toOpaque(),
                Unmanaged.passUnretained(kCFBooleanTrue).toOpaque())
        }
        return sample
    }
}
