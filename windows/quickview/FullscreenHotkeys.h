#pragma once
#include <windows.h>
#include <algorithm>
#include <functional>
#include <unordered_map>
#include <vector>
#include "WorkspaceKeys.h"

namespace quickview {

// 全屏画面获得焦点时，在 Windows 分发全局热键前截获远端系统键与功能键。
class FullscreenHotkeys {
    struct Captured {
        UINT vk = 0;
        bool passRelease = false;
    };

    HHOOK hook_ = nullptr;
    HWND target_ = nullptr;
    HWND panel_ = nullptr;
    std::function<void(UINT, bool)> sendKey_;
    std::vector<UINT> held_;
    std::unordered_map<UINT, Captured> captured_;

    static FullscreenHotkeys *&instance() {
        static FullscreenHotkeys *ptr = nullptr;
        return ptr;
    }

    static bool isWin(UINT vk) { return vk == VK_LWIN || vk == VK_RWIN; }
    static bool isAlt(UINT vk) { return vk == VK_MENU || vk == VK_LMENU || vk == VK_RMENU; }
    static bool isCtrl(UINT vk) { return vk == VK_CONTROL || vk == VK_LCONTROL || vk == VK_RCONTROL; }
    static bool isShift(UINT vk) { return vk == VK_SHIFT || vk == VK_LSHIFT || vk == VK_RSHIFT; }
    static bool isModifier(UINT vk) { return isWin(vk) || isAlt(vk) || isCtrl(vk) || isShift(vk); }
    static bool isFunction(UINT vk) { return vk >= VK_F1 && vk <= VK_F12; }

    static bool shouldForward(UINT vk, bool fullscreen, bool remoteWin, bool alt, bool ctrl, bool standalone) {
        if (isWin(vk) || remoteWin || (alt && vk == VK_TAB))
            return fullscreen;
        if (standalone && ((alt && (vk == VK_ESCAPE || vk == VK_F4 || vk == VK_SPACE)) || (ctrl && vk == VK_ESCAPE)))
            return true;
        return fullscreen && isFunction(vk) && !(standalone && vk == VK_F11);
    }

    bool matchesWorkspaceAction(uint64_t bindings, UINT vk) const {
        if (!(bindings & workspace::marker) || !isFunction(vk))
            return false;
        unsigned mask = 0;
        for (UINT h : held_) {
            if (isCtrl(h)) mask |= 1;
            else if (isAlt(h)) mask |= 2;
            else if (isShift(h)) mask |= 4;
            else if (isWin(h)) mask |= 8;
        }
        if (mask > 7) return false;
        int idx = workspace::keyIndex(vk);
        if (idx < 0 || idx >= 12) return false;
        if ((mask & 2) && vk == VK_F4) return false;
        uint64_t code = 1ULL + 64ULL * uint64_t(mask) + uint64_t(idx);
        for (unsigned i = 0; i < 4; ++i) {
            if (((bindings >> (workspace::slotBits * i)) & ((1ULL << workspace::slotBits) - 1ULL)) == code)
                return true;
        }
        return false;
    }

    bool route(UINT vk, bool down, HWND focus) {
        if (!down) {
            held_.erase(std::remove(held_.begin(), held_.end(), vk), held_.end());
            auto it = captured_.find(vk);
            if (it != captured_.end()) {
                bool passRelease = it->second.passRelease;
                captured_.erase(it);
                if (sendKey_)
                    sendKey_(vk, false);
                return !passRelease;
            }
            return false;
        }

        bool alt = false, ctrl = false, remoteWin = false;
        for (UINT h : held_) {
            if (isAlt(h)) alt = true;
            if (isCtrl(h)) ctrl = true;
        }
        for (const auto &kv : captured_) {
            if (isWin(kv.first)) {
                remoteWin = true;
                break;
            }
        }
        if (isModifier(vk) && std::find(held_.begin(), held_.end(), vk) == held_.end())
            held_.push_back(vk);

        auto capIt = captured_.find(vk);
        if (capIt != captured_.end())
            return !capIt->second.passRelease;

        if (!target_ || focus != target_)
            return false;

        uint64_t bindings = 0;
        bool fullscreen = false;
        if (panel_) {
            bindings = uint64_t(reinterpret_cast<UINT_PTR>(GetPropW(panel_, workspace::property)));
            fullscreen = (bindings & workspace::fullscreenSystemKeys) != 0;
        }

        if (!shouldForward(vk, fullscreen, remoteWin, alt, ctrl, panel_ == nullptr))
            return false;

        if (!remoteWin && matchesWorkspaceAction(bindings, vk))
            return false;

        if ((alt && vk == VK_TAB) || isWin(vk) || isFunction(vk)) {
            for (UINT h : held_) {
                if (!isWin(h) && captured_.find(h) == captured_.end()) {
                    if (sendKey_)
                        sendKey_(h, true);
                    captured_.emplace(h, Captured{h, true});
                }
            }
        }

        if (sendKey_)
            sendKey_(vk, true);
        captured_.emplace(vk, Captured{vk, false});
        return true;
    }

    static LRESULT CALLBACK hookProc(int code, WPARAM wp, LPARAM lp) {
        if (code >= 0) {
            bool down = (wp == WM_KEYDOWN || wp == WM_SYSKEYDOWN);
            bool up = (wp == WM_KEYUP || wp == WM_SYSKEYUP);
            if ((down || up) && instance()) {
                const auto *raw = reinterpret_cast<const KBDLLHOOKSTRUCT *>(lp);
                GUITHREADINFO gti{sizeof(gti)};
                HWND focus = GetGUIThreadInfo(0, &gti) ? gti.hwndFocus : nullptr;
                if (instance()->route(raw->vkCode, down, focus))
                    return 1;
            }
        }
        return CallNextHookEx(nullptr, code, wp, lp);
    }

public:
    void install(HWND target, HWND panel, std::function<void(UINT, bool)> sendKey) {
        uninstall();
        target_ = target;
        panel_ = panel;
        sendKey_ = std::move(sendKey);
        instance() = this;
        hook_ = SetWindowsHookExW(WH_KEYBOARD_LL, hookProc, nullptr, 0);
    }

    void reset() {
        held_.clear();
        captured_.clear();
    }

    void uninstall() {
        if (hook_) {
            UnhookWindowsHookEx(hook_);
            hook_ = nullptr;
        }
        if (instance() == this)
            instance() = nullptr;
        reset();
        target_ = nullptr;
        panel_ = nullptr;
        sendKey_ = nullptr;
    }

    ~FullscreenHotkeys() { uninstall(); }
};

} // namespace quickview
