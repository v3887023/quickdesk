// Explicitly enabled per session. The serial worker owns the temporary input device.
#include <fcntl.h>
#include <errno.h>
#include <unistd.h>

enum { microphoneSamples = 960, microphoneBytes = microphoneSamples * 2, microphoneBase64 = microphoneBytes / 3 * 4 };
static BOOL microphoneEnabled;
void runQuickDeskMicrophone(int input);
static dispatch_queue_t microphoneQueue;
static dispatch_group_t microphoneWorkers;
static int microphoneOutput = -1;

static NSData *decodeMicrophoneFrame(const char *line, size_t length) {
    if (length != microphoneBase64 + 2 || line[0] != 'M' || line[1] != ' ')
        return nil;
    NSString *text = [[NSString alloc] initWithBytes:line + 2 length:microphoneBase64 encoding:NSASCIIStringEncoding];
    NSData *pcm = text ? [[NSData alloc] initWithBase64EncodedString:text options:0] : nil;
    return pcm.length == microphoneBytes ? pcm : nil;
}

static void stopMicrophone(void) {
    if (microphoneOutput >= 0) {
        close(microphoneOutput);
        microphoneOutput = -1;
    }
}

static void startMicrophone(void) {
    if (!microphoneEnabled || microphoneOutput >= 0)
        return;
    if (@available(macOS 14.2, *)) {
        int channels[2];
        if (pipe(channels) < 0) {
            perror("mic pipe");
            return;
        }
        const int flags = fcntl(channels[1], F_GETFL);
        if (flags < 0 || fcntl(channels[1], F_SETFL, flags | O_NONBLOCK) < 0) {
            perror("mic pipe flags");
            close(channels[0]);
            close(channels[1]);
            return;
        }
        if (!microphoneQueue) {
            microphoneQueue = dispatch_queue_create("QuickView.remoteMicrophone", DISPATCH_QUEUE_SERIAL);
            microphoneWorkers = dispatch_group_create();
        }
        microphoneOutput = channels[1];
        const int input = channels[0];
        dispatch_group_async(microphoneWorkers, microphoneQueue, ^{ runQuickDeskMicrophone(input); });
    }
}

static void microphoneCommand(const char *line, size_t length) {
    if (!microphoneEnabled)
        return;
    if (length == 3 && line[0] == 'M' && line[1] == ' ') {
        if (line[2] == '1')
            startMicrophone();
        else if (line[2] == '0')
            stopMicrophone();
        return;
    }
    if (microphoneOutput < 0)
        return;
    NSData *pcm = decodeMicrophoneFrame(line, length);
    if (!pcm)
        return;
    ssize_t sent = write(microphoneOutput, pcm.bytes, microphoneBytes);
    if (sent != microphoneBytes && !(sent < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)))
        stopMicrophone();
}
