#define _CRT_RAND_S
#include <winsock2.h>
#include <ws2tcpip.h>
#include <windows.h>
#include <mfapi.h>
#include <timeapi.h>
#include <fcntl.h>
#include <io.h>
#include <share.h>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <filesystem>
#include <memory>
#include <mutex>
#include <string>
#include <thread>
#include <vector>

#include "ClipboardSync.h"
#include "DisplayModeGuard.h"
#include "DxgiCapture.h"
#include "H264Encoder.h"
#include "LoopbackAudio.h"
#include "PrivacyOverlay.h"
#include "VirtualDisplayGuard.h"
#include "WinInput.h"

namespace quickview_host {

static std::atomic<bool> g_stopping{false};
static SOCKET g_client = INVALID_SOCKET;
static std::mutex g_sendLock;
static constexpr int kExitCodeReconnectNeeded = 42;

static bool sendAll(const void *data, size_t len) {
    std::lock_guard<std::mutex> guard(g_sendLock);
    if (g_client == INVALID_SOCKET || g_stopping.load(std::memory_order_relaxed))
        return false;
    const char *p = static_cast<const char *>(data);
    while (len > 0) {
        int sent = send(g_client, p, int(len), 0);
        if (sent <= 0)
            return false;
        p += sent;
        len -= size_t(sent);
    }
    return len == 0;
}

static bool sendFramed(uint32_t flag, uint32_t seq, uint64_t tsUs, const void *payload, size_t len) {
    std::vector<BYTE> pkt(16 + len);
    uint32_t h[4] = {
        htonl(flag | uint32_t(len)),
        htonl(seq),
        htonl(uint32_t(tsUs >> 32)),
        htonl(uint32_t(tsUs & 0xFFFFFFFFULL)),
    };
    std::memcpy(pkt.data(), h, 16);
    if (len)
        std::memcpy(pkt.data() + 16, payload, len);
    return sendAll(pkt.data(), pkt.size());
}

static uint64_t nowUs() {
    using namespace std::chrono;
    return uint64_t(duration_cast<microseconds>(steady_clock::now().time_since_epoch()).count());
}

static std::string makeToken32() {
    static const char kHex[] = "0123456789abcdef";
    std::string tok;
    tok.reserve(32);
    for (int i = 0; i < 4; ++i) {
        unsigned int r = 0;
        rand_s(&r);
        for (int b = 0; b < 8; ++b)
            tok.push_back(kHex[(r >> (b * 4)) & 0xF]);
    }
    return tok;
}

static uint64_t hton64(uint64_t v) {
    return (uint64_t(htonl(uint32_t(v & 0xFFFFFFFFULL))) << 32) | htonl(uint32_t(v >> 32));
}

struct ClipLoopCtx {
    quickview::ClipboardSync *clip = nullptr;
    WinInput *input = nullptr;
    PrivacyOverlay *privacy = nullptr;
    HANDLE parentProc = nullptr;
    std::atomic<uint32_t> fileBatchSeq{0};
    std::atomic<bool> inFlightActive{false};
    std::mutex inFlightLock;
    std::wstring inFlightKey;
    HWND hwnd = nullptr;
};

static ClipLoopCtx g_clipCtx;
static constexpr UINT kClipApplyMsg = WM_APP + 10;
static constexpr UINT kPrivacyMsg = WM_APP + 11;

static void sendHostClipboard(HWND hwnd) {
    if (!g_clipCtx.clip || g_stopping.load(std::memory_order_relaxed))
        return;
    std::vector<std::wstring> files;
    bool busy = false;
    bool hasDrop = false;
    std::string skipReason;
    if (g_clipCtx.clip->captureFilesForMac(hwnd, files, &busy, &hasDrop, &skipReason)) {
        std::wstring key = quickview::ClipboardSync::filesKey(files);
        {
            std::lock_guard<std::mutex> guard(g_clipCtx.inFlightLock);
            if (g_clipCtx.inFlightActive.load(std::memory_order_relaxed) && key == g_clipCtx.inFlightKey)
                return;
            g_clipCtx.inFlightKey = key;
            g_clipCtx.inFlightActive.store(true, std::memory_order_relaxed);
        }
        uint32_t batchId = ++g_clipCtx.fileBatchSeq;
        std::thread([batchId, files = std::move(files)]() {
            uint32_t count = uint32_t(files.size());
            uint32_t sentCount = 0;
            uint64_t totalBytes = 0;
            fprintf(stderr, "QuickViewHost clip sending batch=%u files=%u\n", batchId, count);
            for (uint32_t idx = 0; idx < count && !g_stopping && g_clipCtx.fileBatchSeq.load() == batchId; ++idx) {
                std::filesystem::path fp(files[idx]);
                std::error_code ec;
                uint64_t fsz = std::filesystem::file_size(fp, ec);
                if (ec) {
                    fprintf(stderr, "QuickViewHost clip file_size failed batch=%u idx=%u\n", batchId, idx);
                    continue;
                }
                std::string nameUtf8 = quickview::ClipboardSync::wideToUtf8(fp.filename().wstring());
                if (nameUtf8.empty() || nameUtf8.size() > 1024)
                    continue;
                FILE *f = _wfsopen(files[idx].c_str(), L"rb", _SH_DENYNO);
                if (!f) {
                    fprintf(stderr, "QuickViewHost clip open failed errno=%d file=%s\n", errno, nameUtf8.c_str());
                    continue;
                }
                std::vector<BYTE> start(22 + nameUtf8.size());
                uint32_t bBE = htonl(batchId), iBE = htonl(idx), cBE = htonl(count);
                uint64_t sBE = hton64(fsz);
                uint16_t nBE = htons(uint16_t(nameUtf8.size()));
                std::memcpy(start.data(), &bBE, 4);
                std::memcpy(start.data() + 4, &iBE, 4);
                std::memcpy(start.data() + 8, &cBE, 4);
                std::memcpy(start.data() + 12, &sBE, 8);
                std::memcpy(start.data() + 20, &nBE, 2);
                std::memcpy(start.data() + 22, nameUtf8.data(), nameUtf8.size());
                if (!sendFramed(0x10000000u, 1, 0, start.data(), start.size())) {
                    fprintf(stderr, "QuickViewHost clip start send failed batch=%u idx=%u\n", batchId, idx);
                    fclose(f);
                    if (g_clipCtx.fileBatchSeq.load() == batchId)
                        g_clipCtx.inFlightActive.store(false, std::memory_order_relaxed);
                    return;
                }
                static constexpr size_t kChunkBytes = 32768;
                std::vector<BYTE> buf(8 + kChunkBytes);
                std::memcpy(buf.data(), &bBE, 4);
                std::memcpy(buf.data() + 4, &iBE, 4);
                size_t chunkIdx = 0;
                while (!g_stopping && g_clipCtx.fileBatchSeq.load() == batchId) {
                    size_t got = fread(buf.data() + 8, 1, kChunkBytes, f);
                    if (!got) break;
                    if (!sendFramed(0x10000000u, 2, 0, buf.data(), 8 + got)) {
                        fprintf(stderr, "QuickViewHost clip chunk send failed batch=%u idx=%u bytes=%llu\n",
                                batchId, idx, static_cast<unsigned long long>(totalBytes));
                        fclose(f);
                        if (g_clipCtx.fileBatchSeq.load() == batchId)
                            g_clipCtx.inFlightActive.store(false, std::memory_order_relaxed);
                        return;
                    }
                    totalBytes += got;
                    if ((++chunkIdx & 3u) == 0)
                        Sleep(1);
                }
                fclose(f);
                ++sentCount;
            }
            if (sentCount > 0 && !g_stopping && g_clipCtx.fileBatchSeq.load() == batchId) {
                uint32_t bBE = htonl(batchId);
                if (sendFramed(0x10000000u, 3, 0, &bBE, 4)) {
                    fprintf(stderr, "QuickViewHost clip sent batch=%u files=%u bytes=%llu\n",
                            batchId, sentCount, static_cast<unsigned long long>(totalBytes));
                } else {
                    fprintf(stderr, "QuickViewHost clip end send failed batch=%u\n", batchId);
                }
            }
            if (g_clipCtx.fileBatchSeq.load() == batchId)
                g_clipCtx.inFlightActive.store(false, std::memory_order_relaxed);
        }).detach();
        return;
    }
    if (busy || hasDrop) {
        static DWORD lastSkipSeq = 0;
        DWORD curSeq = GetClipboardSequenceNumber();
        if (curSeq != lastSkipSeq) {
            lastSkipSeq = curSeq;
            fprintf(stderr, "QuickViewHost clip seq=%lu drop=%d busy=%d skip=%s\n",
                    static_cast<unsigned long>(curSeq), hasDrop ? 1 : 0, busy ? 1 : 0,
                    skipReason.empty() ? "-" : skipReason.c_str());
        }
        return;
    }

    std::string utf8;
    if (g_clipCtx.clip->captureTextUtf8(hwnd, utf8, &busy) && !utf8.empty()) {
        sendFramed(0x20000000u, 0, 0, utf8.data(), utf8.size());
    }
}

static LRESULT CALLBACK clipWndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    if (msg == kClipApplyMsg) {
        if (g_clipCtx.clip)
            g_clipCtx.clip->applyIncoming(hwnd);
        return 0;
    }
    if (msg == kPrivacyMsg) {
        if (g_clipCtx.input && g_clipCtx.privacy) {
            int req = g_clipCtx.input->privacyToggleReq.exchange(-1, std::memory_order_relaxed);
            if (req == 1)
                g_clipCtx.privacy->enable();
            else if (req == 0)
                g_clipCtx.privacy->disable();
        }
        return 0;
    }
    if (msg == WM_CLIPBOARDUPDATE) {
        sendHostClipboard(hwnd);
        return 0;
    }
    if (msg == WM_QUERYENDSESSION) {
        return TRUE;
    }
    if (msg == WM_ENDSESSION) {
        if (wp != 0) {
            g_stopping.store(true, std::memory_order_relaxed);
            PostQuitMessage(0);
        }
        return 0;
    }
    if (msg == WM_CLOSE) {
        PostQuitMessage(0);
        return 0;
    }
    if (msg == WM_TIMER) {
        if (g_clipCtx.privacy)
            g_clipCtx.privacy->refreshBounds();
        if (g_clipCtx.clip) {
            g_clipCtx.clip->applyIncoming(hwnd);
            sendHostClipboard(hwnd);
        }
        if (g_stopping.load(std::memory_order_relaxed) ||
            (g_clipCtx.parentProc && WaitForSingleObject(g_clipCtx.parentProc, 0) == WAIT_OBJECT_0)) {
            g_stopping.store(true, std::memory_order_relaxed);
            PostQuitMessage(0);
        }
        return 0;
    }
    return DefWindowProc(hwnd, msg, wp, lp);
}

} // namespace quickview_host

int wmain(int argc, wchar_t **argv) {
    using namespace quickview_host;

    int bitrateKbps = 24000;
    bool enableAudio = true;
    bool privacyScreen = false;
    bool useVirtualDisplay = false;
    bool virtualDisplayOnly = false;
    DWORD parentPid = 0;
    UINT reqW = 0, reqH = 0;
    int reqDpi = 0;
    std::wstring logFile;

    for (int i = 1; i < argc; ++i) {
        std::wstring a = argv[i];
        if (a == L"--bitrate" && i + 1 < argc) {
            bitrateKbps = _wtoi(argv[++i]);
        } else if (a == L"--no-audio") {
            enableAudio = false;
        } else if (a == L"--privacy-screen") {
            privacyScreen = true;
        } else if (a == L"--virtual-display") {
            useVirtualDisplay = true;
        } else if (a == L"--virtual-display-only") {
            useVirtualDisplay = true;
            virtualDisplayOnly = true;
        } else if (a == L"--log-file" && i + 1 < argc) {
            logFile = argv[++i];
        } else if (a == L"--parent-pid" && i + 1 < argc) {
            parentPid = DWORD(_wtol(argv[++i]));
        } else if (a == L"--req-display" && i + 1 < argc) {
            unsigned w = 0, h = 0;
            int dpi = 0;
            if (swscanf_s(argv[++i], L"%ux%u@%d", &w, &h, &dpi) >= 2) {
                reqW = w;
                reqH = h;
                reqDpi = dpi;
            }
        }
    }

    if (!logFile.empty()) {
        std::wstring prevLog = logFile + L".prev";
        MoveFileExW(logFile.c_str(), prevLog.c_str(), MOVEFILE_REPLACE_EXISTING);
        HANDLE hLog = CreateFileW(logFile.c_str(), GENERIC_WRITE,
                                  FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr,
                                  CREATE_ALWAYS, FILE_ATTRIBUTE_NORMAL, nullptr);
        if (hLog != INVALID_HANDLE_VALUE) {
            int fd = _open_osfhandle(reinterpret_cast<intptr_t>(hLog), _O_WRONLY | _O_TEXT);
            if (fd != -1) {
                _dup2(fd, _fileno(stderr));
                _close(fd);
                setvbuf(stderr, nullptr, _IONBF, 0);
            } else {
                CloseHandle(hLog);
            }
        }
    }

    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    SetProcessShutdownParameters(0x100, 0);
    CoInitializeEx(nullptr, COINIT_MULTITHREADED);
    MFStartup(MF_VERSION);

    WSADATA ws{};
    if (WSAStartup(MAKEWORD(2, 2), &ws) != 0) {
        fprintf(stderr, "WSAStartup failed\n");
        return 1;
    }

    SOCKET srv = socket(AF_INET, SOCK_STREAM, IPPROTO_TCP);
    if (srv == INVALID_SOCKET) {
        fprintf(stderr, "socket failed\n");
        return 1;
    }
    sockaddr_in addr{};
    addr.sin_family = AF_INET;
    addr.sin_addr.s_addr = htonl(INADDR_LOOPBACK);
    addr.sin_port = 0;
    if (bind(srv, reinterpret_cast<sockaddr *>(&addr), sizeof(addr)) != 0 ||
        listen(srv, 1) != 0) {
        fprintf(stderr, "listen failed\n");
        closesocket(srv);
        return 1;
    }
    int addrLen = sizeof(addr);
    getsockname(srv, reinterpret_cast<sockaddr *>(&addr), &addrLen);
    USHORT port = ntohs(addr.sin_port);
    std::string token = makeToken32();

    printf("QUICKVIEW_HOST_READY %u %s\n", unsigned(port), token.c_str());
    fflush(stdout);

    fd_set rset;
    FD_ZERO(&rset);
    FD_SET(srv, &rset);
    timeval tv{10, 0};
    if (select(0, &rset, nullptr, nullptr, &tv) <= 0) {
        fprintf(stderr, "accept timeout\n");
        closesocket(srv);
        return 1;
    }
    g_client = accept(srv, nullptr, nullptr);
    closesocket(srv);
    if (g_client == INVALID_SOCKET) {
        fprintf(stderr, "accept failed\n");
        return 1;
    }

    int one = 1;
    setsockopt(g_client, IPPROTO_TCP, TCP_NODELAY, reinterpret_cast<const char *>(&one), sizeof(one));
    int rcvTimeout = 5000;
    setsockopt(g_client, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char *>(&rcvTimeout), sizeof(rcvTimeout));

    char gotToken[32]{};
    int got = 0;
    while (got < 32) {
        int r = recv(g_client, gotToken + got, 32 - got, 0);
        if (r <= 0) {
            fprintf(stderr, "token recv failed\n");
            closesocket(g_client);
            return 1;
        }
        got += r;
    }
    if (std::memcmp(gotToken, token.data(), 32) != 0) {
        fprintf(stderr, "token mismatch\n");
        closesocket(g_client);
        return 1;
    }
    rcvTimeout = 0;
    setsockopt(g_client, SOL_SOCKET, SO_RCVTIMEO, reinterpret_cast<const char *>(&rcvTimeout), sizeof(rcvTimeout));

    std::unique_ptr<VirtualDisplayGuard> vddGuard;
    if (useVirtualDisplay) {
        vddGuard = std::make_unique<VirtualDisplayGuard>(reqW, reqH, reqDpi, virtualDisplayOnly);
    }

    std::unique_ptr<DisplayModeGuard> displayGuard;
    if ((!vddGuard || !vddGuard->isActive()) && reqW >= 640 && reqH >= 480) {
        HDESK modeDesk = nullptr;
        std::wstring modeDeskName;
        syncThreadToInputDesktop(modeDesk, modeDeskName);
        displayGuard = std::make_unique<DisplayModeGuard>(reqW, reqH, reqDpi);
        if (modeDesk)
            CloseDesktop(modeDesk);
        if (displayGuard->didSwitch())
            Sleep(200);
    }

    int exitCode = 0;
    do {
        DxgiCapture capture;
        if (!capture.init()) {
            fprintf(stderr, "DxgiCapture init failed\n");
            exitCode = 1;
            break;
        }
        capture.setOnTopologyLost([&]() {
            if (!vddGuard)
                return false;
            bool ok = vddGuard->ensureVirtualOnlyActive();
            if (vddGuard->isTargetLost())
                capture.requestReconnect();
            return ok;
        });
        H264Encoder encoder;
        if (!encoder.init(capture.device(), capture.context(), capture.width(), capture.height(), bitrateKbps)) {
            fprintf(stderr, "H264Encoder init failed\n");
            exitCode = 1;
            break;
        }
        fprintf(stderr, "QuickViewHost pipeline: %ux%u gdi=%d hw_enc=%d vdd=%d phys_off=%d\n",
                capture.width(), capture.height(), capture.isGdi() ? 1 : 0,
                encoder.isHardware() ? 1 : 0,
                (vddGuard && vddGuard->isActive()) ? 1 : 0,
                (vddGuard && vddGuard->isPhysicalDisconnected()) ? 1 : 0);

        uint32_t wh[2] = {htonl(capture.width()), htonl(capture.height())};
        if (!sendAll(wh, 8)) {
            exitCode = 1;
            break;
        }
        auto initCursor = capture.initialCursor();
        if (!initCursor.empty())
            sendFramed(0x40000000u, 0, 0, initCursor.data(), initCursor.size());

        quickview::ClipboardSync clipSync;
        WinInput winInput(clipSync, capture.originX(), capture.originY(), capture.width(), capture.height());
        g_clipCtx.clip = &clipSync;
        g_clipCtx.input = &winInput;
        if (parentPid)
            g_clipCtx.parentProc = OpenProcess(SYNCHRONIZE, FALSE, parentPid);

        std::thread msgThread([&]() {
            HRESULT oleHr = OleInitialize(nullptr);
            PrivacyOverlay privacyOverlay;
            g_clipCtx.privacy = &privacyOverlay;
            WNDCLASSW wc{};
            wc.lpfnWndProc = clipWndProc;
            wc.lpszClassName = L"QuickViewHostClip";
            RegisterClassW(&wc);
            HWND hwnd = CreateWindowExW(0, wc.lpszClassName, L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, nullptr, nullptr);
            g_clipCtx.hwnd = hwnd;
            if (hwnd) {
                winInput.setClipWindow(hwnd, kClipApplyMsg);
                winInput.setPrivacyMsg(kPrivacyMsg);
                if (privacyScreen && !(vddGuard && vddGuard->isPhysicalDisconnected()))
                    privacyOverlay.enable();
                clipSync.initClipboardSeq();
                if (!AddClipboardFormatListener(hwnd))
                    fprintf(stderr, "QuickViewHost AddClipboardFormatListener failed err=%lu\n", GetLastError());
                SetTimer(hwnd, 1, 250, nullptr);
                MSG msg{};
                while (GetMessageW(&msg, nullptr, 0, 0) > 0)
                    DispatchMessageW(&msg);
                RemoveClipboardFormatListener(hwnd);
                DestroyWindow(hwnd);
            }
            g_clipCtx.hwnd = nullptr;
            g_clipCtx.privacy = nullptr;
            if (SUCCEEDED(oleHr))
                OleUninitialize();
        });

        LoopbackAudio audio;
        if (enableAudio) {
            audio.start([&](const void *bytes, size_t len) {
                if (winInput.audioMuted.load(std::memory_order_relaxed))
                    return true;
                return sendAll(bytes, len);
            });
        }

        std::thread inputThread([&]() {
            winInput.attachInputThread();
            std::string acc;
            char buf[8192];
            while (!g_stopping.load(std::memory_order_relaxed)) {
                int r = recv(g_client, buf, sizeof(buf), 0);
                if (r <= 0)
                    break;
                acc.append(buf, size_t(r));
                size_t pos = 0;
                while (true) {
                    size_t nl = acc.find('\n', pos);
                    if (nl == std::string::npos)
                        break;
                    acc[nl] = '\0';
                    winInput.handleLine(acc.data() + pos);
                    pos = nl + 1;
                }
                if (pos > 0)
                    acc.erase(0, pos);
                if (acc.size() > 1024 * 1024)
                    break;
            }
            winInput.detachInputThread();
            g_stopping.store(true, std::memory_order_relaxed);
        });

        bool fineTimer = timeBeginPeriod(1) == TIMERR_NOERROR;
        uint32_t seq = 0;
        uint64_t lastEncodeUs = 0;
        static constexpr uint64_t kMinFrameIntervalUs = 16667;
        std::vector<BYTE> annexB;
        std::vector<BYTE> cursorQvc1;
        int lastBitrate = bitrateKbps;
        int lastLockState = -1;
        auto sendLockStateIfChanged = [&](int curLock) -> bool {
            if (curLock == lastLockState)
                return true;
            lastLockState = curLock;
            BYTE lockPkt[8] = {'Q', 'V', 'L', 'K', BYTE(curLock), 0, 0, 0};
            return sendFramed(0x40000000u, 0, 0, lockPkt, sizeof(lockPkt));
        };
        if (!sendLockStateIfChanged(capture.isLockScreenDesktop() ? 1 : 0)) {
            g_stopping.store(true, std::memory_order_relaxed);
        }

        while (!g_stopping.load(std::memory_order_relaxed)) {
            int reqBr = winInput.requestedBitrateKbps.exchange(-1, std::memory_order_relaxed);
            if (reqBr >= 0) {
                int targetBr = (reqBr == 0) ? bitrateKbps : reqBr;
                if (targetBr != lastBitrate) {
                    lastBitrate = targetBr;
                    encoder.setBitrate(targetBr);
                    winInput.forceKeyframe.store(true, std::memory_order_relaxed);
                    fprintf(stderr, "QuickViewHost bitrate switched to %d kbps\n", targetBr);
                }
            }
            if (winInput.capturePaused.load(std::memory_order_relaxed)) {
                Sleep(50);
                continue;
            }
            uint64_t now = nowUs();
            if (lastEncodeUs && now - lastEncodeUs < kMinFrameIntervalUs) {
                uint64_t remainUs = kMinFrameIntervalUs - (now - lastEncodeUs);
                DWORD ms = DWORD(remainUs / 1000);
                if (ms > 0)
                    Sleep(ms);
                else
                    Sleep(1);
                continue;
            }
            bool hasNewFrame = false;
            if (!capture.acquire(16, hasNewFrame, cursorQvc1))
                break;
            if (!cursorQvc1.empty()) {
                if (!sendFramed(0x40000000u, 0, 0, cursorQvc1.data(), cursorQvc1.size()))
                    break;
            }
            if (!sendLockStateIfChanged(capture.isLockScreenDesktop() ? 1 : 0))
                break;
            bool forceIdr = (seq == 0) || winInput.forceKeyframe.exchange(false, std::memory_order_relaxed);
            if (hasNewFrame || forceIdr) {
                uint64_t ts = nowUs();
                if (encoder.encode(capture.frameTexture(), ts, forceIdr, annexB) && !annexB.empty()) {
                    lastEncodeUs = ts;
                    ++seq;
                    if (!sendFramed(0, seq, ts, annexB.data(), annexB.size()))
                        break;
                }
            }
        }

        g_stopping.store(true, std::memory_order_relaxed);
        if (capture.needsReconnect()) {
            exitCode = kExitCodeReconnectNeeded;
            printf("QUICKVIEW_HOST_RECONNECT\n");
            fflush(stdout);
        }
        if (fineTimer)
            timeEndPeriod(1);
        audio.stop();
        winInput.releaseAll();
        {
            std::lock_guard<std::mutex> guard(g_sendLock);
            if (g_client != INVALID_SOCKET) {
                shutdown(g_client, SD_BOTH);
                closesocket(g_client);
                g_client = INVALID_SOCKET;
            }
        }
        if (g_clipCtx.hwnd)
            PostMessage(g_clipCtx.hwnd, WM_CLOSE, 0, 0);
        if (inputThread.joinable())
            inputThread.join();
        if (msgThread.joinable())
            msgThread.join();
        g_clipCtx.clip = nullptr;
        g_clipCtx.input = nullptr;
        if (g_clipCtx.parentProc) {
            CloseHandle(g_clipCtx.parentProc);
            g_clipCtx.parentProc = nullptr;
        }
    } while (false);

    if (g_client != INVALID_SOCKET) {
        shutdown(g_client, SD_BOTH);
        closesocket(g_client);
        g_client = INVALID_SOCKET;
    }

    MFShutdown();
    CoUninitialize();
    WSACleanup();
    displayGuard.reset();
    if (exitCode == kExitCodeReconnectNeeded && vddGuard)
        vddGuard->skipPhysicalRestoreOnCleanup();
    vddGuard.reset();
    return exitCode;
}
