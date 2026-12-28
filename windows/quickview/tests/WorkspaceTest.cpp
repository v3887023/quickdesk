#include "Workspace.h"
#include "WorkspaceKeys.h"
#include <cassert>
#include <string>

using namespace quickview::workspace;
static void keys() {
    auto chord = [](uint64_t mods, uint64_t idx) -> uint64_t {
        return 1ULL + 64ULL * mods + idx;
    };
    // F11(10), Ctrl+Alt+PageUp(3,48), Ctrl+Alt+PageDown(3,49), Ctrl+Alt+F8(3,7), number=Ctrl+Alt(3)
    const uint64_t table = marker | chord(0, 10) | (chord(3, 48) << slotBits) |
                           (chord(3, 49) << (2 * slotBits)) | (chord(3, 7) << (3 * slotBits)) |
                           (3ULL << numberShift);
    Keyboard keyboard;
    std::vector<int> events;
    auto send = [&](UINT vk, bool down) {events.push_back(down ? int(vk) : -int(vk));};
    auto key = [&](UINT vk, bool down, bool repeat = false) {
        return keyboard.route(table, vk, down, repeat, send);
    };
    assert(key(VK_F11,true)==1 && !key(VK_F11,true,true));
    key(VK_F11,false);
    key(VK_CONTROL,true);
    key(VK_MENU,true);
    assert(key(VK_PRIOR,true)==2);
    key(VK_PRIOR,false);
    assert(key(VK_NEXT,true)==3);
    key(VK_NEXT,false);
    assert(key(VK_F8,true)==4);
    key(VK_F8,false);
    assert(key('2',true)==12);
    key('2',false);
    key(VK_MENU,false);
    key(VK_CONTROL,false);
    assert(events.empty());

    assert(!keyboard.route(marker,VK_F11,true,false,send));
    key(VK_F11,false);
    key(VK_CONTROL,true);
    key('V',true);
    key('V',false);
    key(VK_CONTROL,false);
    assert((events==std::vector<int>{VK_F11,-VK_F11,VK_CONTROL,'V',-'V',-VK_CONTROL}));
    events.clear();
    key(VK_SHIFT,true);
    keyboard.flush(send);
    key(VK_SHIFT,false);
    assert((events==std::vector<int>{VK_SHIFT,-VK_SHIFT}));
    events.clear();
    key(VK_CONTROL,true);
    key(VK_SHIFT,true);
    assert(keyboard.action(marker | (chord(5, 50) << slotBits), VK_LEFT)==2);
    keyboard.reset();
    key(VK_CONTROL,false);
    key(VK_SHIFT,false);
    assert(events.empty());
}

static void panel() {
    const auto flag = L"QUICKDESK_QUICKVIEW_EMBEDDED";
    const auto parent = L"QUICKDESK_VIEW_PARENT";
    const auto pid = L"QUICKDESK_TAB_OWNER";
    auto rejected=[] {
        try { panelFromEnvironment(); return false; }
        catch(const std::runtime_error &) { return true; }
    };
    SetEnvironmentVariableW(flag,L"1");
    SetEnvironmentVariableW(parent,nullptr);
    SetEnvironmentVariableW(pid,nullptr);
    assert(rejected());
    HWND h=CreateWindowW(L"STATIC",L"",WS_POPUP,0,0,640,360,nullptr,nullptr,nullptr,nullptr);
    assert(h);
    HWND child=CreateWindowW(L"STATIC",L"",WS_CHILD,0,0,640,360,h,nullptr,nullptr,nullptr);
    assert(child);
    HANDLE rd,wr;
    assert(CreatePipe(&rd,&wr,nullptr,0));
    auto prev=GetStdHandle(STD_OUTPUT_HANDLE);
    SetStdHandle(STD_OUTPUT_HANDLE,wr);
    auto handle=std::to_wstring(reinterpret_cast<UINT_PTR>(h));
    SetEnvironmentVariableW(parent,handle.c_str());
    SetEnvironmentVariableW(pid,L"0");
    assert(rejected());
    SetEnvironmentVariableW(pid,std::to_wstring(GetCurrentProcessId()+1).c_str());
    assert(rejected());
    SetEnvironmentVariableW(pid,std::to_wstring(GetCurrentProcessId()).c_str());
    for (auto s : {L"-1",L" 1",L"18446744073709551616",L"0"}) {
        SetEnvironmentVariableW(parent,s);
        assert(rejected());
    }
    SetEnvironmentVariableW(parent,handle.c_str());
    assert(panelFromEnvironment()==h);
    announce(child,h,1920,1080);
    char line[64]{};
    DWORD got;
    assert(ReadFile(rd,line,sizeof(line),&got,nullptr));
    assert(std::string(line,got)=="QUICKVIEW_READY 1920x1080\n");
    DestroyWindow(h);
    assert(rejected());
    SetStdHandle(STD_OUTPUT_HANDLE,prev);
    CloseHandle(rd);
    CloseHandle(wr);
}

int main() {
    keys();
    panel();
    puts("Workspace PASS");
}
