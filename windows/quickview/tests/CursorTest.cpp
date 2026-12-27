// Run as a console program with the raw output of CursorFeed.m on stdin.
// Verifies Windows cursor size, hotspot, menu state and a disconnected feed.
#include "MacCursor.h"
#include <cassert>
#include <string>
#include <iterator>
#include <iostream>
#include <fcntl.h>
#include <io.h>

static void checkMacCursor(HCURSOR cursor, const BYTE *frame, UINT dpi, bool big) {
    ICONINFO icon{};
    assert(GetIconInfo(cursor,&icon) && !icon.fIcon);
    BITMAP bmp{};
    assert(GetObject(icon.hbmColor,sizeof(bmp),&bmp));
    auto dimension=[&](int n){return int(std::lround(n*std::clamp(double(dpi)/96*(big?1.5:1.),1.,3.)));};
    assert(bmp.bmWidth==dimension(frame[4]) && bmp.bmHeight==dimension(frame[5]));
    assert(icon.xHotspot==DWORD(MulDiv(frame[6],bmp.bmWidth,frame[4])));
    assert(icon.yHotspot==DWORD(MulDiv(frame[7],bmp.bmHeight,frame[5])));
    printf("%ldx%ld hotspot %lu,%lu\n",bmp.bmWidth,bmp.bmHeight,icon.xHotspot,icon.yHotspot);
    DeleteObject(icon.hbmMask);
    DeleteObject(icon.hbmColor);
}
int main(int argc, char **argv) {
    std::vector<BYTE> data;
    if (argc == 2 && std::string(argv[1]) == "--synthetic") {
        data = {'Q', 'V', 'C', '1', 16, 20, 6, 9};
        data.resize(8 + 16*20*16, 255);
    } else {
        _setmode(_fileno(stdin),_O_BINARY);
        data.assign(std::istreambuf_iterator<char>(std::cin), {});
    }
    assert(data.size()>=8 && data.size()==8+size_t(data[4])*data[5]*16);
    SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    HWND window=CreateWindowW(L"STATIC",L"QuickView Test",WS_OVERLAPPEDWINDOW,
                             0,0,640,360,nullptr,nullptr,GetModuleHandle(nullptr),nullptr);
    assert(window);
    HANDLE readEnd,writeEnd;
    assert(CreatePipe(&readEnd,&writeEnd,nullptr,160000));
    SetStdHandle(STD_INPUT_HANDLE,readEnd);
    MacCursor style;
    style.init(window,stdout,false,false);
    HMENU sub=GetSubMenu(GetSystemMenu(window,FALSE),0);
    assert(sub && GetMenuItemCount(sub)==3);
    DWORD sent;
    assert(WriteFile(writeEnd,data.data(),7,&sent,nullptr));
    assert(!style.poll(window));
    assert(WriteFile(writeEnd,data.data()+7,DWORD(data.size()-7),&sent,nullptr));
    assert(style.poll(window));
    auto windows=LoadCursor(nullptr,IDC_ARROW);
    auto dpi=GetDpiForWindow(window);
    for (int i:{0,1,2,0}) {
        assert(style.select(window,GetMenuItemID(sub,i)));
        assert(GetMenuState(sub,i,MF_BYPOSITION)&MF_CHECKED);
        if(i==2)assert(style.current()==windows);
        else checkMacCursor(style.current(),data.data(),dpi,i==1);
    }
    assert(style.selectStyle(window, 2) && style.current() == windows);
    assert(!style.selectStyle(window, 3) && style.current() == windows);
    assert(!style.selectStyle(window, WPARAM(-1)));
    assert(style.selectStyle(window, 1));
    checkMacCursor(style.current(),data.data(),dpi,true);
    assert(style.selectStyle(window, 0));
    checkMacCursor(style.current(),data.data(),dpi,false);
    CloseHandle(writeEnd);
    assert(style.poll(window) && style.current()==windows);
    CloseHandle(readEnd);
    DestroyWindow(window);
    puts("PASS");
}
