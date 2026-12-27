#pragma once
#include <windows.h>
#include <algorithm>
#include <bitset>
#include <cstdint>
#include <vector>

namespace quickview::workspace {
// 与 shared/workspace_keys.rs 版本 1 一致。只给父面板发送动作编号。
inline constexpr auto property = L"QuickDesk.Keys.1";
inline constexpr UINT actionMessage = WM_APP + 0x472;
inline constexpr uint32_t marker = 1u << 30;

inline unsigned modifier(UINT key) {
    switch (key) {
    case VK_CONTROL: case VK_LCONTROL: case VK_RCONTROL: return 1;
    case VK_MENU: case VK_LMENU: case VK_RMENU: return 2;
    case VK_SHIFT: case VK_LSHIFT: case VK_RSHIFT: return 4;
    case VK_LWIN: case VK_RWIN: return 8;
    default: return 0;
    }
}

class Keyboard {
    std::vector<UINT> held;
    std::bitset<256> sent, local;
    bool consumed = false;

public:
    unsigned action(uint32_t table, UINT key) const {
        if (!(table & marker)) return 0;
        unsigned mask = 0;
        for (auto vk : held) mask |= modifier(vk);
        unsigned mods;
        switch (mask) {
        case 0: mods = 0; break;
        case 3: mods = 1; break;
        case 5: mods = 2; break;
        case 6: mods = 3; break;
        default: return 0;
        }
        if (key >= '1' && key <= '9')
            return mods && mods == ((table >> 28) & 3) ? key - '0' + 10 : 0;
        unsigned code = 0;
        if (key >= VK_F1 && key <= VK_F12) code = key - VK_F1 + 1;
        else if (mods) {
            switch (key) {
            case VK_PRIOR: code = 13; break;
            case VK_NEXT: code = 14; break;
            case VK_LEFT: code = 15; break;
            case VK_RIGHT: code = 16; break;
            }
        }
        if (!code) return 0;
        code += mods * 16;
        for (unsigned i = 0; i < 4; ++i) {
            if (((table >> (7*i)) & 127) == code) return i + 1;
        }
        return 0;
    }

    // 修饰键只在确定用于远端操作后按原顺序发出。
    template<class Send>
    void flush(Send send) {
        for (auto vk : held) {
            if (!sent[vk]) {
                send(vk, true);
                sent.set(vk);
            }
        }
        consumed = false;
    }

    template<class Send>
    unsigned route(uint32_t table, UINT key, bool down, bool repeat, Send send) {
        if (key >= sent.size()) return 0;
        if (modifier(key)) {
            auto pos = std::find(held.begin(), held.end(), key);
            if (down) {
                if (pos == held.end()) held.push_back(key);
            } else if (pos != held.end()) {
                if (!consumed) flush(send);
                held.erase(pos);
                if (sent[key]) send(key, false);
                sent.reset(key);
                if (held.empty()) consumed = false;
            }
            return 0;
        }
        if (local[key]) {
            if (!down) local.reset(key);
            return 0;
        }
        if (down) {
            if (auto code = action(table, key); code && !sent[key]) {
                local.set(key);
                consumed = true;
                return repeat ? 0 : code;
            }
            flush(send);
        } else if (!sent[key]) {
            return 0; // 失焦前已批量释放，忽略迟到的抬键。
        }
        send(key, down);
        sent.set(key, down);
        return 0;
    }

    void reset() {
        held.clear();
        sent.reset();
        local.reset();
        consumed = false;
    }
};
} // namespace quickview::workspace
