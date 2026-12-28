#pragma once
#include <windows.h>
#include <string>

namespace quickview_host {

inline bool syncThreadToInputDesktop(HDESK &curDesk, std::wstring &curName) {
    HDESK desk = OpenInputDesktop(0, FALSE, GENERIC_ALL);
    if (!desk) {
        desk = OpenInputDesktop(0, FALSE,
                                DESKTOP_READOBJECTS | DESKTOP_SWITCHDESKTOP |
                                DESKTOP_WRITEOBJECTS | DESKTOP_CREATEWINDOW);
    }
    if (!desk)
        return false;

    wchar_t buf[128]{};
    DWORD needed = 0;
    std::wstring nextName;
    if (GetUserObjectInformationW(desk, UOI_NAME, buf, sizeof(buf), &needed))
        nextName = buf;

    if (curDesk && !nextName.empty() && nextName == curName) {
        CloseDesktop(desk);
        return false;
    }

    if (!SetThreadDesktop(desk)) {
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
