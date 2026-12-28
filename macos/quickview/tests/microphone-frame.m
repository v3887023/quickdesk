#import <Foundation/Foundation.h>
#include <assert.h>

#import "../RemoteMicrophone.h"

static unsigned completedStreams;
static size_t received[2];
static uint8_t lastByte[2];

// Exercise the actual session pipe without opening a device or prompting for permission.
void runQuickDeskMicrophone(int input) {
    assert(completedStreams < 2);
    unsigned stream = completedStreams++;
    uint8_t buffer[256];
    ssize_t count;
    while ((count = read(input, buffer, sizeof(buffer))) > 0) {
        received[stream] += (size_t)count;
        lastByte[stream] = buffer[count - 1];
    }
    assert(count == 0);
    close(input);
}

int main(void) {
    @autoreleasepool {
        NSMutableData *sound = [NSMutableData dataWithLength:microphoneBytes];
        ((uint8_t *)sound.mutableBytes)[microphoneBytes - 1] = 0xa7;
        NSString *line = [@"M " stringByAppendingString:[sound base64EncodedStringWithOptions:0]];
        assert([decodeMicrophoneFrame(line.UTF8String, line.length) isEqualToData:sound]);
        assert(!decodeMicrophoneFrame(line.UTF8String, line.length - 1));
        assert(!decodeMicrophoneFrame("M 1", 3));
        microphoneCommand("M 1", 3);
        assert(microphoneOutput < 0);

        microphoneEnabled = YES;
        for (unsigned stream = 0; stream < 2; stream++) {
            microphoneCommand("M 1", 3);
            assert(microphoneOutput >= 0);
            microphoneCommand(line.UTF8String, line.length);
            microphoneCommand("M 0", 3);
            assert(microphoneOutput < 0);
            microphoneCommand(line.UTF8String, line.length);
        }
        assert(dispatch_group_wait(microphoneWorkers, dispatch_time(DISPATCH_TIME_NOW, NSEC_PER_SEC)) == 0);
        assert(completedStreams == 2);
        for (unsigned stream = 0; stream < 2; stream++) {
            assert(received[stream] == microphoneBytes);
            assert(lastByte[stream] == 0xa7);
        }
        puts("QuickView: remote microphone starts explicitly, transfers complete frames, and drains on stop");
    }
}
