#pragma once
#include <windows.h>
#include <cstdio>

namespace quickview_host {

#ifndef WDA_EXCLUDEFROMCAPTURE
#define WDA_EXCLUDEFROMCAPTURE 0x00000011u
#endif

// Owned exclusively by msgThread (WinSta0\Default) so SetThreadDesktop is never called on it.
class PrivacyOverlay {
    HWND hwnd_ = nullptr;
    bool classRegistered_ = false;
    int lastX_ = 0, lastY_ = 0, lastW_ = 0, lastH_ = 0;

    static LRESULT CALLBACK wndProc(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
        if (msg == WM_ERASEBKGND) {
            RECT r{};
            GetClientRect(hwnd, &r);
            FillRect(reinterpret_cast<HDC>(wp), &r, static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH)));
            return 1;
        }
        return DefWindowProcW(hwnd, msg, wp, lp);
    }

public:
    bool enable() {
        if (hwnd_) {
            refreshBounds();
            return true;
        }
        HINSTANCE inst = GetModuleHandleW(nullptr);
        if (!classRegistered_) {
            WNDCLASSW wc{};
            wc.lpfnWndProc = wndProc;
            wc.hInstance = inst;
            wc.lpszClassName = L"QuickViewPrivacyShield";
            wc.hbrBackground = static_cast<HBRUSH>(GetStockObject(BLACK_BRUSH));
            RegisterClassW(&wc);
            classRegistered_ = true;
        }

        int vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        int vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        int vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        int vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if (vw <= 0 || vh <= 0) {
            vx = 0;
            vy = 0;
            vw = GetSystemMetrics(SM_CXSCREEN);
            vh = GetSystemMetrics(SM_CYSCREEN);
        }

        DWORD exStyle = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_TRANSPARENT |
                        WS_EX_LAYERED | WS_EX_NOACTIVATE;
        HWND hwnd = CreateWindowExW(exStyle, L"QuickViewPrivacyShield", L"", WS_POPUP,
                                    vx, vy, vw, vh, nullptr, nullptr, inst, nullptr);
        if (!hwnd)
            return false;

        SetLayeredWindowAttributes(hwnd, 0, 255, LWA_ALPHA);
        if (!SetWindowDisplayAffinity(hwnd, WDA_EXCLUDEFROMCAPTURE)) {
            fprintf(stderr, "PrivacyOverlay SetWindowDisplayAffinity failed err=%lu\n", GetLastError());
            DestroyWindow(hwnd);
            return false;
        }

        hwnd_ = hwnd;
        lastX_ = vx;
        lastY_ = vy;
        lastW_ = vw;
        lastH_ = vh;
        ShowWindow(hwnd_, SW_SHOWNOACTIVATE);
        SetWindowPos(hwnd_, HWND_TOPMOST, vx, vy, vw, vh, SWP_NOACTIVATE | SWP_SHOWWINDOW);
        fprintf(stderr, "PrivacyOverlay enabled %dx%d\n", vw, vh);
        return true;
    }

    void refreshBounds() {
        if (!hwnd_)
            return;
        int vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        int vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        int vw = GetSystemMetrics(SM_CXVIRTUALSCREEN);
        int vh = GetSystemMetrics(SM_CYVIRTUALSCREEN);
        if (vw <= 0 || vh <= 0)
            return;
        UINT flags = SWP_NOACTIVATE | SWP_SHOWWINDOW;
        if (vx == lastX_ && vy == lastY_ && vw == lastW_ && vh == lastH_)
            flags |= SWP_NOMOVE | SWP_NOSIZE;
        else {
            lastX_ = vx;
            lastY_ = vy;
            lastW_ = vw;
            lastH_ = vh;
        }
        SetWindowPos(hwnd_, HWND_TOPMOST, vx, vy, vw, vh, flags);
    }

    void disable() {
        if (hwnd_) {
            DestroyWindow(hwnd_);
            hwnd_ = nullptr;
            fprintf(stderr, "PrivacyOverlay disabled\n");
        }
    }

    ~PrivacyOverlay() { disable(); }
};

} // namespace quickview_host
