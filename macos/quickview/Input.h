#import <ApplicationServices/ApplicationServices.h>
#include <Carbon/Carbon.h>
#include <stdatomic.h>

static atomic_bool capturePaused;
static atomic_bool forceKeyframe;
static atomic_bool audioMuted;
static atomic_long lastInjectedPasteboardCount = -1;
static void setLiveBitrateKbps(int kbps);
// Physical US key positions. Windows Ctrl maps to Command, Win maps to Control.
static int macKey(int vk) {
    const int letters[] = {0,  11, 8,  2,  14, 3, 5,  4,  34, 38, 40, 37, 46,
                           45, 31, 35, 12, 15, 1, 17, 32, 9,  13, 7,  16, 6};
    const int digits[] = {29, 18, 19, 20, 21, 23, 22, 26, 28, 25};
    const int fn[] = {122, 120, 99, 118, 96, 97, 98, 100, 101, 109, 103, 111};
    if (vk >= 'A' && vk <= 'Z')
        return letters[vk - 'A'];
    if (vk >= '0' && vk <= '9')
        return digits[vk - '0'];
    if (vk >= 96 && vk <= 105)
        return digits[vk - 96];
    if (vk >= 112 && vk <= 123)
        return fn[vk - 112];
    switch (vk) {
    case 8:
        return 51;
    case 9:
        return 48;
    case 13:
        return 36;
    case 16:
    case 160:
        return 56;
    case 161:
        return 60;
    case 17:
    case 162:
        return 55;
    case 163:
        return 54;
    case 18:
    case 164:
        return 58;
    case 165:
        return 61;
    case 20:
        return 57;
    case 91:
        return 59;
    case 92:
        return 62;
    case 106:
        return 67;
    case 107:
        return 69;
    case 109:
        return 78;
    case 110:
        return 65;
    case 111:
        return 75;
    case 27:
        return 53;
    case 32:
        return 49;
    case 33:
        return 116;
    case 34:
        return 121;
    case 35:
        return 119;
    case 36:
        return 115;
    case 37:
        return 123;
    case 38:
        return 126;
    case 39:
        return 124;
    case 40:
        return 125;
    case 46:
        return 117;
    case 186:
        return 41;
    case 187:
        return 24;
    case 188:
        return 43;
    case 189:
        return 27;
    case 190:
        return 47;
    case 191:
        return 44;
    case 192:
        return 50;
    case 219:
        return 33;
    case 220:
        return 42;
    case 221:
        return 30;
    case 222:
        return 39;
    default:
        return -1;
    }
}
static BOOL keys[128], buttons[5], canInput;
static CGPoint pos;
static CGRect captureRect;
static int width, height;
static void post(CGEventRef e) {
    if (!e)
        return;
    CGEventFlags f = ((keys[kVK_Command] || keys[kVK_RightCommand]) ? kCGEventFlagMaskCommand : 0) |
                     ((keys[kVK_Shift] || keys[kVK_RightShift]) ? kCGEventFlagMaskShift : 0) |
                     ((keys[kVK_Option] || keys[kVK_RightOption]) ? kCGEventFlagMaskAlternate : 0) |
                     ((keys[kVK_Control] || keys[kVK_RightControl]) ? kCGEventFlagMaskControl : 0) |
                     (keys[kVK_Function] ? kCGEventFlagMaskSecondaryFn : 0);
    CGEventSetFlags(e, f);
    CGEventPost(kCGHIDEventTap, e);
    CFRelease(e);
}
static void key(int k, BOOL down) {
    if (k < 0 || k >= 128 || (!down && !keys[k]))
        return;
    keys[k] = down;
    post(CGEventCreateKeyboardEvent(NULL, k, down));
}
static void button(int b, BOOL down) {
    static const CGEventType types[][2] = {{kCGEventLeftMouseUp, kCGEventLeftMouseDown},
                                           {kCGEventRightMouseUp, kCGEventRightMouseDown},
                                           {kCGEventOtherMouseUp, kCGEventOtherMouseDown},
                                           {kCGEventOtherMouseUp, kCGEventOtherMouseDown},
                                           {kCGEventOtherMouseUp, kCGEventOtherMouseDown}};
    static double last;
    static CGPoint click;
    static int count;
    if (b < 0 || b > 4 || buttons[b] == down)
        return;
    buttons[b] = down;
    CGEventRef e = CGEventCreateMouseEvent(NULL, types[b][down], pos, (CGMouseButton)b);
    if (down) {
        double now = NSProcessInfo.processInfo.systemUptime;
        count = (now - last < .4 && hypot(click.x - pos.x, click.y - pos.y) < 4) ? MIN(count + 1, 3) : 1;
        last = now;
        click = pos;
    }
    if (e) {
        CGEventSetIntegerValueField(e, kCGMouseEventClickState, count);
        if (b >= 2)
            CGEventSetIntegerValueField(e, kCGMouseEventButtonNumber, b);
    }
    post(e);
}
static void releaseAll(void) {
    for (int k = 0; k < 128; k++)
        if (keys[k])
            key(k, NO);
    for (int b = 0; b < 5; b++)
        if (buttons[b])
            button(b, NO);
}
static void setPasteboardBase64(const char *b64) {
    if (!b64 || !*b64)
        return;
    NSString *encoded = [NSString stringWithUTF8String:b64];
    if (!encoded.length)
        return;
    NSData *raw = [[NSData alloc] initWithBase64EncodedString:encoded options:0];
    if (!raw.length)
        return;
    NSString *str = [[NSString alloc] initWithData:raw encoding:NSUTF8StringEncoding];
    if (!str)
        return;
    NSPasteboard *pb = NSPasteboard.generalPasteboard;
    [pb clearContents];
    if ([pb setString:str forType:NSPasteboardTypeString]) {
        atomic_store(&lastInjectedPasteboardCount, (long)pb.changeCount);
    }
}
static void injectTextBase64(const char *b64) {
    if (!b64 || !*b64)
        return;
    NSString *encoded = [NSString stringWithUTF8String:b64];
    if (!encoded.length)
        return;
    NSData *raw = [[NSData alloc] initWithBase64EncodedString:encoded options:0];
    if (!raw.length)
        return;
    NSString *str = [[NSString alloc] initWithData:raw encoding:NSUTF8StringEncoding];
    if (!str.length)
        return;
    NSUInteger len = str.length;
    NSUInteger idx = 0;
    while (idx < len) {
        NSUInteger chunk = MIN((NSUInteger)20, len - idx);
        UniChar buf[20];
        [str getCharacters:buf range:NSMakeRange(idx, chunk)];
        CGEventRef down = CGEventCreateKeyboardEvent(NULL, 0, true);
        if (down) {
            CGEventKeyboardSetUnicodeString(down, (UniCharCount)chunk, buf);
            CGEventPost(kCGHIDEventTap, down);
            CFRelease(down);
        }
        CGEventRef up = CGEventCreateKeyboardEvent(NULL, 0, false);
        if (up) {
            CGEventKeyboardSetUnicodeString(up, (UniCharCount)chunk, buf);
            CGEventPost(kCGHIDEventTap, up);
            CFRelease(up);
        }
        idx += chunk;
    }
}
static void input(const char *line) {
    if (!canInput)
        return;
    int a, b;
    if (sscanf(line, "m %d %d", &a, &b) == 2 && a >= 0 && b >= 0 && a < width && b < height) {
        pos = CGPointMake(captureRect.origin.x + (double)a * captureRect.size.width / width,
                          captureRect.origin.y + (double)b * captureRect.size.height / height);
        int d = buttons[0] ? 0 : buttons[1] ? 1 : (buttons[2] || buttons[3] || buttons[4]) ? 2 : -1;
        int btn = buttons[0] ? 0 : buttons[1] ? 1 : buttons[2] ? 2 : buttons[3] ? 3 : buttons[4] ? 4 : 0;
        CGEventRef e = CGEventCreateMouseEvent(NULL,
                                               d < 0    ? kCGEventMouseMoved
                                               : d == 0 ? kCGEventLeftMouseDragged
                                               : d == 1 ? kCGEventRightMouseDragged
                                                        : kCGEventOtherMouseDragged,
                                               pos, (CGMouseButton)btn);
        if (e && btn >= 2)
            CGEventSetIntegerValueField(e, kCGMouseEventButtonNumber, btn);
        post(e);
    } else if (sscanf(line, "b %d %d", &a, &b) == 2)
        button(a, b != 0);
    else if (sscanf(line, "k %d %d", &a, &b) == 2)
        key(macKey(a), b != 0);
    else if (sscanf(line, "K %d %d", &a, &b) == 2 && (b == 0 || b == 1))
        key(a, b == 1);
    else if (sscanf(line, "w %d", &a) == 1)
        post(CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitLine, 1, MAX(-32, MIN(a, 32))));
    else if (sscanf(line, "h %d", &a) == 1)
        post(CGEventCreateScrollWheelEvent(NULL, kCGScrollEventUnitLine, 2, 0, MAX(-32, MIN(a, 32))));
    else if (line[0] == 't' && line[1] == ' ')
        injectTextBase64(line + 2);
    else if (line[0] == 'C' && line[1] == ' ')
        setPasteboardBase64(line + 2);
    else if (sscanf(line, "A %d", &a) == 1)
        atomic_store(&audioMuted, a == 0);
    else if (sscanf(line, "P %d", &a) == 1) {
        BOOL paused = a != 0;
        atomic_store(&capturePaused, paused);
        if (!paused)
            atomic_store(&forceKeyframe, true);
    } else if (sscanf(line, "B %d", &a) == 1)
        setLiveBitrateKbps(a);
    else if (line[0] == 'r')
        releaseAll();
}
