// Session-only helper. stdout carries cursor shapes, never positions or video.
// QVC1 + 1-byte width, height, hotspot x/y in points + 2x top-down BGRA.
#import <Cocoa/Cocoa.h>
#include <unistd.h>
#include "Lifetime.h"

static NSData *shape(NSCursor *cursor) {
    NSImage *image = cursor.image;
    NSSize s = image.size;
    NSPoint hot = cursor.hotSpot;
    if (!(s.width >= 1 && s.height >= 1 && s.width <= 96 && s.height <= 96))
        return nil;
    unsigned w = lround(s.width), h = lround(s.height);
    uint8_t header[8] = {
        'Q', 'V', 'C', '1', w, h, MIN(w - 1, MAX(0, lround(hot.x))), MIN(h - 1, MAX(0, lround(hot.y)))};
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

int main(int argc, const char *argv[]) {
    @autoreleasepool {
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyProhibited];
        NSData *arrow = shape(NSCursor.arrowCursor);
        NSData *last = nil;

        while (sessionLive(true, 0, heartbeatAge("pulse"), access("stop", F_OK) == 0)) {
            @autoreleasepool {
                NSData *next = shape(NSCursor.currentSystemCursor) ?: arrow;
                if (next && ![next isEqualToData:last]) {
                    if (fwrite(next.bytes, 1, next.length, stdout) != next.length || fflush(stdout))
                        return 1;
                    last = next;
                }
            }
            usleep(33000);
        }
    }
}
