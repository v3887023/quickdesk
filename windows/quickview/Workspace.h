#pragma once
#include <windows.h>
#include <cstdio>
#include <cstdint>
#include <stdexcept>

// 仅在 QuickDesk 显式请求时启用工作区管道。Tauri 工作区提供父面板。
namespace quickview::workspace {
inline DWORD owner = 0;
inline constexpr UINT cursorMessage = WM_APP + 0x473;
inline constexpr UINT sasMessage = WM_APP + 0x474;
inline constexpr UINT privacyMessage = WM_APP + 0x475;
inline constexpr UINT bitrateMessage = WM_APP + 0x476;

inline UINT_PTR decimal(const wchar_t *name) {
    wchar_t text[32]{};
    DWORD count = GetEnvironmentVariableW(name, text, _countof(text));
    if (!count || count >= _countof(text)) return 0;
    UINT_PTR value = 0;
    for (DWORD i = 0; i < count; ++i) {
        if (text[i] < L'0' || text[i] > L'9') return 0;
        unsigned digit = text[i] - L'0';
        if (value > (UINTPTR_MAX - digit) / 10) return 0;
        value = value * 10 + digit;
    }
    return value;
}

inline bool validPanel(HWND panel) {
    DWORD pid = 0;
    return panel && GetWindowThreadProcessId(panel, &pid) && pid && (!owner || pid == owner);
}

inline HWND panelFromEnvironment() {
    auto panel = reinterpret_cast<HWND>(decimal(L"QUICKDESK_VIEW_PARENT"));
    wchar_t mode[2]{};
    auto count = GetEnvironmentVariableW(L"QUICKDESK_QUICKVIEW_EMBEDDED", mode, _countof(mode));
    if (!count) return validPanel(panel) ? panel : nullptr;
    auto pid = decimal(L"QUICKDESK_TAB_OWNER");
    if (count != 1 || mode[0] != L'1' || !pid || pid > MAXDWORD)
        throw std::runtime_error("Invalid QuickView workspace identity");
    owner = static_cast<DWORD>(pid);
    if (!validPanel(panel) || GetFileType(GetStdHandle(STD_OUTPUT_HANDLE)) != FILE_TYPE_PIPE)
        throw std::runtime_error("Invalid QuickView workspace panel or status pipe");
    return panel;
}

inline void announce(HWND child, HWND panel, UINT w, UINT h) {
    if (!owner) return;
    if (!validPanel(panel) || GetParent(child) != panel)
        throw std::runtime_error("QuickView workspace panel changed");
    char line[64]{};
    int len = sprintf_s(line, "QUICKVIEW_READY %ux%u\n", w, h);
    DWORD written = 0;
    // 直接写管道，避免 CRT 文本模式的 CRLF 转换和缓冲。
    if (len <= 0 || !WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), line, DWORD(len), &written, nullptr)
        || written != DWORD(len))
        throw std::runtime_error("QuickView workspace closed");
}

inline void reportStats(UINT w, UINT h, double fps, double lagMs, unsigned gaps, const char *path) {
    if (!owner) return;
    char line[160]{};
    int len = sprintf_s(line, "QUICKVIEW_STATS %u %u %.1f %.1f %u %s\n",
                        w, h, fps, lagMs, gaps, (path && *path) ? path : "-");
    if (len > 0) {
        DWORD written = 0;
        WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), line, DWORD(len), &written, nullptr);
    }
}

inline void reportClip(const char *state, unsigned long long received, unsigned long long total) {
    if (!owner) return;
    char line[128]{};
    int len = sprintf_s(line, "QUICKVIEW_CLIP %s %llu %llu\n",
                        (state && *state) ? state : "idle", received, total);
    if (len > 0) {
        DWORD written = 0;
        WriteFile(GetStdHandle(STD_OUTPUT_HANDLE), line, DWORD(len), &written, nullptr);
    }
}
} // namespace quickview::workspace
