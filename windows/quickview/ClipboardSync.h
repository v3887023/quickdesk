#pragma once
#include <windows.h>
#include <ole2.h>
#include <shellapi.h>
#include <shlobj.h>
#include <share.h>
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <filesystem>
#include <mutex>
#include <string>
#include <vector>

namespace quickview {

class ClipboardSync {
    std::mutex lock_;
    std::string incomingUtf8_;
    std::string lastSyncedUtf8_;
    std::vector<std::wstring> incomingFiles_;
    std::wstring lastSyncedFilesKey_;

    uint32_t inBatchId_ = 0;
    uint32_t inFileIdx_ = 0;
    uint64_t inExpectedSize_ = 0;
    uint64_t inReceivedSize_ = 0;
    uint64_t inBatchTotalSize_ = 0;
    uint64_t inBatchExpectedBytes_ = 0;
    uint64_t inBatchReceivedBytes_ = 0;
    bool inReceiving_ = false;
    ULONGLONG lastFilesAppliedTick_ = 0;
    std::wstring inBatchDir_;
    std::wstring inCurrentPath_;
    std::vector<std::wstring> inFilePaths_;
    FILE *inFile_ = nullptr;
    DWORD lastAppliedSeq_ = 0;
    DWORD lastSentSeq_ = 0;

    static void extractHdrop(HDROP drop, std::vector<std::wstring> &out) {
        if (!drop)
            return;
        UINT count = DragQueryFileW(drop, 0xFFFFFFFF, nullptr, 0);
        for (UINT i = 0; i < count; ++i) {
            UINT len = DragQueryFileW(drop, i, nullptr, 0);
            if (!len)
                continue;
            std::wstring path(size_t(len), L'\0');
            if (DragQueryFileW(drop, i, path.data(), len + 1))
                out.push_back(std::move(path));
        }
    }

    static void tryOleGetClipboardHdrop(std::vector<std::wstring> &out) {
        using OleGetClipboardFn = HRESULT(WINAPI *)(LPDATAOBJECT *);
        HMODULE ole = GetModuleHandleW(L"ole32.dll");
        if (!ole)
            ole = LoadLibraryW(L"ole32.dll");
        auto pOleGetClipboard = ole
            ? reinterpret_cast<OleGetClipboardFn>(GetProcAddress(ole, "OleGetClipboard"))
            : nullptr;
        if (!pOleGetClipboard)
            return;
        IDataObject *obj = nullptr;
        if (FAILED(pOleGetClipboard(&obj)) || !obj)
            return;
        FORMATETC fmt{CF_HDROP, nullptr, DVASPECT_CONTENT, -1, TYMED_HGLOBAL};
        STGMEDIUM stg{};
        if (SUCCEEDED(obj->GetData(&fmt, &stg))) {
            if (stg.tymed == TYMED_HGLOBAL && stg.hGlobal) {
                auto drop = static_cast<HDROP>(GlobalLock(stg.hGlobal));
                if (drop) {
                    extractHdrop(drop, out);
                    GlobalUnlock(stg.hGlobal);
                }
            }
            if (stg.pUnkForRelease)
                stg.pUnkForRelease->Release();
            else if (stg.tymed == TYMED_HGLOBAL && stg.hGlobal)
                GlobalFree(stg.hGlobal);
        }
        obj->Release();
    }

    static bool readHdropPaths(HWND clipHwnd, std::vector<std::wstring> &out, bool &outBusy, DWORD &outErr) {
        out.clear();
        outBusy = false;
        outErr = 0;
        if (!openClipboardWithRetry(clipHwnd)) {
            outBusy = true;
            outErr = GetLastError();
            return false;
        }
        HANDLE h = GetClipboardData(CF_HDROP);
        if (!h)
            outErr = GetLastError();
        else
            extractHdrop(static_cast<HDROP>(h), out);
        CloseClipboard();
        if (!out.empty())
            return true;

        tryOleGetClipboardHdrop(out);
        if (!out.empty())
            return true;

        using WtsQueryUserTokenFn = BOOL(WINAPI *)(ULONG, PHANDLE);
        using ImpersonateFn = BOOL(WINAPI *)(HANDLE);
        using RevertFn = BOOL(WINAPI *)();
        HMODULE wts = GetModuleHandleW(L"wtsapi32.dll");
        if (!wts)
            wts = LoadLibraryW(L"wtsapi32.dll");
        HMODULE adv = GetModuleHandleW(L"advapi32.dll");
        if (!adv)
            adv = LoadLibraryW(L"advapi32.dll");
        auto pWtsQuery = wts
            ? reinterpret_cast<WtsQueryUserTokenFn>(GetProcAddress(wts, "WTSQueryUserToken"))
            : nullptr;
        auto pImpersonate = adv
            ? reinterpret_cast<ImpersonateFn>(GetProcAddress(adv, "ImpersonateLoggedOnUser"))
            : nullptr;
        auto pRevert = adv
            ? reinterpret_cast<RevertFn>(GetProcAddress(adv, "RevertToSelf"))
            : nullptr;
        if (pWtsQuery && pImpersonate && pRevert) {
            DWORD sid = WTSGetActiveConsoleSessionId();
            HANDLE userTok = nullptr;
            if (sid != 0xFFFFFFFF && pWtsQuery(sid, &userTok) && userTok) {
                if (pImpersonate(userTok)) {
                    if (openClipboardWithRetry(clipHwnd)) {
                        HANDLE ih = GetClipboardData(CF_HDROP);
                        if (!ih)
                            outErr = GetLastError();
                        else
                            extractHdrop(static_cast<HDROP>(ih), out);
                        CloseClipboard();
                    }
                    if (out.empty())
                        tryOleGetClipboardHdrop(out);
                    pRevert();
                }
                CloseHandle(userTok);
            }
        }
        return true;
    }

    static bool openClipboardWithRetry(HWND hwnd) {
        for (int i = 0; i < 25; ++i) {
            if (OpenClipboard(hwnd))
                return true;
            Sleep(10);
        }
        return false;
    }

    static std::wstring tempClipRoot() {
        wchar_t buf[MAX_PATH]{};
        DWORD n = GetTempPathW(MAX_PATH, buf);
        std::wstring root(buf, n ? n : 0);
        if (root.empty())
            root = L"C:\\Windows\\Temp\\";
        std::wstring lower = root;
        for (wchar_t &c : lower) {
            if (c >= L'A' && c <= L'Z')
                c = wchar_t(c - L'A' + L'a');
        }
        if (lower.find(L"\\windows\\temp") != std::wstring::npos) {
            wchar_t pdBuf[MAX_PATH]{};
            DWORD pdLen = GetEnvironmentVariableW(L"ProgramData", pdBuf, MAX_PATH);
            std::wstring pd = (pdLen > 0 && pdLen < MAX_PATH) ? std::wstring(pdBuf, pdLen) : L"C:\\ProgramData";
            if (!pd.empty() && pd.back() != L'\\' && pd.back() != L'/')
                pd.push_back(L'\\');
            return pd + L"QuickDesk\\Clip";
        }
        if (root.back() != L'\\' && root.back() != L'/')
            root.push_back(L'\\');
        root += L"QuickDeskClip";
        return root;
    }

    static void pruneOldBatches(const std::wstring &root) {
        namespace fs = std::filesystem;
        std::error_code ec;
        std::vector<std::pair<fs::file_time_type, fs::path>> dirs;
        for (auto &entry : fs::directory_iterator(root, ec)) {
            if (entry.is_directory(ec))
                dirs.emplace_back(entry.last_write_time(ec), entry.path());
        }
        if (dirs.size() <= 5)
            return;
        std::sort(dirs.begin(), dirs.end(), [](const auto &a, const auto &b) {
            return a.first < b.first;
        });
        while (dirs.size() > 5) {
            fs::remove_all(dirs.front().second, ec);
            dirs.erase(dirs.begin());
        }
    }

    static std::wstring sanitizeFilename(const std::string &utf8) {
        int wlen = MultiByteToWideChar(CP_UTF8, 0, utf8.data(), int(utf8.size()), nullptr, 0);
        if (wlen <= 0)
            return {};
        std::wstring w(size_t(wlen), L'\0');
        MultiByteToWideChar(CP_UTF8, 0, utf8.data(), int(utf8.size()), w.data(), wlen);
        size_t slash = w.find_last_of(L"\\/");
        if (slash != std::wstring::npos)
            w = w.substr(slash + 1);
        if (w.empty() || w == L"." || w == L"..")
            return {};
        for (wchar_t &c : w) {
            if (c < 32 || wcschr(L"<>:\"/\\|?*", c))
                c = L'_';
        }
        return w;
    }

    static uint32_t readBE32(const BYTE *p) {
        return (uint32_t(p[0]) << 24) | (uint32_t(p[1]) << 16) | (uint32_t(p[2]) << 8) | uint32_t(p[3]);
    }
    static uint64_t readBE64(const BYTE *p) {
        return (uint64_t(readBE32(p)) << 32) | uint64_t(readBE32(p + 4));
    }
    static uint16_t readBE16(const BYTE *p) {
        return uint16_t((uint16_t(p[0]) << 8) | uint16_t(p[1]));
    }

    static std::wstring buildFilesKey(const std::vector<std::wstring> &paths) {
        namespace fs = std::filesystem;
        std::error_code ec;
        std::wstring key;
        for (const auto &p : paths) {
            key += p;
            key.push_back(L'|');
            auto sz = fs::file_size(p, ec);
            auto tm = fs::last_write_time(p, ec).time_since_epoch().count();
            key += std::to_wstring(sz);
            key.push_back(L'|');
            key += std::to_wstring(tm);
            key.push_back(L';');
        }
        return key;
    }

    void closeInFileLocked() {
        if (inFile_) {
            fclose(inFile_);
            inFile_ = nullptr;
        }
        inCurrentPath_.clear();
    }

    void finishCurrentInFileLocked() {
        if (!inFile_)
            return;
        int rc = fclose(inFile_);
        inFile_ = nullptr;
        if (rc == 0 && !inCurrentPath_.empty() && inReceivedSize_ == inExpectedSize_) {
            inFilePaths_.push_back(std::move(inCurrentPath_));
        } else if (!inCurrentPath_.empty()) {
            std::error_code ec;
            std::filesystem::remove(inCurrentPath_, ec);
        }
        inCurrentPath_.clear();
        inExpectedSize_ = 0;
        inReceivedSize_ = 0;
    }

public:
    struct ClipProgress {
        bool receiving = false;
        uint64_t received = 0;
        uint64_t total = 0;
        bool recentlyReady = false;
    };

    ClipProgress progress() {
        std::lock_guard<std::mutex> guard(lock_);
        ClipProgress p{};
        p.receiving = inReceiving_;
        p.received = inBatchReceivedBytes_;
        p.total = inBatchExpectedBytes_;
        if (!p.receiving && lastFilesAppliedTick_ != 0) {
            ULONGLONG age = GetTickCount64() - lastFilesAppliedTick_;
            if (age < 5000)
                p.recentlyReady = true;
            else
                lastFilesAppliedTick_ = 0;
        }
        return p;
    }

    static std::wstring filesKey(const std::vector<std::wstring> &paths) {
        return buildFilesKey(paths);
    }

    ~ClipboardSync() {
        std::lock_guard<std::mutex> guard(lock_);
        closeInFileLocked();
    }

    static std::string encodeBase64(const void *raw, size_t len) {
        static const char kTable[] =
            "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
        const auto *in = static_cast<const uint8_t *>(raw);
        std::string out;
        out.reserve(((len + 2) / 3) * 4);
        size_t i = 0;
        while (i + 2 < len) {
            uint32_t v = (uint32_t(in[i]) << 16) | (uint32_t(in[i + 1]) << 8) | uint32_t(in[i + 2]);
            out.push_back(kTable[(v >> 18) & 63]);
            out.push_back(kTable[(v >> 12) & 63]);
            out.push_back(kTable[(v >> 6) & 63]);
            out.push_back(kTable[v & 63]);
            i += 3;
        }
        if (i < len) {
            uint32_t v = uint32_t(in[i]) << 16;
            out.push_back(kTable[(v >> 18) & 63]);
            if (i + 1 < len) {
                v |= uint32_t(in[i + 1]) << 8;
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

    static std::string wideToUtf8(const std::wstring &w) {
        if (w.empty())
            return {};
        int len = WideCharToMultiByte(CP_UTF8, 0, w.data(), int(w.size()), nullptr, 0, nullptr, nullptr);
        if (len <= 0)
            return {};
        std::string out(size_t(len), '\0');
        WideCharToMultiByte(CP_UTF8, 0, w.data(), int(w.size()), out.data(), len, nullptr, nullptr);
        return out;
    }

    void pushFromMac(const char *utf8, size_t len) {
        if (!utf8 || !len || len > 512 * 1024)
            return;
        std::lock_guard<std::mutex> guard(lock_);
        incomingFiles_.clear();
        incomingUtf8_.assign(utf8, len);
    }

    void initClipboardSeq() {
        std::lock_guard<std::mutex> guard(lock_);
        lastSentSeq_ = GetClipboardSequenceNumber();
    }

    bool handleMacFilePacket(uint32_t subType, const BYTE *payload, size_t len) {
        std::lock_guard<std::mutex> guard(lock_);
        if (subType == 1) {
            if (len < 22)
                return false;
            uint32_t batchId = readBE32(payload);
            uint32_t fileIdx = readBE32(payload + 4);
            uint64_t fileSize = readBE64(payload + 12);
            uint16_t nameLen = readBE16(payload + 20);
            if (!nameLen || size_t(22 + nameLen) > len || fileSize > 100ULL * 1024 * 1024)
                return false;
            std::wstring name = sanitizeFilename(std::string(reinterpret_cast<const char *>(payload + 22), nameLen));
            if (name.empty())
                return false;
            finishCurrentInFileLocked();
            if (inBatchId_ != batchId || inBatchDir_.empty()) {
                inBatchId_ = batchId;
                inBatchTotalSize_ = 0;
                inBatchExpectedBytes_ = 0;
                inBatchReceivedBytes_ = 0;
                inFilePaths_.clear();
                std::wstring root = tempClipRoot();
                std::error_code ec;
                std::filesystem::create_directories(root, ec);
                pruneOldBatches(root);
                inBatchDir_ = root + L"\\" + std::to_wstring(GetCurrentProcessId()) + L"_" +
                              std::to_wstring(GetTickCount64()) + L"_" + std::to_wstring(batchId);
                std::filesystem::create_directories(inBatchDir_, ec);
            }
            if (inBatchTotalSize_ + fileSize > 200ULL * 1024 * 1024)
                return false;
            std::wstring path = inBatchDir_ + L"\\" + name;
            std::error_code ec;
            if (std::filesystem::exists(path, ec)) {
                path = inBatchDir_ + L"\\" + std::to_wstring(fileIdx) + L"_" + name;
            }
            FILE *f = nullptr;
            if (_wfopen_s(&f, path.c_str(), L"wb") != 0 || !f)
                return false;
            inBatchTotalSize_ += fileSize;
            inBatchExpectedBytes_ += fileSize;
            inReceiving_ = true;
            inFile_ = f;
            inFileIdx_ = fileIdx;
            inExpectedSize_ = fileSize;
            inReceivedSize_ = 0;
            inCurrentPath_ = std::move(path);
            return false;
        }
        if (subType == 2) {
            if (len < 8 || !inFile_)
                return false;
            uint32_t batchId = readBE32(payload);
            uint32_t fileIdx = readBE32(payload + 4);
            if (batchId != inBatchId_ || fileIdx != inFileIdx_)
                return false;
            size_t chunkLen = len - 8;
            if (chunkLen && inReceivedSize_ + chunkLen <= inExpectedSize_) {
                size_t written = fwrite(payload + 8, 1, chunkLen, inFile_);
                inReceivedSize_ += written;
                inBatchReceivedBytes_ += written;
            }
            return false;
        }
        if (subType == 3) {
            if (len < 4)
                return false;
            uint32_t batchId = readBE32(payload);
            if (batchId != inBatchId_)
                return false;
            finishCurrentInFileLocked();
            inReceiving_ = false;
            if (inFilePaths_.empty())
                return false;
            incomingUtf8_.clear();
            incomingFiles_ = std::move(inFilePaths_);
            inFilePaths_.clear();
            inBatchDir_.clear();
            return true;
        }
        return false;
    }

    void applyIncoming(HWND clipHwnd) {
        if (!clipHwnd)
            return;
        std::vector<std::wstring> files;
        std::string utf8;
        {
            std::lock_guard<std::mutex> guard(lock_);
            if (!incomingFiles_.empty()) {
                files = std::move(incomingFiles_);
                incomingFiles_.clear();
            } else if (!incomingUtf8_.empty()) {
                utf8 = std::move(incomingUtf8_);
                incomingUtf8_.clear();
                if (utf8 == lastSyncedUtf8_ && GetClipboardSequenceNumber() == lastAppliedSeq_)
                    return;
            } else {
                return;
            }
        }

        if (!files.empty()) {
            std::wstring key = buildFilesKey(files);
            size_t chars = 1;
            for (const auto &p : files)
                chars += p.size() + 1;
            HGLOBAL mem = GlobalAlloc(GHND, sizeof(DROPFILES) + chars * sizeof(wchar_t));
            if (!mem)
                return;
            auto *df = static_cast<DROPFILES *>(GlobalLock(mem));
            if (!df) {
                GlobalFree(mem);
                return;
            }
            df->pFiles = sizeof(DROPFILES);
            df->fWide = TRUE;
            auto *dst = reinterpret_cast<wchar_t *>(reinterpret_cast<BYTE *>(df) + sizeof(DROPFILES));
            for (const auto &p : files) {
                std::memcpy(dst, p.data(), p.size() * sizeof(wchar_t));
                dst += p.size();
                *dst++ = L'\0';
            }
            *dst = L'\0';
            GlobalUnlock(mem);

            if (!openClipboardWithRetry(clipHwnd)) {
                GlobalFree(mem);
                std::lock_guard<std::mutex> guard(lock_);
                if (incomingFiles_.empty() && incomingUtf8_.empty())
                    incomingFiles_ = std::move(files);
                return;
            }
            EmptyClipboard();
            if (!SetClipboardData(CF_HDROP, mem)) {
                CloseClipboard();
                GlobalFree(mem);
                return;
            }
            CloseClipboard();
            DWORD appliedSeq = GetClipboardSequenceNumber();
            {
                std::lock_guard<std::mutex> guard(lock_);
                lastAppliedSeq_ = appliedSeq;
                lastSentSeq_ = appliedSeq;
                lastSyncedFilesKey_ = std::move(key);
                lastSyncedUtf8_.clear();
                lastFilesAppliedTick_ = GetTickCount64();
            }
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

        if (!openClipboardWithRetry(clipHwnd)) {
            GlobalFree(mem);
            std::lock_guard<std::mutex> guard(lock_);
            if (incomingFiles_.empty() && incomingUtf8_.empty())
                incomingUtf8_ = std::move(utf8);
            return;
        }
        EmptyClipboard();
        if (!SetClipboardData(CF_UNICODETEXT, mem)) {
            CloseClipboard();
            GlobalFree(mem);
            return;
        }
        CloseClipboard();
        DWORD appliedSeq = GetClipboardSequenceNumber();
        {
            std::lock_guard<std::mutex> guard(lock_);
            lastAppliedSeq_ = appliedSeq;
            lastSentSeq_ = appliedSeq;
            lastSyncedUtf8_ = std::move(utf8);
            lastSyncedFilesKey_.clear();
        }
    }

    bool captureFilesForMac(HWND clipHwnd, std::vector<std::wstring> &outPaths,
                            bool *outBusy = nullptr, bool *outHasDrop = nullptr,
                            std::string *outSkipReason = nullptr) {
        outPaths.clear();
        if (outBusy) *outBusy = false;
        if (outHasDrop) *outHasDrop = false;
        if (outSkipReason) outSkipReason->clear();
        DWORD seq = GetClipboardSequenceNumber();
        {
            std::lock_guard<std::mutex> guard(lock_);
            if (seq != 0 && (seq == lastAppliedSeq_ || seq == lastSentSeq_))
                return false;
        }
        if (!clipHwnd || !IsClipboardFormatAvailable(CF_HDROP))
            return false;
        if (outHasDrop) *outHasDrop = true;
        std::vector<std::wstring> candidates;
        bool busy = false;
        DWORD err = 0;
        readHdropPaths(clipHwnd, candidates, busy, err);
        if (busy) {
            if (outBusy) *outBusy = true;
            return false;
        }
        if (candidates.empty()) {
            if (outSkipReason)
                *outSkipReason = "empty_hdrop err=" + std::to_string(err);
            std::lock_guard<std::mutex> guard(lock_);
            lastSentSeq_ = seq;
            lastSyncedUtf8_.clear();
            return false;
        }

        namespace fs = std::filesystem;
        std::error_code ec;
        uint64_t total = 0;
        size_t skippedDirs = 0;
        size_t skippedBig = 0;
        size_t skippedErr = 0;
        for (const auto &p : candidates) {
            if (!fs::is_regular_file(p, ec)) {
                ++skippedDirs;
                continue;
            }
            uint64_t sz = fs::file_size(p, ec);
            if (ec) {
                ++skippedErr;
                continue;
            }
            if (sz > 100ULL * 1024 * 1024 || total + sz > 200ULL * 1024 * 1024) {
                ++skippedBig;
                continue;
            }
            total += sz;
            outPaths.push_back(p);
        }
        if (outPaths.empty()) {
            if (outSkipReason && (skippedDirs || skippedBig || skippedErr)) {
                *outSkipReason = "dirs=" + std::to_string(skippedDirs) +
                                 " oversized=" + std::to_string(skippedBig) +
                                 " err=" + std::to_string(skippedErr);
            }
            std::lock_guard<std::mutex> guard(lock_);
            lastSentSeq_ = seq;
            lastSyncedUtf8_.clear();
            return false;
        }
        std::wstring key = buildFilesKey(outPaths);
        std::lock_guard<std::mutex> guard(lock_);
        lastSentSeq_ = seq;
        lastSyncedFilesKey_ = std::move(key);
        lastSyncedUtf8_.clear();
        return true;
    }

    bool captureTextUtf8(HWND clipHwnd, std::string &outUtf8, bool *outBusy = nullptr) {
        outUtf8.clear();
        if (outBusy) *outBusy = false;
        DWORD seq = GetClipboardSequenceNumber();
        {
            std::lock_guard<std::mutex> guard(lock_);
            if (seq != 0 && (seq == lastAppliedSeq_ || seq == lastSentSeq_))
                return false;
        }
        if (!clipHwnd || !IsClipboardFormatAvailable(CF_UNICODETEXT))
            return false;
        if (!openClipboardWithRetry(clipHwnd)) {
            if (outBusy) *outBusy = true;
            return false;
        }
        HANDLE h = GetClipboardData(CF_UNICODETEXT);
        if (h) {
            auto *src = static_cast<const wchar_t *>(GlobalLock(h));
            if (src) {
                int len = WideCharToMultiByte(CP_UTF8, 0, src, -1, nullptr, 0, nullptr, nullptr);
                if (len > 1 && len <= 512 * 1024 + 1) {
                    outUtf8.resize(size_t(len - 1));
                    WideCharToMultiByte(CP_UTF8, 0, src, -1, outUtf8.data(), len - 1, nullptr, nullptr);
                }
                GlobalUnlock(h);
            }
        }
        CloseClipboard();
        std::lock_guard<std::mutex> guard(lock_);
        lastSentSeq_ = seq;
        lastSyncedFilesKey_.clear();
        if (!outUtf8.empty())
            lastSyncedUtf8_ = outUtf8;
        return !outUtf8.empty();
    }

    std::string captureForMac(HWND clipHwnd, bool *outBusy = nullptr) {
        std::string utf8;
        if (!captureTextUtf8(clipHwnd, utf8, outBusy))
            return {};
        return "C " + encodeBase64(utf8.data(), utf8.size()) + "\n";
    }
};

} // namespace quickview
