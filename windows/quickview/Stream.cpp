// 经 SSH 回环端口验证单次令牌、接收视频和发送输入。
#include "Stream.h"
#include "Decoder.h"
#include "LowDelay.h"
#include "Workspace.h"
#include <memory>
#include <mutex>

namespace quickview {
using namespace std;

SOCKET sock = INVALID_SOCKET;
static mutex transmitLock;

static bool receive(void *data, int n, bool handshake = false) {
    char *p = (char *)data;
    while (n > 0 && !stopping) {
        // shutdown(SD_BOTH) does not always cancel a synchronous recv on
        // another Windows thread. Check for a local close on an idle desktop.
        if (!handshake) {
            fd_set readSet;
            FD_ZERO(&readSet);
            FD_SET(sock, &readSet);
            timeval limit{0, 50000};
            int r = select(0, &readSet, nullptr, nullptr, &limit);
            if (r == SOCKET_ERROR)
                throw runtime_error("socket wait failed");
            if (!r)
                continue;
        }
        int len = recv(sock, p, n, 0);
        if (len == SOCKET_ERROR)
            throw runtime_error("receive failed: Winsock " + to_string(WSAGetLastError()));
        if (len == 0 && p != data)
            throw runtime_error("truncated message");
        if (len == 0)
            return false;
        n -= len;
        p += len;
    }
    return n == 0;
}
bool transmit(const char *p, int n) {
    lock_guard<mutex> guard(transmitLock);
    while (n > 0 && !stopping) {
        int len = send(sock, p, n, 0);
        if (len <= 0)
            return false;
        n -= len;
        p += len;
    }
    return n == 0;
}

void connectStream(int port) {
    char token[33]{};
    if (GetEnvironmentVariableA("QUICKVIEW_TOKEN", token, sizeof token) != 32)
        throw runtime_error("QUICKVIEW_TOKEN must be 32 ASCII chars");
    SetEnvironmentVariableA("QUICKVIEW_TOKEN", nullptr);
    WSADATA ws{};
    if (WSAStartup(MAKEWORD(2, 2), &ws))
        throw runtime_error("Winsock startup");
    sock = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_port = htons(u_short(port));
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    if (connect(sock, (sockaddr *)&addr, sizeof(addr)))
        throw runtime_error("loopback connection failed");
    int one = 1, timeout = 12000, sendTime = 5000;
    setsockopt(sock, IPPROTO_TCP, TCP_NODELAY, (char *)&one, sizeof one);
    setsockopt(sock, SOL_SOCKET, SO_SNDTIMEO, (char *)&sendTime, sizeof sendTime);
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, (char *)&timeout, sizeof timeout);
    if (!transmit(token, 32))
        throw runtime_error("token send failed");
    SecureZeroMemory(token, sizeof token);
    uint32_t dims[2];
    if (!receive(dims, 8, true))
        throw runtime_error("no stream header");
    timeout = 0;
    setsockopt(sock, SOL_SOCKET, SO_RCVTIMEO, (char *)&timeout, sizeof timeout);
    width = ntohl(dims[0]);
    height = ntohl(dims[1]);
    if (!width || !height || width > 8192 || height > 8192 || ((width | height) & 1))
        throw runtime_error("invalid stream dimensions");
}

void command(const char *fmt, int a, int b) {
    char buf[80];
    int n = sprintf_s(buf, fmt, a, b);
    if (!transmit(buf, n))
        PostMessage(window, endMessage, 0, 0);
}
void stream() {
    try {
        OK(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
        unique_ptr<Decoder> decoder;
        try {
            decoder = make_unique<Decoder>();
        } catch (const exception &e) {
            if (software)
                throw;
            fprintf(logFile, "D3D decoder unavailable: %s, retry CPU\n", e.what());
            software = true;
            decoder = make_unique<Decoder>();
        }
        vector<BYTE> data;
        uint32_t h[4], prev = 0;
        Time prevIn{}, prevOut{};
        uint64_t prevStamp = 0;
        while (!stopping && receive(h, 16)) {
            unsigned n = ntohl(h[0]), seq = ntohl(h[1]);
            if (n & 0x80000000u) {
                unsigned alen = n & 0x7FFFFFFFu;
                if (!alen || alen > 1024 * 1024)
                    throw runtime_error("invalid audio length");
                data.resize(alen);
                if (!receive(data.data(), int(alen)))
                    throw runtime_error("missing audio payload");
                if (!probe)
                    audioPlayer.push(data.data(), alen, seq == 1);
                continue;
            }
            if (n & 0x40000000u) {
                unsigned clen = n & 0x3FFFFFFFu;
                if (clen < 8 || clen > 1024 * 1024)
                    throw runtime_error("invalid cursor length");
                data.resize(clen);
                if (!receive(data.data(), int(clen)))
                    throw runtime_error("missing cursor payload");
                if (!embeddedCursor) {
                    pointerStyle.pushInline(data.data(), clen);
                    if (window)
                        PostMessage(window, cursorUpdateMessage, 0, 0);
                }
                continue;
            }
            if (n & 0x20000000u) {
                unsigned tlen = n & 0x1FFFFFFFu;
                if (!tlen || tlen > 512 * 1024)
                    throw runtime_error("invalid clipboard length");
                data.resize(tlen);
                if (!receive(data.data(), int(tlen)))
                    throw runtime_error("missing clipboard payload");
                if (!probe) {
                    clipboardSync.pushFromMac(reinterpret_cast<const char *>(data.data()), tlen);
                    if (window)
                        PostMessage(window, clipboardUpdateMessage, 0, 0);
                }
                continue;
            }
            if (n & 0x10000000u) {
                unsigned flen = n & 0x0FFFFFFFu;
                if (!flen || flen > 1024 * 1024)
                    throw runtime_error("invalid file clipboard length");
                data.resize(flen);
                if (!receive(data.data(), int(flen)))
                    throw runtime_error("missing file clipboard payload");
                if (!probe) {
                    static uint64_t lastReportedBytes = 0;
                    bool ready = clipboardSync.handleMacFilePacket(seq, data.data(), flen);
                    if (seq == 1) {
                        auto cp = clipboardSync.progress();
                        lastReportedBytes = cp.received;
                        fprintf(logFile, "clip recv start total=%llu\n",
                                static_cast<unsigned long long>(cp.total));
                        workspace::reportClip("recv", cp.received, cp.total);
                    } else if (seq == 2) {
                        auto cp = clipboardSync.progress();
                        if (cp.received >= lastReportedBytes + 262144) {
                            lastReportedBytes = cp.received;
                            workspace::reportClip("recv", cp.received, cp.total);
                        }
                    } else if (seq == 3) {
                        auto cp = clipboardSync.progress();
                        fprintf(logFile, "clip recv done ready=%d bytes=%llu/%llu\n",
                                ready ? 1 : 0,
                                static_cast<unsigned long long>(cp.received),
                                static_cast<unsigned long long>(cp.total));
                    }
                    if (ready && window)
                        PostMessage(window, clipboardUpdateMessage, 0, 0);
                }
                continue;
            }
            if (!n || n > 32 * 1024 * 1024)
                throw runtime_error("invalid length");
            data.resize(n);
            if (!receive(data.data(), int(n)))
                throw runtime_error("missing packet payload");
            auto received = Clock::now();
            uint64_t stamp = (uint64_t(ntohl(h[2])) << 32) | ntohl(h[3]);
            double delta = chrono::duration<double,milli>(received-prevIn).count();
            if (prev && delta > 45)
                fprintf(logFile, "recv stall seq=%u packet=%u dt_ms=%.2f capture_dt_ms=%.2f\n", seq,n,delta,
                        double(int64_t(stamp-prevStamp))/1000);
            prevIn=received;
            prevStamp=stamp;
            unsigned before=decoded.load();
            if (packets && seq - prev > 1 && seq - prev < 0x80000000u)
                gaps += seq - prev - 1;
            prev = seq;
            packets++;
            payload += n;
            if (quickview::describeLowDelay(data) && seq == 1)
                fprintf(logFile, "H264: declared no reordering for single-reference VideoToolbox stream\n");
            try {
                decoder->push(data, received);
            } catch (const exception &e) {
                if (software || decoded)
                    throw;
                fprintf(logFile, "Hardware init failed: %s, retry CPU\n", e.what());
                software = true;
                decoder.reset();
                decoder = make_unique<Decoder>();
                decoder->push(data, received);
            }
            // The transform may finish asynchronously even in low-latency mode.
            // Poll the outstanding picture briefly so a static desktop updates too.
            for (int i = 0; i < 64 && decoded < packets && !stopping; i++) {
                unsigned long queued = 0;
                if (ioctlsocket(sock, FIONREAD, &queued) || queued)
                    break;
                Sleep(1);
                decoder->drain(received);
            }
            if (decoded.load()!=before) {
                if (decoded.load()-before>1 || (before && ms(prevOut)>55) || !before)
                    fprintf(logFile,"decoder seq=%u produced=%u pending=%u dt_ms=%.2f\n",seq,
                            decoded.load()-before, packets.load()-decoded.load(),before ? ms(prevOut):0);
                prevOut=Clock::now();
            }
        }
        if (!stopping) {
            decoder->mft->ProcessMessage(MFT_MESSAGE_COMMAND_DRAIN, 0);
            decoder->drain(Clock::now());
        }
        decoder.reset();
        audioPlayer.stop();
        CoUninitialize();
        PostMessage(window, endMessage, 0, 0);
    } catch (const exception &e) {
        if (!stopping)
            fail(e.what());
    }
}
} // namespace quickview
