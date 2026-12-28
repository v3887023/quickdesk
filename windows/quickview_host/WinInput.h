#pragma once
#include <windows.h>
#include "ClipboardSync.h"
#include "DesktopSwitch.h"
#include <algorithm>
#include <atomic>
#include <cstdio>
#include <cstring>
#include <string>
#include <vector>

namespace quickview_host {

class WinInput {
    int originX_ = 0, originY_ = 0;
    UINT width_ = 1920, height_ = 1080;
    bool keys_[256]{};
    bool buttons_[5]{};
    quickview::ClipboardSync &clip_;
    HWND clipHwnd_ = nullptr;
    HDESK inputDesk_ = nullptr;
    std::wstring inputDeskName_;
    ULONGLONG lastDeskSyncMs_ = 0;

    void ensureInputDesktop(ULONGLONG minIntervalMs = 120) {
        ULONGLONG now = GetTickCount64();
        if (lastDeskSyncMs_ == 0 || now - lastDeskSyncMs_ >= minIntervalMs) {
            lastDeskSyncMs_ = now;
            if (syncThreadToInputDesktop(inputDesk_, inputDeskName_)) {
                fprintf(stderr, "WinInput switched desktop=%ls\n", inputDeskName_.c_str());
            }
        }
    }

    static bool isExtendedVk(UINT vk) {
        switch (vk) {
        case VK_INSERT: case VK_DELETE: case VK_HOME: case VK_END:
        case VK_PRIOR: case VK_NEXT: case VK_LEFT: case VK_RIGHT:
        case VK_UP: case VK_DOWN: case VK_DIVIDE: case VK_NUMLOCK:
        case VK_RCONTROL: case VK_RMENU: case VK_LWIN: case VK_RWIN: case VK_APPS:
            return true;
        default:
            return false;
        }
    }

    static std::vector<BYTE> decodeBase64(const char *b64) {
        static const int kDec[256] = {
            -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
            -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,62,-1,-1,-1,63,52,53,54,55,56,57,58,59,60,61,-1,-1,-1,-1,-1,-1,
            -1, 0, 1, 2, 3, 4, 5, 6, 7, 8, 9,10,11,12,13,14,15,16,17,18,19,20,21,22,23,24,25,-1,-1,-1,-1,-1,
            -1,26,27,28,29,30,31,32,33,34,35,36,37,38,39,40,41,42,43,44,45,46,47,48,49,50,51,-1,-1,-1,-1,-1,
            -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
            -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
            -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
            -1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,-1,
        };
        std::vector<BYTE> out;
        if (!b64) return out;
        uint32_t val = 0;
        int valb = -8;
        for (const unsigned char *p = reinterpret_cast<const unsigned char *>(b64); *p; ++p) {
            if (*p == '=') break;
            int d = kDec[*p];
            if (d == -1) continue;
            val = (val << 6) + uint32_t(d);
            valb += 6;
            if (valb >= 0) {
                out.push_back(BYTE((val >> valb) & 0xFF));
                valb -= 8;
            }
        }
        return out;
    }

    static uint16_t writeBE16(uint16_t v) { return htons(v); }
    static uint32_t writeBE32(uint32_t v) { return htonl(v); }
    static uint64_t writeBE64(uint64_t v) {
        return (uint64_t(htonl(uint32_t(v & 0xFFFFFFFFULL))) << 32) | htonl(uint32_t(v >> 32));
    }

    void sendMouseMove(int x, int y) {
        int vx = GetSystemMetrics(SM_XVIRTUALSCREEN);
        int vy = GetSystemMetrics(SM_YVIRTUALSCREEN);
        int vw = std::max(1, GetSystemMetrics(SM_CXVIRTUALSCREEN));
        int vh = std::max(1, GetSystemMetrics(SM_CYVIRTUALSCREEN));
        int sx = originX_ + x;
        int sy = originY_ + y;
        LONG ax = LONG(double(sx - vx) * 65535.0 / std::max(1, vw - 1));
        LONG ay = LONG(double(sy - vy) * 65535.0 / std::max(1, vh - 1));
        INPUT inp{};
        inp.type = INPUT_MOUSE;
        inp.mi.dx = ax;
        inp.mi.dy = ay;
        inp.mi.dwFlags = MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK;
        SendInput(1, &inp, sizeof(inp));
    }

    void sendButton(int b, bool down) {
        if (b < 0 || b > 4 || buttons_[b] == down)
            return;
        buttons_[b] = down;
        INPUT inp{};
        inp.type = INPUT_MOUSE;
        switch (b) {
        case 0: inp.mi.dwFlags = down ? MOUSEEVENTF_LEFTDOWN : MOUSEEVENTF_LEFTUP; break;
        case 1: inp.mi.dwFlags = down ? MOUSEEVENTF_RIGHTDOWN : MOUSEEVENTF_RIGHTUP; break;
        case 2: inp.mi.dwFlags = down ? MOUSEEVENTF_MIDDLEDOWN : MOUSEEVENTF_MIDDLEUP; break;
        case 3: inp.mi.dwFlags = down ? MOUSEEVENTF_XDOWN : MOUSEEVENTF_XUP; inp.mi.mouseData = XBUTTON1; break;
        case 4: inp.mi.dwFlags = down ? MOUSEEVENTF_XDOWN : MOUSEEVENTF_XUP; inp.mi.mouseData = XBUTTON2; break;
        }
        SendInput(1, &inp, sizeof(inp));
    }

    void sendKey(int vk, bool down) {
        if (vk <= 0 || vk >= 256 || (!down && !keys_[vk]))
            return;
        keys_[vk] = down;
        INPUT inp{};
        inp.type = INPUT_KEYBOARD;
        inp.ki.wVk = WORD(vk);
        inp.ki.wScan = WORD(MapVirtualKeyW(UINT(vk), MAPVK_VK_TO_VSC));
        inp.ki.dwFlags = (isExtendedVk(UINT(vk)) ? KEYEVENTF_EXTENDEDKEY : 0) | (down ? 0 : KEYEVENTF_KEYUP);
        SendInput(1, &inp, sizeof(inp));
    }

    void injectText(const char *b64) {
        auto utf8 = decodeBase64(b64);
        if (utf8.empty()) return;
        int wlen = MultiByteToWideChar(CP_UTF8, 0, reinterpret_cast<const char *>(utf8.data()), int(utf8.size()), nullptr, 0);
        if (wlen <= 0) return;
        std::wstring wstr(size_t(wlen), L'\0');
        MultiByteToWideChar(CP_UTF8, 0, reinterpret_cast<const char *>(utf8.data()), int(utf8.size()), wstr.data(), wlen);
        std::vector<INPUT> inputs;
        inputs.reserve(wstr.size() * 2);
        for (wchar_t ch : wstr) {
            INPUT d{}, u{};
            d.type = u.type = INPUT_KEYBOARD;
            d.ki.wScan = u.ki.wScan = ch;
            d.ki.dwFlags = KEYEVENTF_UNICODE;
            u.ki.dwFlags = KEYEVENTF_UNICODE | KEYEVENTF_KEYUP;
            inputs.push_back(d);
            inputs.push_back(u);
        }
        if (!inputs.empty())
            SendInput(UINT(inputs.size()), inputs.data(), sizeof(INPUT));
    }

public:
    std::atomic<bool> capturePaused{false};
    std::atomic<bool> forceKeyframe{false};
    std::atomic<int> requestedBitrateKbps{-1};
    std::atomic<bool> audioMuted{false};
    std::atomic<UINT> clipNotifyMsg_{0};
    std::atomic<int> privacyToggleReq{-1};
    std::atomic<UINT> privacyNotifyMsg_{0};

    WinInput(quickview::ClipboardSync &clip, int ox, int oy, UINT w, UINT h)
        : originX_(ox), originY_(oy), width_(w), height_(h), clip_(clip) {}

    ~WinInput() {
        if (inputDesk_)
            CloseDesktop(inputDesk_);
    }

    void attachInputThread() {
        syncThreadToInputDesktop(inputDesk_, inputDeskName_);
        lastDeskSyncMs_ = GetTickCount64();
        fprintf(stderr, "WinInput desktop=%ls\n", inputDeskName_.c_str());
    }

    void detachInputThread() {
        if (inputDesk_) {
            CloseDesktop(inputDesk_);
            inputDesk_ = nullptr;
        }
        inputDeskName_.clear();
    }

    void setClipWindow(HWND hwnd, UINT msg) {
        clipHwnd_ = hwnd;
        clipNotifyMsg_.store(msg, std::memory_order_relaxed);
    }

    void setPrivacyMsg(UINT msg) {
        privacyNotifyMsg_.store(msg, std::memory_order_relaxed);
    }

    void releaseAll() {
        for (int vk = 1; vk < 256; ++vk)
            if (keys_[vk]) sendKey(vk, false);
        for (int b = 0; b < 5; ++b)
            if (buttons_[b]) sendButton(b, false);
    }

    void handleLine(const char *line) {
        int a = 0, b = 0;
        if (strncmp(line, "SAS", 3) == 0) {
            triggerSecureAttentionSequence();
            return;
        }
        if (sscanf_s(line, "m %d %d", &a, &b) == 2 && a >= 0 && b >= 0 && a < int(width_) && b < int(height_)) {
            ensureInputDesktop(120);
            sendMouseMove(a, b);
        } else if (sscanf_s(line, "b %d %d", &a, &b) == 2) {
            ensureInputDesktop(40);
            sendButton(a, b != 0);
        } else if (sscanf_s(line, "k %d %d", &a, &b) == 2 || sscanf_s(line, "K %d %d", &a, &b) == 2) {
            ensureInputDesktop(40);
            sendKey(a, b != 0);
        } else if (sscanf_s(line, "w %d", &a) == 1) {
            ensureInputDesktop(40);
            INPUT inp{};
            inp.type = INPUT_MOUSE;
            inp.mi.dwFlags = MOUSEEVENTF_WHEEL;
            inp.mi.mouseData = DWORD(std::clamp(a, -32, 32) * (WHEEL_DELTA / 3));
            SendInput(1, &inp, sizeof(inp));
        } else if (sscanf_s(line, "h %d", &a) == 1) {
            ensureInputDesktop(40);
            INPUT inp{};
            inp.type = INPUT_MOUSE;
            inp.mi.dwFlags = MOUSEEVENTF_HWHEEL;
            inp.mi.mouseData = DWORD(-std::clamp(a, -32, 32) * (WHEEL_DELTA / 3));
            SendInput(1, &inp, sizeof(inp));
        } else if (line[0] == 't' && line[1] == ' ') {
            ensureInputDesktop(40);
            injectText(line + 2);
        } else if (line[0] == 'C' && line[1] == ' ') {
            auto utf8 = decodeBase64(line + 2);
            if (!utf8.empty()) {
                clip_.pushFromMac(reinterpret_cast<const char *>(utf8.data()), utf8.size());
                if (clipHwnd_ && clipNotifyMsg_.load())
                    PostMessage(clipHwnd_, clipNotifyMsg_.load(), 0, 0);
            }
        } else if (strncmp(line, "FS ", 3) == 0) {
            uint32_t batchId = 0, fileIdx = 0, fileCount = 0;
            unsigned long long fileSize = 0;
            int offset = 0;
            if (sscanf_s(line + 3, "%u %u %u %llu %n", &batchId, &fileIdx, &fileCount, &fileSize, &offset) >= 4 && offset > 0) {
                auto nameUtf8 = decodeBase64(line + 3 + offset);
                if (!nameUtf8.empty() && nameUtf8.size() <= 1024) {
                    std::vector<BYTE> pkt(22 + nameUtf8.size());
                    uint32_t bBE = writeBE32(batchId), iBE = writeBE32(fileIdx), cBE = writeBE32(fileCount);
                    uint64_t sBE = writeBE64(fileSize);
                    uint16_t nBE = writeBE16(uint16_t(nameUtf8.size()));
                    std::memcpy(pkt.data(), &bBE, 4);
                    std::memcpy(pkt.data() + 4, &iBE, 4);
                    std::memcpy(pkt.data() + 8, &cBE, 4);
                    std::memcpy(pkt.data() + 12, &sBE, 8);
                    std::memcpy(pkt.data() + 20, &nBE, 2);
                    std::memcpy(pkt.data() + 22, nameUtf8.data(), nameUtf8.size());
                    clip_.handleMacFilePacket(1, pkt.data(), pkt.size());
                }
            }
        } else if (strncmp(line, "FC ", 3) == 0) {
            uint32_t batchId = 0, fileIdx = 0;
            int offset = 0;
            if (sscanf_s(line + 3, "%u %u %n", &batchId, &fileIdx, &offset) >= 2 && offset > 0) {
                auto chunk = decodeBase64(line + 3 + offset);
                if (!chunk.empty()) {
                    std::vector<BYTE> pkt(8 + chunk.size());
                    uint32_t bBE = writeBE32(batchId), iBE = writeBE32(fileIdx);
                    std::memcpy(pkt.data(), &bBE, 4);
                    std::memcpy(pkt.data() + 4, &iBE, 4);
                    std::memcpy(pkt.data() + 8, chunk.data(), chunk.size());
                    clip_.handleMacFilePacket(2, pkt.data(), pkt.size());
                }
            }
        } else if (strncmp(line, "FE ", 3) == 0) {
            uint32_t batchId = 0;
            if (sscanf_s(line + 3, "%u", &batchId) == 1) {
                uint32_t bBE = writeBE32(batchId);
                if (clip_.handleMacFilePacket(3, reinterpret_cast<const BYTE *>(&bBE), 4)) {
                    if (clipHwnd_ && clipNotifyMsg_.load())
                        PostMessage(clipHwnd_, clipNotifyMsg_.load(), 0, 0);
                }
            }
        } else if (sscanf_s(line, "P %d", &a) == 1) {
            bool paused = a != 0;
            capturePaused.store(paused, std::memory_order_relaxed);
            if (!paused)
                forceKeyframe.store(true, std::memory_order_relaxed);
        } else if (sscanf_s(line, "B %d", &a) == 1) {
            requestedBitrateKbps.store(a, std::memory_order_relaxed);
        } else if (sscanf_s(line, "A %d", &a) == 1) {
            audioMuted.store(a == 0, std::memory_order_relaxed);
        } else if (sscanf_s(line, "V %d", &a) == 1) {
            privacyToggleReq.store(a != 0 ? 1 : 0, std::memory_order_relaxed);
            if (clipHwnd_ && privacyNotifyMsg_.load(std::memory_order_relaxed))
                PostMessage(clipHwnd_, privacyNotifyMsg_.load(std::memory_order_relaxed), 0, 0);
        } else if (line[0] == 'r') {
            releaseAll();
        }
    }
};

} // namespace quickview_host
