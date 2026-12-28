#import <ScreenCaptureKit/ScreenCaptureKit.h>
#import <VideoToolbox/VideoToolbox.h>
#include <stdatomic.h>
#include <sys/time.h>
#include <sys/socket.h>
#include <arpa/inet.h>
#include <netinet/tcp.h>
#include <os/lock.h>
static atomic_int fd = -1;
static BOOL audioEnabled;
static BOOL retinaEnabled;
static BOOL showsCursorEnabled;
static BOOL cursorStreamEnabled;
static NSTimer *cursorTimer;
static NSData *lastCursorShape;
static NSTimer *clipboardTimer;
static NSInteger lastObservedPasteboardCount;
static dispatch_queue_t clipboardSendQueue;
static atomic_uint macFileBatchSeq;
static int targetBitrateKbps;
static os_unfair_lock streamWrite = OS_UNFAIR_LOCK_INIT;
static VTCompressionSessionRef encoder;
static SCStream *stream;
static atomic_uint captured, submitted, encoded, errors;
static dispatch_source_t pacer;
static CVPixelBufferRef pending;
static CMTime pendingPTS;
static uint64_t pendingUs;
static uint64_t lastSubmitNs;
static const uint64_t period = NSEC_PER_SEC / 60;
static atomic_ullong bytes;
static dispatch_queue_t captureQueue;
static uint64_t nowUs(void) {
    struct timeval tv;
    gettimeofday(&tv, NULL);
    return (uint64_t)tv.tv_sec * 1000000 + tv.tv_usec;
}
static void quit(void) {
    dispatch_async(dispatch_get_main_queue(), ^{
      [NSApp terminate:nil];
    });
}
static BOOL writeAll(const void *p, size_t n) {
    os_unfair_lock_lock(&streamWrite);
    while (n) {
        ssize_t m = send(fd, p, n, 0);
        if (m <= 0) {
            os_unfair_lock_unlock(&streamWrite);
            quit();
            return NO;
        }
        p = (const char *)p + m;
        n -= m;
    }
    os_unfair_lock_unlock(&streamWrite);
    return YES;
}
#import "SystemAudio.h"
static NSData *captureCursorShape(NSCursor *cursor) {
    NSImage *image = cursor.image;
    NSSize s = image.size;
    NSPoint hot = cursor.hotSpot;
    if (!(s.width >= 1 && s.height >= 1 && s.width <= 96 && s.height <= 96))
        return nil;
    unsigned w = lround(s.width), h = lround(s.height);
    uint8_t header[8] = {
        'Q', 'V', 'C', '1', (uint8_t)w, (uint8_t)h,
        (uint8_t)MIN((long)w - 1, MAX(0L, lround(hot.x))),
        (uint8_t)MIN((long)h - 1, MAX(0L, lround(hot.y)))};
    size_t count = (size_t)w * h * 4;
    NSMutableData *data = [NSMutableData dataWithLength:8 + 4 * count];
    memcpy(data.mutableBytes, header, 8);
    uint8_t *pixels = (uint8_t *)data.mutableBytes + 8;
    CGColorSpaceRef cs = CGColorSpaceCreateWithName(kCGColorSpaceSRGB);
    CGContextRef ctx = CGBitmapContextCreate(pixels, w * 2, h * 2, 8, w * 8, cs,
                                             kCGImageAlphaPremultipliedFirst | kCGBitmapByteOrder32Little);
    CGColorSpaceRelease(cs);
    if (!ctx)
        return nil;
    CGContextScaleCTM(ctx, 2, 2);
    NSGraphicsContext *graphics = [NSGraphicsContext graphicsContextWithCGContext:ctx flipped:NO];
    [NSGraphicsContext saveGraphicsState];
    NSGraphicsContext.currentContext = graphics;
    [image drawInRect:NSMakeRect(0, 0, w, h)
             fromRect:NSZeroRect
            operation:NSCompositingOperationCopy
             fraction:1.0];
    [NSGraphicsContext restoreGraphicsState];
    CGContextRelease(ctx);
    for (size_t i = 0; i < count; ++i)
        if (pixels[4 * i + 3])
            return data;
    return nil;
}
static void sendCursorShape(NSData *shapeData) {
    if (!shapeData.length)
        return;
    NSMutableData *pkt = [NSMutableData dataWithLength:16 + shapeData.length];
    uint32_t header[4] = {htonl(0x40000000u | (uint32_t)shapeData.length), 0, 0, 0};
    memcpy(pkt.mutableBytes, header, 16);
    memcpy((uint8_t *)pkt.mutableBytes + 16, shapeData.bytes, shapeData.length);
    writeAll(pkt.bytes, pkt.length);
}
static void startCursorStream(void) {
    if (!cursorStreamEnabled)
        return;
    NSData *arrow = captureCursorShape(NSCursor.arrowCursor);
    NSData *initial = captureCursorShape(NSCursor.currentSystemCursor) ?: arrow;
    if (initial) {
        lastCursorShape = initial;
        sendCursorShape(initial);
    }
    cursorTimer = [NSTimer scheduledTimerWithTimeInterval:0.04
                                                  repeats:YES
                                                    block:^(NSTimer *timer) {
                                                      @autoreleasepool {
                                                          NSData *next =
                                                              captureCursorShape(NSCursor.currentSystemCursor)
                                                                  ?: arrow;
                                                          if (next && ![next isEqualToData:lastCursorShape]) {
                                                              lastCursorShape = next;
                                                              sendCursorShape(next);
                                                          }
                                                      }
                                                    }];
}
static void sendClipPacket(uint32_t flag, uint32_t subType, const void *bytes, size_t len) {
    if (!len)
        return;
    NSMutableData *pkt = [NSMutableData dataWithLength:16 + len];
    uint32_t header[4] = {htonl(flag | (uint32_t)len), htonl(subType), 0, 0};
    memcpy(pkt.mutableBytes, header, 16);
    memcpy((uint8_t *)pkt.mutableBytes + 16, bytes, len);
    writeAll(pkt.bytes, pkt.length);
}
static void sendMacFilesToWin(NSArray<NSURL *> *urls) {
    uint32_t batchId = ++macFileBatchSeq;
    uint32_t fileCount = (uint32_t)urls.count;
    dispatch_async(clipboardSendQueue, ^{
      @autoreleasepool {
          for (uint32_t idx = 0; idx < fileCount; idx++) {
              NSURL *u = urls[idx];
              NSNumber *sizeNum = nil;
              [u getResourceValue:&sizeNum forKey:NSURLFileSizeKey error:nil];
              uint64_t fsize = sizeNum ? sizeNum.unsignedLongLongValue : 0;
              NSData *nameUtf8 = [u.lastPathComponent dataUsingEncoding:NSUTF8StringEncoding];
              if (!nameUtf8.length || nameUtf8.length > 1024)
                  continue;
              NSMutableData *start = [NSMutableData dataWithLength:22 + nameUtf8.length];
              uint8_t *p = start.mutableBytes;
              uint32_t bBE = htonl(batchId), iBE = htonl(idx), cBE = htonl(fileCount);
              uint64_t sBE = CFSwapInt64HostToBig(fsize);
              uint16_t nBE = htons((uint16_t)nameUtf8.length);
              memcpy(p, &bBE, 4);
              memcpy(p + 4, &iBE, 4);
              memcpy(p + 8, &cBE, 4);
              memcpy(p + 12, &sBE, 8);
              memcpy(p + 20, &nBE, 2);
              memcpy(p + 22, nameUtf8.bytes, nameUtf8.length);
              sendClipPacket(0x10000000u, 1, start.bytes, start.length);

              NSFileHandle *fh = [NSFileHandle fileHandleForReadingFromURL:u error:nil];
              if (fh) {
                  for (;;) {
                      @autoreleasepool {
                          NSData *chunk = [fh readDataOfLength:65536];
                          if (!chunk.length)
                              break;
                          NSMutableData *cpkt = [NSMutableData dataWithLength:8 + chunk.length];
                          uint8_t *cp = cpkt.mutableBytes;
                          memcpy(cp, &bBE, 4);
                          memcpy(cp + 4, &iBE, 4);
                          memcpy(cp + 8, chunk.bytes, chunk.length);
                          sendClipPacket(0x10000000u, 2, cpkt.bytes, cpkt.length);
                      }
                  }
                  [fh closeFile];
              }
          }
          uint32_t bBE = htonl(batchId);
          sendClipPacket(0x10000000u, 3, &bBE, 4);
      }
    });
}
static void startClipboardSync(void) {
    if (!cursorStreamEnabled)
        return;
    clipboardSendQueue = dispatch_queue_create("QuickView.clipboard", DISPATCH_QUEUE_SERIAL);
    NSPasteboard *initPb = NSPasteboard.generalPasteboard;
    lastObservedPasteboardCount = initPb.changeCount;
    if (@available(macOS 15.4, *)) {
        fprintf(stderr, "clip sync started changeCount=%ld access=%ld\n",
                (long)lastObservedPasteboardCount, (long)initPb.accessBehavior);
    } else {
        fprintf(stderr, "clip sync started changeCount=%ld\n", (long)lastObservedPasteboardCount);
    }
    clipboardTimer = [NSTimer scheduledTimerWithTimeInterval:0.25
                                                     repeats:YES
                                                       block:^(NSTimer *timer) {
                                                         @autoreleasepool {
                                                             NSPasteboard *pb = NSPasteboard.generalPasteboard;
                                                             NSInteger count = pb.changeCount;
                                                             if (count == lastObservedPasteboardCount)
                                                                 return;
                                                             lastObservedPasteboardCount = count;
                                                             if ((long)count == atomic_load(&lastInjectedPasteboardCount))
                                                                 return;
                                                             NSArray<NSURL *> *urls = [pb
                                                                 readObjectsForClasses:@[ NSURL.class ]
                                                                               options:@{
                                                                                   NSPasteboardURLReadingFileURLsOnlyKey :
                                                                                       @YES
                                                                               }];
                                                             if (urls.count) {
                                                                 NSMutableArray<NSURL *> *regular =
                                                                     [NSMutableArray array];
                                                                 uint64_t total = 0;
                                                                 for (NSURL *u in urls) {
                                                                     NSNumber *isDir = nil, *isReg = nil, *sz = nil;
                                                                     [u getResourceValue:&isDir
                                                                                  forKey:NSURLIsDirectoryKey
                                                                                   error:nil];
                                                                     [u getResourceValue:&isReg
                                                                                  forKey:NSURLIsRegularFileKey
                                                                                   error:nil];
                                                                     [u getResourceValue:&sz
                                                                                  forKey:NSURLFileSizeKey
                                                                                   error:nil];
                                                                     uint64_t fsz = sz ? sz.unsignedLongLongValue : 0;
                                                                     if (isReg.boolValue && !isDir.boolValue &&
                                                                         fsz <= 100ULL * 1024 * 1024 &&
                                                                         total + fsz <= 200ULL * 1024 * 1024) {
                                                                         [regular addObject:u];
                                                                         total += fsz;
                                                                     }
                                                                 }
                                                                 if (regular.count) {
                                                                     fprintf(stderr, "clip mac->win files=%lu bytes=%llu\n",
                                                                             (unsigned long)regular.count, total);
                                                                     sendMacFilesToWin(regular);
                                                                     return;
                                                                 }
                                                             }
                                                             NSString *text = [pb stringForType:NSPasteboardTypeString];
                                                             if (!text.length) {
                                                                 NSArray *strs = [pb
                                                                     readObjectsForClasses:@[ NSString.class ]
                                                                                   options:nil];
                                                                 text = [strs.firstObject isKindOfClass:NSString.class]
                                                                            ? strs.firstObject
                                                                            : nil;
                                                             }
                                                             if (!text.length)
                                                                 return;
                                                             NSData *utf8 = [text dataUsingEncoding:NSUTF8StringEncoding];
                                                             if (!utf8.length || utf8.length > 512 * 1024)
                                                                 return;
                                                             fprintf(stderr, "clip mac->win text=%zu types=%lu\n",
                                                                     utf8.length, (unsigned long)pb.types.count);
                                                             sendClipPacket(0x20000000u, 0, utf8.bytes, utf8.length);
                                                         }
                                                       }];
}
static void output(void *ctx, void *stamp, OSStatus err, VTEncodeInfoFlags flags, CMSampleBufferRef sb) {
    @autoreleasepool {
        if (err || !sb || flags & kVTEncodeInfo_FrameDropped) {
            errors++;
            return;
        }
        NSMutableData *data = [NSMutableData dataWithLength:16];
        const uint8_t prefix[] = {0, 0, 0, 1};
        NSArray *info = (__bridge NSArray *)CMSampleBufferGetSampleAttachmentsArray(sb, false);
        if (![info.firstObject[(__bridge id)kCMSampleAttachmentKey_NotSync] boolValue]) {
            CMFormatDescriptionRef fmt = CMSampleBufferGetFormatDescription(sb);
            for (int i = 0; i < 2; i++) {
                const uint8_t *p = NULL;
                size_t n = 0;
                if (CMVideoFormatDescriptionGetH264ParameterSetAtIndex(fmt, i, &p, &n, NULL, NULL) != 0) {
                    errors++;
                    return;
                }
                [data appendBytes:prefix length:4];
                [data appendBytes:p length:n];
            }
        }
        CMBlockBufferRef block = CMSampleBufferGetDataBuffer(sb);
        size_t len = CMBlockBufferGetDataLength(block), offset = data.length;
        [data increaseLengthBy:len];
        uint8_t *dst = data.mutableBytes;
        if (CMBlockBufferCopyDataBytes(block, 0, len, dst + offset) != 0) {
            errors++;
            return;
        }
        while (len >= 4) {
            uint32_t be;
            memcpy(&be, dst + offset, 4);
            size_t n = ntohl(be);
            if (n > len - 4) {
                errors++;
                return;
            }
            memcpy(dst + offset, prefix, 4);
            offset += n + 4;
            len -= n + 4;
        }
        if (len) {
            errors++;
            return;
        }
        uint32_t header[] = {htonl((uint32_t)data.length - 16), htonl(atomic_load(&encoded) + 1)};
        uint64_t us = CFSwapInt64HostToBig((uintptr_t)stamp);
        memcpy(dst, header, 8);
        memcpy(dst + 8, &us, 8);
        if (writeAll(dst, data.length)) {
            encoded++;
            bytes += data.length;
        }
    }
}
#define ID(x) ((__bridge id)(x))
static BOOL initVideo(void) {
    NSDictionary *options = @{ID(kVTVideoEncoderSpecification_RequireHardwareAcceleratedVideoEncoder) : @YES};
    OSStatus err =
        VTCompressionSessionCreate(NULL, width, height, kCMVideoCodecType_H264,
                                   (__bridge CFDictionaryRef)options, NULL, NULL, output, NULL, &encoder);
    if (err) {
        fprintf(stderr, "VT create error %d\n", err);
        return NO;
    }
    int kbps = targetBitrateKbps > 0 ? targetBitrateKbps : (width > 1920 ? 32000 : 24000);
    if (kbps < 1000) kbps = 1000;
    if (kbps > 40000) kbps = 40000;
    NSDictionary *p = @{
        ID(kVTCompressionPropertyKey_RealTime) : @YES,
        ID(kVTCompressionPropertyKey_AllowFrameReordering) : @NO,
        ID(kVTCompressionPropertyKey_ProfileLevel) : ID(kVTProfileLevel_H264_High_AutoLevel),
        ID(kVTCompressionPropertyKey_ExpectedFrameRate) : @60,
        ID(kVTCompressionPropertyKey_MaxKeyFrameInterval) : @120,
        ID(kVTCompressionPropertyKey_MaxKeyFrameIntervalDuration) : @2.0,
        ID(kVTCompressionPropertyKey_Quality) : @0.88,
        ID(kVTCompressionPropertyKey_AverageBitRate) : @(kbps * 1000)
    };
    for (id key in p) {
        err = VTSessionSetProperty(encoder, (__bridge CFStringRef)key, (__bridge CFTypeRef)p[key]);
        if (err)
            fprintf(stderr, "VT %s %d\n", [key UTF8String], err);
    }
    err = VTCompressionSessionPrepareToEncodeFrames(encoder);
    CFTypeRef hw = NULL, identifier = NULL;
    OSStatus query = VTSessionCopyProperty(
        encoder, kVTCompressionPropertyKey_UsingHardwareAcceleratedVideoEncoder, NULL, &hw);
    VTSessionCopyProperty(encoder, kVTCompressionPropertyKey_EncoderID, NULL, &identifier);
    fprintf(stderr, "VT H264 %dx%d hardware=%d query=%d encoder=%s prepare=%d\n", width, height,
            hw ? [ID(hw) boolValue] : -1, query, identifier ? [ID(identifier) UTF8String] : "unknown", err);
    if (hw)
        CFRelease(hw);
    if (identifier)
        CFRelease(identifier);
    return err == 0;
}
static void setLiveBitrateKbps(int kbps) {
    if (!encoder)
        return;
    if (kbps < 1000) kbps = 1000;
    if (kbps > 40000) kbps = 40000;
    VTSessionSetProperty(encoder, kVTCompressionPropertyKey_AverageBitRate, (__bridge CFTypeRef) @(kbps * 1000));
}
// Both callbacks run on the same serial queue. A 120 Hz source can overwrite
// an unencoded frame. Never resubmit a duplicate just to meet the target.
static void encodeLatest(void) {
    if (!pending)
        return;
    if (atomic_load(&capturePaused)) {
        CVPixelBufferRelease(pending);
        pending = NULL;
        return;
    }
    lastSubmitNs = clock_gettime_nsec_np(CLOCK_UPTIME_RAW);
    submitted++;
    NSDictionary *frameProps = atomic_exchange(&forceKeyframe, false)
                                   ? @{ID(kVTEncodeFrameOptionKey_ForceKeyFrame) : @YES}
                                   : nil;
    OSStatus err = VTCompressionSessionEncodeFrame(encoder, pending, pendingPTS, kCMTimeInvalid,
                                                   (__bridge CFDictionaryRef)frameProps,
                                                   (void *)(uintptr_t)pendingUs, NULL);
    CVPixelBufferRelease(pending);
    pending = NULL;
    if (err) {
        errors++;
        if (errors < 4)
            fprintf(stderr, "VT frame error %d\n", err);
    }
}
@interface Output : NSObject <SCStreamOutput, SCStreamDelegate>
@end
@implementation Output
- (void)stream:(SCStream *)s didStopWithError:(NSError *)e {
    fprintf(stderr, "SCK stopped: %s\n", e.description.UTF8String);
    quit();
}
- (void)stream:(SCStream *)s didOutputSampleBuffer:(CMSampleBufferRef)sb ofType:(SCStreamOutputType)type {
    @autoreleasepool {
        if (!CMSampleBufferIsValid(sb))
            return;
        if (type == SCStreamOutputTypeAudio && audioEnabled) {
            sendSystemAudio(sb);
            return;
        }
        if (type != SCStreamOutputTypeScreen)
            return;
        NSArray *a = ID(CMSampleBufferGetSampleAttachmentsArray(sb, false));
        NSDictionary *meta = a.firstObject;
        NSInteger status = [meta[SCStreamFrameInfoStatus] integerValue];
        CVPixelBufferRef image = CMSampleBufferGetImageBuffer(sb);
        if (!image || (status != SCFrameStatusComplete && status != SCFrameStatusStarted))
            return;
        if (captured++ == 0)
            fprintf(stderr, "SCK pixel=%zux%zu rect=%s scale=%g\n", CVPixelBufferGetWidth(image),
                    CVPixelBufferGetHeight(image),
                    [meta[SCStreamFrameInfoContentRect] description].UTF8String,
                    [meta[SCStreamFrameInfoContentScale] doubleValue]);
        if (pending)
            CVPixelBufferRelease(pending);
        pending = CVPixelBufferRetain(image);
        pendingPTS = CMSampleBufferGetPresentationTimeStamp(sb);
        pendingUs = nowUs();
        // An isolated hover/click after an idle desktop shouldn't have to
        // wait for the next 60 Hz tick. Re-anchor pacing at that first frame.
        if (!lastSubmitNs || clock_gettime_nsec_np(CLOCK_UPTIME_RAW) - lastSubmitNs >= period * 3 / 2) {
            dispatch_source_set_timer(pacer, dispatch_time(DISPATCH_TIME_NOW, period), period, 200000);
            encodeLatest();
        }
    }
}
@end
static Output *sink;
static void startVideo(void) {
    [SCShareableContent
        getShareableContentExcludingDesktopWindows:NO
                               onScreenWindowsOnly:YES
                                 completionHandler:^(SCShareableContent *c, NSError *e) {
                                   dispatch_async(dispatch_get_main_queue(), ^{
                                     SCContentFilter *filter = nil;
                                     for (SCDisplay *d in c.displays)
                                         if (d.displayID == CGMainDisplayID()) {
                                             filter = [[SCContentFilter alloc] initWithDisplay:d
                                                                              excludingWindows:@[]];
                                             captureRect = d.frame;
                                             break;
                                         }
                                     if (!filter) {
                                         fprintf(stderr, "No capture source: %s\n", e.description.UTF8String);
                                         quit();
                                         return;
                                     }
                                     CGSize points = retinaEnabled ? filter.contentRect.size : captureRect.size;
                                     CGFloat scale = retinaEnabled ? filter.pointPixelScale : 1;
                                     if (retinaEnabled && (scale <= 0 || !isfinite(scale) ||
                                         points.width * scale > 8192 || points.height * scale > 8192)) {
                                         fprintf(stderr, "Retina capture unavailable at scale %g\n", scale);
                                         quit();
                                         return;
                                     }
                                     width = (int)(points.width * scale) & ~1;
                                     height = (int)(points.height * scale) & ~1;
                                     if (retinaEnabled)
                                         fprintf(stderr, "Retina capture scale=%g pixels=%dx%d\n", scale, width, height);
                                     pos =
                                         CGPointMake(CGRectGetMidX(captureRect), CGRectGetMidY(captureRect));
                                     if (width < 200 || height < 200 || !initVideo()) {
                                         quit();
                                         return;
                                     }
                                     uint32_t wh[] = {htonl(width), htonl(height)};
                                     if (!writeAll(wh, 8))
                                         return;
                                     startCursorStream();
                                     startClipboardSync();
                                     SCStreamConfiguration *cfg = [SCStreamConfiguration new];
                                     cfg.width = width;
                                     cfg.height = height;
                                     cfg.minimumFrameInterval = CMTimeMake(1, 120);
                                     // Windows draws its own hardware cursor. Keep the Mac cursor on
                                     // the physical screen but never composite it into video frames.
                                     cfg.queueDepth = 3;
                                     cfg.showsCursor = showsCursorEnabled;
                                     cfg.capturesAudio = audioEnabled;
                                     if (audioEnabled) {
                                         cfg.sampleRate = 48000;
                                         cfg.channelCount = 2;
                                         cfg.excludesCurrentProcessAudio = YES;
                                     }
                                     fprintf(stderr, "cursor=local showsCursor=%d queueDepth=%ld\n",
                                             cfg.showsCursor, (long)cfg.queueDepth);
                                     cfg.pixelFormat = kCVPixelFormatType_420YpCbCr8BiPlanarVideoRange;
                                     cfg.colorMatrix = kCGDisplayStreamYCbCrMatrix_ITU_R_709_2;

                                     sink = [Output new];
                                     stream = [[SCStream alloc] initWithFilter:filter
                                                                 configuration:cfg
                                                                      delegate:sink];
                                     captureQueue = dispatch_queue_create(
                                         "QuickView.capture",
                                         dispatch_queue_attr_make_with_qos_class(
                                             DISPATCH_QUEUE_SERIAL, QOS_CLASS_USER_INTERACTIVE, 0));
                                     pacer = dispatch_source_create(DISPATCH_SOURCE_TYPE_TIMER, 0,
                                                                    DISPATCH_TIMER_STRICT, captureQueue);
                                     dispatch_source_set_timer(pacer, DISPATCH_TIME_FOREVER, period, 200000);
                                     dispatch_source_set_event_handler(pacer, ^{
                                       encodeLatest();
                                     });
                                     dispatch_resume(pacer);
                                     NSError *problem = nil;
                                     if (![stream addStreamOutput:sink
                                                             type:SCStreamOutputTypeScreen
                                               sampleHandlerQueue:captureQueue
                                                            error:&problem]) {
                                         fprintf(stderr, "SCK output: %s\n", problem.description.UTF8String);
                                         quit();
                                         return;
                                     }
                                     if (audioEnabled && ![stream addStreamOutput:sink
                                                                             type:SCStreamOutputTypeAudio
                                                               sampleHandlerQueue:captureQueue error:&problem]) {
                                         fprintf(stderr, "SCK audio output: %s\n", problem.description.UTF8String);
                                         quit();
                                         return;
                                     }
                                     [stream startCaptureWithCompletionHandler:^(NSError *problem) {
                                       if (problem) {
                                           fprintf(stderr, "SCK start: %s\n", problem.description.UTF8String);
                                           quit();
                                       }
                                     }];
                                   });
                                 }];
}
