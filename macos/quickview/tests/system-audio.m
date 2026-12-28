#import <Foundation/Foundation.h>
#import <CoreAudio/CoreAudio.h>
#import <CoreMedia/CoreMedia.h>
#include <arpa/inet.h>
#include <assert.h>

static NSData *lastPacket;
static BOOL writeAll(const void *bytes, size_t length) {
    lastPacket = [NSData dataWithBytes:bytes length:length];
    return YES;
}

#import "../SystemAudio.h"

static CMSampleBufferRef sample(double rate, BOOL planar) {
    AudioStreamBasicDescription format = {
        .mSampleRate = rate, .mFormatID = kAudioFormatLinearPCM,
        .mFormatFlags = kAudioFormatFlagIsFloat | kAudioFormatFlagIsPacked |
                        (planar ? kAudioFormatFlagIsNonInterleaved : 0),
        .mBytesPerPacket = planar ? 4 : 8, .mFramesPerPacket = 1, .mBytesPerFrame = planar ? 4 : 8,
        .mChannelsPerFrame = 2, .mBitsPerChannel = 32,
    };
    CMAudioFormatDescriptionRef description = NULL;
    assert(CMAudioFormatDescriptionCreate(NULL, &format, 0, NULL, 0, NULL, NULL, &description) == noErr);
    float frames[] = {0.25f, -0.125f, -0.25f, 0.125f};
    if (planar) {
        frames[1] = -0.25f;
        frames[2] = -0.125f;
    }
    CMBlockBufferRef block = NULL;
    assert(CMBlockBufferCreateWithMemoryBlock(NULL, NULL, sizeof(frames), NULL, NULL, 0,
                                             sizeof(frames), kCMBlockBufferAssureMemoryNowFlag, &block) == noErr);
    assert(CMBlockBufferReplaceDataBytes(frames, block, 0, sizeof(frames)) == noErr);
    CMSampleBufferRef buffer = NULL;
    assert(CMAudioSampleBufferCreateReadyWithPacketDescriptions(NULL, block, description, 2,
                                                                kCMTimeZero, NULL, &buffer) == noErr);
    CFRelease(block);
    CFRelease(description);
    return buffer;
}

static void expectStereoPacket(void) {
    assert(lastPacket.length == 32);
    uint32_t length;
    memcpy(&length, lastPacket.bytes, sizeof(length));
    assert(ntohl(length) == (0x80000000u | 16u));
    float payload[4];
    [lastPacket getBytes:payload range:NSMakeRange(16, sizeof(payload))];
    assert(payload[0] == 0.25f && payload[1] == -0.125f && payload[2] == -0.25f && payload[3] == 0.125f);
}

int main(void) {
    @autoreleasepool {
        CMSampleBufferRef wrongRate = sample(44100, NO);
        sendSystemAudio(wrongRate);
        CFRelease(wrongRate);
        assert(!lastPacket);

        for (int planar = 0; planar <= 1; planar++) {
            lastPacket = nil;
            CMSampleBufferRef valid = sample(48000, planar);
            sendSystemAudio(valid);
            CFRelease(valid);
            expectStereoPacket();
        }
        puts("QuickView: audio frame size, rate validation, interleaved and planar stereo passed");
    }
}
