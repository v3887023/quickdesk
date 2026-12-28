#pragma once
#include <windows.h>
#include <mutex>
#include <string>
#include <vector>

namespace quickview {

class ClipboardSync {
    std::mutex lock_;
    std::string incomingUtf8_;
    std::string lastSyncedUtf8_;

    static std::string encodeBase64(const std::string &in) {
        static const char kTable[] =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        std::string out;
        out.reserve(((in.size() + 2) / 3) * 4);
        size_t i = 0;
        while (i + 2 < in.size()) {
            uint32_t v = (uint8_t(in[i]) << 16) | (uint8_t(in[i + 1]) << 8) | uint8_t(in[i + 2]);
            out.push_back(kTable[(v >> 18) & 63]);
            out.push_back(kTable[(v >> 12) & 63]);
            out.push_back(kTable[(v >> 6) & 63]);
            out.push_back(kTable[v & 63]);
            i += 3;
        }
        if (i < in.size()) {
            uint32_t v = uint8_t(in[i]) << 16;
            out.push_back(kTable[(v >> 18) & 63]);
            if (i + 1 < in.size()) {
                v |= uint8_t(in[i + 1]) << 8;
                out.push_back(kTable[(v >> 12) & 63]);
                out.push_back(kTable[(v >> 6) & 63]);
            } else {
                out.push_back(kTable[(v >> 12) & 63]);
                out.push_back('=');
            }
            out.push_back('=');
        }
        return out;
    }

    static bool openClipboardWithRetry(HWND hwnd) {
        for (int i = 0; i < 6; ++i) {
            if (OpenClipboard(hwnd))
                return true;
            Sleep(5);
        }
        return false;
    }

public:
    void pushFromMac(const char *utf8, size_t len) {
        if (!utf8 || !len || len > 512 * 1024)
            return;
        std::lock_guard<std::mutex> guard(lock_);
        incomingUtf8_.assign(utf8, len);
    }

    void applyIncoming(HWND hwnd) {
        std::string utf8;
        {
            std::lock_guard<std::mutex> guard(lock_);
            if (incomingUtf8_.empty())
                return;
            utf8 = std::move(incomingUtf8_);
            incomingUtf8_.clear();
            if (utf8 == lastSyncedUtf8_)
                return;
        }
        int wlen = MultiByteToWideChar(CP_UTF8, 0, utf8.data(), int(utf8.size()), nullptr, 0);
        if (wlen <= 0)
            return;
        HGLOBAL mem = GlobalAlloc(GMEM_MOVEABLE, size_t(wlen + 1) * sizeof(wchar_t));
        if (!mem)
            return;
        auto *dst = static_cast<wchar_t *>(GlobalLock(mem));
        if (!dst) {
            GlobalFree(mem);
            return;
        }
        MultiByteToWideChar(CP_UTF8, 0, utf8.data(), int(utf8.size()), dst, wlen);
        dst[wlen] = L'\0';
        GlobalUnlock(mem);

        if (!openClipboardWithRetry(hwnd)) {
            GlobalFree(mem);
            return;
        }
        EmptyClipboard();
        if (!SetClipboardData(CF_UNICODETEXT, mem)) {
            CloseClipboard();
            GlobalFree(mem);
            return;
        }
        CloseClipboard();
        std::lock_guard<std::mutex> guard(lock_);
        lastSyncedUtf8_ = std::move(utf8);
    }

    std::string captureForMac(HWND hwnd) {
        if (!IsClipboardFormatAvailable(CF_UNICODETEXT))
            return {};
        if (!openClipboardWithRetry(hwnd))
            return {};
        std::string utf8;
        HANDLE h = GetClipboardData(CF_UNICODETEXT);
        if (h) {
            auto *src = static_cast<const wchar_t *>(GlobalLock(h));
            if (src) {
                int len = WideCharToMultiByte(CP_UTF8, 0, src, -1, nullptr, 0, nullptr, nullptr);
                if (len > 1 && len <= 512 * 1024 + 1) {
                    utf8.resize(size_t(len - 1));
                    WideCharToMultiByte(CP_UTF8, 0, src, -1, utf8.data(), len - 1, nullptr, nullptr);
                }
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        if (utf8.empty())
            return {};
        {
            std::lock_guard<std::mutex> guard(lock_);
            if (utf8 == lastSyncedUtf8_)
                return {};
            lastSyncedUtf8_ = utf8;
        }
        return "C " + encodeBase64(utf8) + "\n";
    }
};

} // namespace quickview
