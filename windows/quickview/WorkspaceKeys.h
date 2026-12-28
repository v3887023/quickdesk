#pragma once
#include <windows.h>
#include <algorithm>
#include <bitset>
#include <cstdint>
#include <vector>

namespace quickview::workspace {
// 与 shared/workspace_keys.rs 版本 2 一致。只给父面板发送动作编号。
inline constexpr auto property = L"QuickDesk.Keys.2";
inline constexpr UINT actionMessage = WM_APP + 0x472;
inline constexpr unsigned slotBits = 10;
inline constexpr unsigned numberShift = 4 * slotBits;
inline constexpr uint64_t marker = 1ULL << (numberShift + 3);
inline constexpr uint64_t fullscreenSystemKeys = marker << 1;

inline unsigned modifier(UINT key) {
    switch (key) {
    case VK_CONTROL: case VK_LCONTROL: case VK_RCONTROL: return 1;
    case VK_MENU: case VK_LMENU: case VK_RMENU: return 2;
    case VK_SHIFT: case VK_LSHIFT: case VK_RSHIFT: return 4;
    case VK_LWIN: case VK_RWIN: return 8;
    default: return 0;
    }
}

inline int keyIndex(UINT key) {
    if (key >= VK_F1 && key <= VK_F12) return int(key - VK_F1);
    if (key >= 'A' && key <= 'Z') return 12 + int(key - 'A');
    if (key >= '0' && key <= '9') return 38 + int(key - '0');
    switch (key) {
    case VK_PRIOR: return 48;
    case VK_NEXT: return 49;
    case VK_LEFT: return 50;
    case VK_RIGHT: return 51;
    case VK_UP: return 52;
    case VK_DOWN: return 53;
    case VK_HOME: return 54;
    case VK_END: return 55;
    case VK_INSERT: return 56;
    case VK_DELETE: return 57;
    case VK_OEM_MINUS: return 58;
    case VK_OEM_PLUS: return 59;
    case VK_OEM_COMMA: return 60;
    case VK_OEM_PERIOD: return 61;
    case VK_OEM_2: return 62;
    case VK_OEM_5: return 63;
    default: return -1;
    }
}

class Keyboard {
    std::vector<UINT> held;
    std::bitset<256> sent, local;
    bool consumed = false;

public:
    unsigned action(uint64_t table, UINT key) const {
        if (!(table & marker)) return 0;
        unsigned mask = 0;
        for (auto vk : held) mask |= modifier(vk);
        if (mask > 7) return 0;
        if (mask != 0 && ((table >> numberShift) & 7ULL) == mask && key >= '1' && key <= '9')
            return key - '0' + 10;
        int idx = keyIndex(key);
        if (idx < 0) return 0;
        bool function = idx < 12;
        bool printable = (idx >= 12 && idx < 48) || idx >= 58;
        if ((mask == 0 && !function) || (mask == 4 && printable) ||
            ((mask & 2) && key == VK_F4) || (mask == 3 && key == VK_END))
            return 0;
        uint64_t code = 1ULL + 64ULL * uint64_t(mask) + uint64_t(idx);
        for (unsigned i = 0; i < 4; ++i) {
            if (((table >> (slotBits * i)) & ((1ULL << slotBits) - 1ULL)) == code)
                return i + 1;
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
    unsigned route(uint64_t table, UINT key, bool down, bool repeat, Send send) {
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
