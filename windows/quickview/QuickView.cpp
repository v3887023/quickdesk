// QuickView: Win32 + Media Foundation H.264 + D3D11 NV12, over a loopback SSH forward.
#include "Renderer.h"
#include "Stream.h"
#include "Workspace.h"
#include <shellapi.h>
#include <mfapi.h>
#include <timeapi.h>
#include <thread>

namespace quickview {
using namespace std;

void fail(const char *msg) {
    fprintf(logFile, "ERROR %s\n", msg);
    fflush(logFile);
    resultCode = 1;
    if (window)
        PostMessage(window, endMessage, 0, 0);
}

void report() {
    static unsigned prevPackets, prevDecoded, prevShown, prevSkipped, prevHidden, prevGaps;
    static unsigned long long prevBytes;
    double dt = ms(tick) / 1000;
    tick = Clock::now();
    if (dt < 0.0001)
        return;
    unsigned n = packets, d = decoded, s = skipped, g = gaps;
    auto bytes = payload.load();
    sort(intervals.begin(), intervals.end());
    double p95 = intervals.empty() ? 0 : intervals[(intervals.size() * 95 - 1) / 100];
    double peak = intervals.empty() ? 0 : intervals.back();
    intervals.clear();
    sort(receiveToSubmit.begin(), receiveToSubmit.end());
    double lag = receiveToSubmit.empty() ? 0 : receiveToSubmit[(receiveToSubmit.size() * 95 - 1) / 100];
    receiveToSubmit.clear();
    double fps = (shown - prevShown) / dt;
    fprintf(logFile,
            "t=%.3f dt=%.3f recv=%u decode=%u present=%u fps=%.2f gaps=%u coalesced=%u hidden=%u p95_ms=%.2f "
            "max_ms=%.2f mbps=%.3f submit_p95_ms=%.2f path=%s\n",
            ms(start) / 1000, dt, n - prevPackets, d - prevDecoded, shown - prevShown, fps, g - prevGaps,
            s - prevSkipped, hidden - prevHidden, p95, peak, 0.000008 * (bytes - prevBytes) / dt, lag,
            pathLabel.c_str());
    fflush(logFile);
    wchar_t title[200];
    swprintf_s(title, L"QuickView    |    Mac    %u \u00d7 %u     \u2022     %.1f fps     \u2022     %hs     \u2022     %ls",
               width, height, fps, pathLabel.c_str(), embeddedCursor ? L"Mac 视频光标" : pointerStyle.label());
    SetWindowText(window, title);
    workspace::reportStats(width, height, fps, lag, g - prevGaps, pathLabel.c_str());
    {
        static int lastClipKind = 0; // 0=idle, 1=recv, 2=ready
        auto cp = clipboardSync.progress();
        if (cp.receiving && cp.total > 0) {
            lastClipKind = 1;
            workspace::reportClip("recv", cp.received, cp.total);
        } else if (cp.recentlyReady) {
            if (lastClipKind != 2) {
                lastClipKind = 2;
                workspace::reportClip("ready", cp.received, cp.total);
            }
        } else if (lastClipKind != 0) {
            lastClipKind = 0;
            workspace::reportClip("idle", 0, 0);
        }
    }
    prevPackets = n;
    prevDecoded = d;
    prevShown = shown;
    prevSkipped = s;
    prevHidden = hidden;
    prevGaps = g;
    prevBytes = bytes;
}

static void run(HINSTANCE instance, int argc, wchar_t **argv) {
    if (argc < 3 || wcscmp(argv[1], L"127.0.0.1"))
        throw runtime_error("Usage: QuickView.exe 127.0.0.1 PORT [--stats FILE] [--seconds N] [--snapshot "
                            "FILE.bmp] [--probe] [--latency] [--embedded-cursor] [--cursor-feed] [--large-pointer] "
                            "[--windows-pointer] [--software] [--immediate] [--size WIDTH]");
    int port = _wtoi(argv[2]);
    if (port < 1 || port > 65535)
        throw runtime_error("bad port");
    for (int i = 3; i < argc; i++) {
        wstring a = argv[i];
        if (a == L"--stats" && i + 1 < argc) {
            FILE *out = nullptr;
            if (_wfopen_s(&out, argv[++i], L"w"))
                throw runtime_error("could not open stats");
            logFile = out;
        } else if (a == L"--seconds" && i + 1 < argc)
            seconds = UINT(stoul(argv[++i]));
        else if (a == L"--snapshot" && i + 1 < argc)
            snapshot = argv[++i];
        else if (a == L"--size" && i + 1 < argc) {
            maxWidth = UINT(stoul(argv[++i]));
            if (maxWidth < 200 || maxWidth > 8192)
                throw runtime_error("bad size");
        } else if (a == L"--immediate")
            syncInterval = 0;
        else if (a == L"--probe")
            probe = true;
        else if (a == L"--latency")
            latencyProbe = probe = true;
        else if (a == L"--embedded-cursor")
            embeddedCursor = true;
        else if (a == L"--cursor-feed")
            cursorFeed = true;
        else if (a == L"--large-pointer")
            largePointer = true;
        else if (a == L"--windows-pointer")
            windowsPointer = true;
        else if (a == L"--software")
            software = true;
        else
            throw runtime_error("bad arguments");
    }
    viewParent = workspace::panelFromEnvironment();
    connectStream(port);
    OK(CoInitializeEx(nullptr, COINIT_MULTITHREADED));
    OK(MFStartup(MF_VERSION));
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    if (viewParent && !workspace::validPanel(viewParent))
        throw runtime_error("QuickView parent disappeared");
    if (viewParent)
        SetThreadDpiAwarenessContext(GetWindowDpiAwarenessContext(viewParent));
    WNDCLASS wc{};
    wc.hInstance = instance;
    wc.lpfnWndProc = onMessage;
    wc.lpszClassName = L"QuickView";
    wc.hCursor = LoadCursor(nullptr, IDC_ARROW);
    wc.hbrBackground = (HBRUSH)GetStockObject(BLACK_BRUSH);
    RegisterClass(&wc);
    if (viewParent) {
        RECT r{};
        if (!GetClientRect(viewParent, &r))
            throw runtime_error("QuickView parent disappeared");
        window = CreateWindowEx(0, wc.lpszClassName, L"QuickView    |    Mac",
                                WS_CHILD | WS_CLIPSIBLINGS | WS_TABSTOP, 0, 0,
                                max(1L, r.right), max(1L, r.bottom),
                                viewParent, nullptr, instance, nullptr);
        fprintf(logFile, "embedded parent=%p child=%p\n", (void *)viewParent, (void *)window);
    } else {
        RECT area{};
        SystemParametersInfo(SPI_GETWORKAREA, 0, &area, 0);
        double scale =
            min({1., 0.87 * (area.right - area.left) / width, 0.87 * (area.bottom - area.top) / height});
        if (maxWidth)
            scale = min(scale, double(maxWidth) / width);
        RECT r{0, 0, LONG(round(width * scale)), LONG(round(height * scale))};
        AdjustWindowRectExForDpi(&r, WS_OVERLAPPEDWINDOW, FALSE, 0, GetDpiForSystem());
        int w = r.right - r.left, h = r.bottom - r.top;
        window = CreateWindowEx(probe ? WS_EX_NOACTIVATE : 0, wc.lpszClassName, L"QuickView    |    Mac",
                                WS_OVERLAPPEDWINDOW, (area.left + area.right - w) / 2,
                                (area.top + area.bottom - h) / 2, w, h, nullptr, nullptr, instance, nullptr);
    }
    if (!window)
        throw runtime_error("CreateWindow failed");
    if (!probe) {
        clipWindow = CreateWindowExW(0, L"STATIC", L"", 0, 0, 0, 0, 0, HWND_MESSAGE, nullptr, instance, nullptr);
        AddClipboardFormatListener(window);
        fullscreenHotkeys.install(window, viewParent, [](UINT vk, bool down) {
            if (hasImage && !stopping) {
                char buf[32];
                int n = sprintf_s(buf, "k %d %d\n", int(vk), int(down));
                if (!transmit(buf, n))
                    PostMessage(window, endMessage, 0, 0);
            }
        });
    }
    if (workspace::owner)
        ownerProcess = OpenProcess(SYNCHRONIZE, FALSE, workspace::owner);
    if (!embeddedCursor) {
        if (cursorFeed) pointerStyle.init(window,logFile,largePointer,windowsPointer);
        else pointerStyle.enableInline(window,logFile,largePointer,windowsPointer);
    }
    initGpu();
    RECT client{};
    GetClientRect(window, &client);
    fprintf(logFile, "window=%ldx%ld cursor=%s\n", client.right, client.bottom,
            embeddedCursor ? "embedded" : "local");
    bool fineTimer = timeBeginPeriod(1) == TIMERR_NOERROR;
    start = tick = Clock::now();
    ShowWindow(window, (viewParent || probe) ? SW_SHOWNOACTIVATE : SW_SHOW);
    if (!SetTimer(window, 1, cursorFeed ? 16 : 40, nullptr))
        throw runtime_error("timer creation failed");
    workspace::announce(window, viewParent, width, height);
    thread worker(stream);
    MSG msg{};
    while (GetMessage(&msg, nullptr, 0, 0) > 0)
        DispatchMessage(&msg);
    stopping = true;
    shutdown(sock, SD_BOTH);
    if (sock != INVALID_SOCKET) {
        closesocket(sock);
        sock = INVALID_SOCKET;
    }
    worker.join();
    if (ownerProcess) {
        CloseHandle(ownerProcess);
        ownerProcess = nullptr;
    }
    if (fineTimer)
        timeEndPeriod(1);
    report();
    if (latencyProbe) {
        sort(clickTimes.begin(),clickTimes.end());
        if (clickTimes.size()!=20) {
            fprintf(logFile,"LATENCY incomplete count=%zu\n",clickTimes.size());
            resultCode=1;
        } else {
            fprintf(logFile,"LATENCY n=20 median_ms=%.2f p95_ms=%.2f max_ms=%.2f\n",
                (clickTimes[9]+clickTimes[10])*.5,clickTimes[18],clickTimes.back());
        }
    }
    fprintf(logFile,
            "TOTAL dt=%.3f recv=%u decode=%u present=%u gaps=%u coalesced=%u hidden=%u resize=%u path=%s\n",
            ms(start) / 1000, packets.load(), decoded.load(), shown, gaps.load(), skipped.load(), hidden,
            redisplays, pathLabel.c_str());
    if ((!shown && !(viewParent && decoded.load())) || !snapshot.empty() || (probe && !probeSent))
        resultCode = 1;
    takePicture().sample.Reset();
    fullscreenHotkeys.uninstall();
    if (IsWindow(window))
        DestroyWindow(window);
    if (clipWindow && IsWindow(clipWindow)) {
        DestroyWindow(clipWindow);
        clipWindow = nullptr;
    }
    MFShutdown();
    CoUninitialize();
}
} // namespace quickview

int WINAPI wWinMain(HINSTANCE instance, HINSTANCE, PWSTR, int) {
    using namespace quickview;
    SetErrorMode(SEM_FAILCRITICALERRORS | SEM_NOGPFAULTERRORBOX | SEM_NOOPENFILEERRORBOX);
    int argc = 0;
    auto argv = CommandLineToArgvW(GetCommandLineW(), &argc);
    try {
        run(instance, argc, argv);
    } catch (const std::exception &e) {
        fail(e.what());
    }
    if (sock != INVALID_SOCKET)
        closesocket(sock);
    WSACleanup();
    LocalFree(argv);
    if (logFile != stderr)
        fclose(logFile);
    return resultCode;
}
