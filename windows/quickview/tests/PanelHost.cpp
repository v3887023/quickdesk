// 模拟 Tauri 的 Win32 面板。与查看器同一构建目录，避免跨权限级别的窗口嵌入。
#include "WorkspaceKeys.h"
#include <cstdio>

static LRESULT CALLBACK panelProc(HWND hwnd, UINT msg, WPARAM w, LPARAM l) {
    if (msg == quickview::workspace::actionMessage) {
        static UINT_PTR actions = 0;
        actions = actions * 100 + w;
        SetPropW(hwnd, L"Test.Actions", reinterpret_cast<HANDLE>(actions));
        return 0;
    }
    if (msg == WM_DESTROY) PostQuitMessage(0);
    return DefWindowProcW(hwnd, msg, w, l);
}

int main() {
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    WNDCLASSW wc{};
    wc.lpfnWndProc = panelProc;
    wc.hInstance = GetModuleHandleW(nullptr);
    wc.lpszClassName = L"QuickView.Test";
    if (!RegisterClassW(&wc)) return 1;
    HWND root = CreateWindowExW(WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW, L"STATIC", L"",
        WS_POPUP | WS_CLIPCHILDREN, -30000,-30000,640,360,nullptr,nullptr,nullptr,nullptr);
    if (!root) return 1;
    HWND panel = CreateWindowW(wc.lpszClassName,L"",WS_CHILD | WS_CLIPCHILDREN | WS_CLIPSIBLINGS,
                               0,0,640,360,root,nullptr,wc.hInstance,nullptr);
    if (!panel) return 1;
    ShowWindow(root, SW_SHOWNOACTIVATE);
    ShowWindow(panel, SW_SHOWNOACTIVATE);
    SetTimer(root, 1, 20000, nullptr);
    printf("%zu %zu\n", reinterpret_cast<UINT_PTR>(root), reinterpret_cast<UINT_PTR>(panel));
    fflush(stdout);
    MSG m{};
    while(GetMessageW(&m,nullptr,0,0)>0) {
        if (m.message==WM_TIMER && m.hwnd==root) break;
        DispatchMessageW(&m);
    }
    if (IsWindow(root)) DestroyWindow(root);
    return 0;
}
