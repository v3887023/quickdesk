#import <Cocoa/Cocoa.h>
#include <sys/stat.h>
#include "Lifetime.h"
#import "Input.h"
#import "Video.h"
#import "RemoteMicrophone.h"

static NSString *dir;
static NSStatusItem *item;
#import "Session.h"

@interface Delegate : NSObject <NSApplicationDelegate>
@end
@implementation Delegate
- (void)applicationDidFinishLaunching:(NSNotification *)note {
    item = [NSStatusBar.systemStatusBar statusItemWithLength:NSVariableStatusItemLength];
    item.menu = [NSMenu new];
    [item.menu addItemWithTitle:@"停止共享并退出" action:@selector(terminate:) keyEquivalent:@"q"];
    BOOL screen = CGPreflightScreenCaptureAccess();
    BOOL ax = AXIsProcessTrusted();
    if (!dir) {
        // 手动打开只负责引导授权，不监听、不采集。
        item.button.title = @"QuickDesk · 授权";
        if (!screen)
            CGRequestScreenCaptureAccess();
        if (!ax)
            AXIsProcessTrustedWithOptions((__bridge CFDictionaryRef)
                                              @{ID(kAXTrustedCheckOptionPrompt) : @YES});
        const double start = NSProcessInfo.processInfo.systemUptime;
        [NSTimer scheduledTimerWithTimeInterval:2
                                        repeats:YES
                                          block:^(NSTimer *timer) {
                                            if ((CGPreflightScreenCaptureAccess() && AXIsProcessTrusted()) ||
                                                NSProcessInfo.processInfo.systemUptime - start >= 600)
                                                quit();
                                          }];
        return;
    }
    fprintf(stderr, "screen=%d accessibility=%d\n", screen, ax);
    if (!screen || !ax) {
        quit();
        return;
    }
    item.button.title = @"QuickDesk · 等待连接";
    NSString *pulse = [dir stringByAppendingPathComponent:@"pulse"];
    NSString *stop = [dir stringByAppendingPathComponent:@"stop"];
    const double start = NSProcessInfo.processInfo.systemUptime;
    [NSTimer
        scheduledTimerWithTimeInterval:1
                               repeats:YES
                                 block:^(NSTimer *timer) {
#ifdef QD_UNIFIED_APP
                                   if (![NSUserDefaults.standardUserDefaults boolForKey:@"HostEnabled"]) {
                                       quit();
                                       return;
                                   }
#endif
                                   if (!sessionLive(fd >= 0, NSProcessInfo.processInfo.systemUptime - start,
                                                    heartbeatAge(pulse.fileSystemRepresentation),
                                                    [NSFileManager.defaultManager fileExistsAtPath:stop]))
                                       quit();
                                 }];
    dispatch_async(dispatch_get_global_queue(QOS_CLASS_USER_INITIATED, 0), ^{
      listenLocal();
    });
}
- (void)applicationWillTerminate:(NSNotification *)note {
    [cursorTimer invalidate];
    cursorTimer = nil;
    [clipboardTimer invalidate];
    clipboardTimer = nil;
    stopMicrophone();
    releaseAll();
    if (fd >= 0)
        shutdown(fd, SHUT_RDWR);
    if (microphoneWorkers && dispatch_group_wait(microphoneWorkers, dispatch_time(DISPATCH_TIME_NOW, 2 * NSEC_PER_SEC)))
        fprintf(stderr, "mic cleanup timed out\n");
    if (dir)
        fprintf(stderr, "end capture=%u sent=%u errors=%u\n", atomic_load(&captured), atomic_load(&encoded),
                atomic_load(&errors));
}
@end

#ifdef QD_UNIFIED_APP
int QDRunHost(int argc, char **argv) {
#else
int main(int argc, const char **argv) {
#endif
    @autoreleasepool {
        if (argc >= 3 && argc <= 10 && strcmp(argv[2], "desktop") == 0) {
            for (int i = 3; i < argc; i++) {
                if (strcmp(argv[i], "audio") == 0 && !audioEnabled)
                    audioEnabled = YES;
                else if (strcmp(argv[i], "microphone") == 0 && !microphoneEnabled)
                    microphoneEnabled = YES;
                else if (strcmp(argv[i], "retina") == 0 && !retinaEnabled)
                    retinaEnabled = YES;
                else if (strcmp(argv[i], "shows-cursor") == 0 && !showsCursorEnabled)
                    showsCursorEnabled = YES;
                else if (strcmp(argv[i], "cursor-stream") == 0 && !cursorStreamEnabled)
                    cursorStreamEnabled = YES;
                else if (strncmp(argv[i], "bitrate=", 8) == 0 && !targetBitrateKbps)
                    targetBitrateKbps = atoi(argv[i] + 8);
                else
                    return 2;
            }
            dir = @(argv[1]);
            struct stat st;
            if (lstat(dir.fileSystemRepresentation, &st) || !S_ISDIR(st.st_mode) || st.st_uid != getuid() ||
                (st.st_mode & 077))
                return 2;
            umask(077);
            if (!freopen([dir stringByAppendingPathComponent:@"host.log"].fileSystemRepresentation, "w",
                         stderr))
                return 2;
            setbuf(stderr, NULL);
#ifdef QD_UNIFIED_APP
            if (![NSUserDefaults.standardUserDefaults boolForKey:@"HostEnabled"]) {
                fputs("disabled\n", stderr);
                return 2;
            }
#endif
            signal(SIGPIPE, SIG_IGN);
        } else if (argc != 1) {
            return 2;
        }
        [NSApplication sharedApplication];
        [NSApp setActivationPolicy:NSApplicationActivationPolicyAccessory];
        Delegate *d = [Delegate new];
        NSApp.delegate = d;
        [NSApp run];
    }
    return 0;
}
