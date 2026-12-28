#pragma once
// 一个查看器进程对应一个会话。窗口、光标、计时与显示状态只在 UI 线程写入。
// 网络线程使用下列原子计数器，解码结果经 Renderer 的单帧队列交接。
#include <winsock2.h>
#include <windows.h>
#include <atomic>
#include <chrono>
#include <cstdio>
#include <stdexcept>
#include <string>
#include <vector>
#include "AudioPlayer.h"
#include "ClipboardSync.h"
#include "FullscreenHotkeys.h"
#include "MacCursor.h"

namespace quickview {
using Clock = std::chrono::steady_clock;
using Time = Clock::time_point;
inline double ms(Time t) { return std::chrono::duration<double, std::milli>(Clock::now() - t).count(); }

inline void check(HRESULT hr, const char *what) {
    if (FAILED(hr)) {
        char s[200];
        sprintf_s(s, "%s HRESULT=0x%08lx", what, hr);
        throw std::runtime_error(s);
    }
}
#define OK(x) check((x), #x)

inline HWND window;
inline HWND viewParent;
inline bool visibleInHost(HWND hwnd) {
    return IsWindowVisible(hwnd) && !IsIconic(GetAncestor(hwnd, GA_ROOT));
}
inline FILE *logFile = stderr;
inline UINT width, height, seconds, maxWidth, syncInterval = 1;
inline bool probe, probeSent, software;
inline bool embeddedCursor, latencyProbe;
inline bool cursorFeed, largePointer, windowsPointer;
inline MacCursor pointerStyle;
inline ClipboardSync clipboardSync;
inline AudioPlayer audioPlayer;
inline FullscreenHotkeys fullscreenHotkeys;
inline HANDLE ownerProcess = nullptr;
inline HWND clipWindow = nullptr;
inline bool awaitingChange;
inline unsigned clickCount;
inline std::vector<double> clickTimes;
inline Time clickTime;
inline std::wstring snapshot;
inline std::atomic<bool> stopping = false;
inline std::atomic<int> resultCode = 0;
inline std::atomic<unsigned> packets = 0, decoded = 0, skipped = 0, gaps = 0;
inline std::atomic<unsigned long long> payload = 0;
inline unsigned shown, hidden, redisplays;
inline Time start, tick, lastPresent, probeTime;
inline std::vector<double> intervals, receiveToSubmit;
inline constexpr UINT frameMessage = WM_APP + 1, endMessage = WM_APP + 2, cursorUpdateMessage = WM_APP + 3,
                       clipboardUpdateMessage = WM_APP + 4;
inline std::string pathLabel = "starting";

void fail(const char *msg);
void report();
LRESULT CALLBACK onMessage(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp);
} // namespace quickview
