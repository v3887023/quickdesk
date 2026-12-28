#pragma once
#include <windows.h>
#include <cstdio>
#include <string>

namespace quickview_host {

inline std::wstring desktopName(HDESK desk) {
    if (!desk)
        return {};
    wchar_t buf[128]{};
    DWORD needed = 0;
    if (GetUserObjectInformationW(desk, UOI_NAME, buf, sizeof(buf), &needed))
        return buf;
    return {};
}

inline bool syncThreadToInputDesktop(HDESK &curDesk, std::wstring &curName) {
    HDESK desk = OpenInputDesktop(0, FALSE, GENERIC_ALL);
    if (!desk) {
        desk = OpenInputDesktop(0, FALSE,
                                DESKTOP_READOBJECTS | DESKTOP_SWITCHDESKTOP |
                                DESKTOP_WRITEOBJECTS | DESKTOP_CREATEWINDOW);
    }
    if (!desk)
        return false;

    std::wstring nextName = desktopName(desk);
    std::wstring actualThreadDesk = desktopName(GetThreadDesktop(GetCurrentThreadId()));

    if (!nextName.empty() && actualThreadDesk == nextName) {
        curName = nextName;
        CloseDesktop(desk);
        return false;
    }

    if (!SetThreadDesktop(desk)) {
        fprintf(stderr, "syncThreadToInputDesktop SetThreadDesktop(%ls) failed err=%lu (was %ls)\n",
                nextName.c_str(), GetLastError(), actualThreadDesk.c_str());
        CloseDesktop(desk);
        return false;
    }
    if (curDesk)
        CloseDesktop(curDesk);
    curDesk = desk;
    curName = nextName;
    return true;
}

inline void triggerSecureAttentionSequence() {
    static HMODULE sasMod = LoadLibraryW(L"sas.dll");
    if (!sasMod)
        return;
    using SendSasFn = void(WINAPI *)(BOOL);
    static auto sendSas = reinterpret_cast<SendSasFn>(GetProcAddress(sasMod, "SendSAS"));
    if (sendSas)
        sendSas(FALSE);
}

} // namespace quickview_host
