// 窗口输入和视口映射。嵌入模式下父窗口持有布局与全屏切换。
#include "Renderer.h"
#include "Stream.h"
#include "Workspace.h"
#include "WorkspaceKeys.h"
#include <filesystem>
#include <share.h>
#include <thread>
#include <windowsx.h>

namespace quickview {
using namespace std;

static bool paneVisible;
static workspace::Keyboard keyboard;
static std::atomic<uint32_t> winFileBatchSeq{0};
static void sendKey(UINT key, bool down) {
    if (hasImage) command("k %d %d\n", int(key), int(down));
}
static void sendFilesToMacAsync(std::vector<std::wstring> paths) {
    uint32_t batchId = ++winFileBatchSeq;
    std::thread([batchId, paths = std::move(paths)]() {
        uint32_t fileCount = uint32_t(paths.size());
        uint32_t sentCount = 0;
        for (uint32_t idx = 0; idx < fileCount && !stopping && winFileBatchSeq.load() == batchId; ++idx) {
            std::filesystem::path fp(paths[idx]);
            std::error_code ec;
            uint64_t fsize = std::filesystem::file_size(fp, ec);
            if (ec)
                continue;
            std::string nameUtf8 = ClipboardSync::wideToUtf8(fp.filename().wstring());
            if (nameUtf8.empty())
                continue;
            FILE *f = _wfsopen(paths[idx].c_str(), L"rb", _SH_DENYNO);
            if (!f)
                continue;
            std::string start = "FS " + std::to_string(batchId) + " " + std::to_string(idx) + " " +
                                std::to_string(fileCount) + " " + std::to_string(fsize) + " " +
                                ClipboardSync::encodeBase64(nameUtf8.data(), nameUtf8.size()) + "\n";
            if (!transmit(start.data(), int(start.size()))) {
                fclose(f);
                return;
            }
            std::vector<BYTE> buf(48 * 1024);
            while (!stopping && winFileBatchSeq.load() == batchId) {
                size_t got = fread(buf.data(), 1, buf.size(), f);
                if (!got)
                    break;
                std::string pkt = "FC " + std::to_string(batchId) + " " + std::to_string(idx) + " " +
                                  ClipboardSync::encodeBase64(buf.data(), got) + "\n";
                if (!transmit(pkt.data(), int(pkt.size()))) {
                    fclose(f);
                    return;
                }
            }
            fclose(f);
            ++sentCount;
        }
        if (sentCount > 0 && !stopping && winFileBatchSeq.load() == batchId) {
            std::string end = "FE " + std::to_string(batchId) + "\n";
            transmit(end.data(), int(end.size()));
        }
    }).detach();
}
static void syncClipboardToMac(HWND hwnd) {
    HWND clip = clipWindow ? clipWindow : hwnd;
    if (probe || !hasImage || stopping || !clip)
        return;
    std::vector<std::wstring> files;
    bool busy = false;
    bool hasDrop = false;
    if (clipboardSync.captureFilesForMac(clip, files, &busy, &hasDrop)) {
        sendFilesToMacAsync(std::move(files));
        return;
    }
    if (busy || hasDrop)
        return;
    std::string cmd = clipboardSync.captureForMac(clip, &busy);
    if (!busy && !cmd.empty() && !transmit(cmd.data(), int(cmd.size())))
        PostMessage(window, endMessage, 0, 0);
}
static constexpr UINT requestFullscreen = WM_APP + 0x471;

static bool overImage(int x, int y) {
    return hasImage && x >= viewport.TopLeftX && y >= viewport.TopLeftY &&
           x < viewport.TopLeftX + viewport.Width && y < viewport.TopLeftY + viewport.Height;
}
static void updatePointer(HWND hwnd) {
    POINT pt{};
    if (probe || !GetCursorPos(&pt) || WindowFromPoint(pt)!=hwnd || !ScreenToClient(hwnd,&pt)) return;
    RECT bounds{};
    if (!GetClientRect(hwnd,&bounds) || !PtInRect(&bounds,pt)) return;
    if (!overImage(pt.x,pt.y)) SetCursor(LoadCursor(nullptr,IDC_ARROW));
    else SetCursor(embeddedCursor ? nullptr : pointerStyle.current());
}
static bool movePointer(LPARAM lp, bool clampOutside, int button=-1, int pressed=0) {
    if (!hasImage || !viewport.Width || !viewport.Height)
        return false;
    float u = (GET_X_LPARAM(lp) - viewport.TopLeftX) / viewport.Width;
    float v = (GET_Y_LPARAM(lp) - viewport.TopLeftY) / viewport.Height;
    if (!clampOutside && !overImage(GET_X_LPARAM(lp), GET_Y_LPARAM(lp)))
        return false;
    int x = clamp(int(u * width), 0, int(width) - 1);
    int y = clamp(int(v * height), 0, int(height) - 1);
    if (button < 0) {
        command("m %d %d\n", x, y);
    } else {
        // Send position and button together, without a second socket write.
        char buf[80];
        int n=sprintf_s(buf,"m %d %d\nb %d %d\n",x,y,button,pressed);
        if (!transmit(buf,n)) PostMessage(window,endMessage,0,0);
    }
    return true;
}
LRESULT CALLBACK onMessage(HWND hwnd, UINT msg, WPARAM wp, LPARAM lp) {
    static unsigned buttons;
    static int wheel, hwheel;
    auto releaseInput = [hwnd] {
        buttons = 0;
        wheel = 0;
        hwheel = 0;
        keyboard.reset();
        fullscreenHotkeys.reset();
        if (GetCapture() == hwnd)
            ReleaseCapture();
        if (!stopping)
            command("r\n");
    };
    try {
        if (viewParent) {
            if (msg == workspace::cursorMessage) {
                if (workspace::owner && !lp && workspace::validPanel(viewParent) &&
                    pointerStyle.selectStyle(hwnd, wp)) updatePointer(hwnd);
                return 0;
            }
            if (msg == workspace::sasMessage) {
                if (workspace::owner && !lp && workspace::validPanel(viewParent) && hasImage && !stopping)
                    transmit("SAS\n", 4);
                return 0;
            }
            if (msg == workspace::privacyMessage) {
                if (workspace::owner && !lp && workspace::validPanel(viewParent) && hasImage && !stopping)
                    transmit(wp ? "V 1\n" : "V 0\n", 4);
                return 0;
            }
            if (msg == workspace::bitrateMessage) {
                if (workspace::owner && !lp && workspace::validPanel(viewParent) && hasImage && !stopping) {
                    char cmd[32]{};
                    int len = sprintf_s(cmd, "B %u\n", unsigned(wp));
                    if (len > 0)
                        transmit(cmd, size_t(len));
                }
                return 0;
            }
            if (msg == WM_GETDLGCODE)
                return DLGC_WANTALLKEYS | DLGC_WANTARROWS | DLGC_WANTTAB;
            if (msg == WM_DPICHANGED_AFTERPARENT || msg == WM_DPICHANGED) {
                // Placement always belongs to the host, including DPI transitions.
                pointerStyle.refresh(hwnd);
                updatePointer(hwnd);
                return 0;
            }
            if ((msg >= WM_MOUSEFIRST && msg <= WM_MOUSELAST) ||
                (msg >= WM_KEYFIRST && msg <= WM_KEYLAST)) {
                if (!visibleInHost(hwnd) || !IsWindowEnabled(viewParent))
                    return 0;
                if (!workspace::owner && wp == VK_F11 && (msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN ||
                                     msg == WM_KEYUP || msg == WM_SYSKEYUP)) {
                    if ((msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN) && !(lp & (1L << 30)))
                        PostMessageW(viewParent, requestFullscreen, 0, 0);
                    return 0;
                }
            }
            if ((msg == WM_SHOWWINDOW || msg == WM_ENABLE) && !wp) {
                paneVisible = false;
                releaseInput();
            }
        }
        // A benchmark is an isolated input test. Don't forward an unrelated
        // mouse move or keystroke while someone works in another window.
        if (probe &&
            ((msg >= WM_MOUSEFIRST && msg <= WM_MOUSELAST) || (msg >= WM_KEYFIRST && msg <= WM_KEYLAST)))
            return DefWindowProc(hwnd, msg, wp, lp);
        switch (msg) {
        case WM_SYSCOMMAND:
            if (pointerStyle.select(hwnd,UINT(wp & 0xFFF0))) {
                updatePointer(hwnd);
                return 0;
            }
            return DefWindowProc(hwnd,msg,wp,lp);
        case WM_SETCURSOR:
            if (!probe && LOWORD(lp) == HTCLIENT) {
                POINT pt{};
                if (GetCursorPos(&pt) && ScreenToClient(hwnd,&pt) && overImage(pt.x,pt.y)) {
                    SetCursor(embeddedCursor ? nullptr : pointerStyle.current());
                    return TRUE;
                }
            }
            return DefWindowProc(hwnd,msg,wp,lp);
        case WM_DESTROY:
            if (!probe)
                RemoveClipboardFormatListener(hwnd);
            [[fallthrough]];
        case WM_CLOSE:
        case endMessage:
            if (!stopping) {
                releaseInput();
                stopping = true;
                shutdown(sock, SD_BOTH);
                PostQuitMessage(0);
                if (msg != WM_DESTROY && !snapshot.empty() && hasImage)
                    draw(false, true);
            }
            return 0;
        case cursorUpdateMessage:
            if (!embeddedCursor && pointerStyle.poll(hwnd))
                updatePointer(hwnd);
            return 0;
        case clipboardUpdateMessage: {
            clipboardSync.applyIncoming(clipWindow ? clipWindow : hwnd);
            auto cp = clipboardSync.progress();
            if (cp.recentlyReady) {
                workspace::reportClip("ready", cp.received, cp.total);
            }
            return 0;
        }
        case WM_CLIPBOARDUPDATE:
            syncClipboardToMac(hwnd);
            return 0;
        case WM_SETFOCUS:
            syncClipboardToMac(hwnd);
            return DefWindowProc(hwnd, msg, wp, lp);
        case frameMessage: {
            Picture pic = takePicture();
            if (pic.sample) {
                bool first = !hasImage;
                upload(pic);
                pic.sample.Reset();
                receiveToSubmit.push_back(ms(pic.received));
                draw(true);
                if (first) {
                    updatePointer(hwnd);
                    syncClipboardToMac(hwnd);
                }
            }
            // A constant supply of posted pictures can starve WM_TIMER.
            [[fallthrough]];
        }
        case WM_TIMER:
            if (ownerProcess && WaitForSingleObject(ownerProcess, 0) == WAIT_OBJECT_0) {
                PostMessage(hwnd, WM_CLOSE, 0, 0);
                return 0;
            }
            if (viewParent) {
                if (!workspace::validPanel(viewParent) || GetParent(hwnd) != viewParent) {
                    PostMessage(hwnd, WM_CLOSE, 0, 0);
                    return 0;
                }
                // Hiding an ancestor doesn't necessarily send WM_SHOWWINDOW to
                // this child. Keep decoding while hidden and repaint the latest
                // texture when the panel returns, even on a static desktop.
                bool visible = visibleInHost(hwnd) && IsWindowEnabled(viewParent);
                if (visible != paneVisible) {
                    paneVisible = visible;
                    if (visible) {
                        if (msg != frameMessage)
                            draw(false);
                        updatePointer(hwnd);
                    } else {
                        releaseInput();
                    }
                }
            }
            if (!embeddedCursor && pointerStyle.poll(hwnd)) updatePointer(hwnd);
            if (!probe) {
                clipboardSync.applyIncoming(clipWindow ? clipWindow : hwnd);
                syncClipboardToMac(hwnd);
            }
            if (ms(tick) >= 1000)
                report();
            if (seconds && ms(start) >= seconds * 1000.)
                PostMessage(hwnd, WM_CLOSE, 0, 0);
            if (latencyProbe && hasImage && ms(start)>900 && !awaitingChange &&
                clickCount<20 && (!clickCount || ms(clickTime)>=260)) {
                clickTime=Clock::now();
                clickCount++;
                awaitingChange=true;
                command("m %d %d\nb 0 1\nb 0 0\n", width / 2, height / 2);
                if (!probeSent) {probeSent=true; probeTime=clickTime;}
            }
            if (probe && !latencyProbe && !probeSent && hasImage && ms(start) >= 2000) {
                command("m %d %d\nb 0 1\nb 0 0\n", width / 2, height / 2);
                for (int key : {50, 52, 54, 56})
                    command("k %d 1\nk %d 0\n", key, key);
                fprintf(logFile, "probe center + 2468 sent\n");
                fflush(logFile);
                probeSent = true;
                probeTime = Clock::now();
            }
            // No new pictures arrive on a static desktop. Re-draw the cached
            // texture for the snapshot; don't count that as a new video frame.
            if (hasImage && !snapshot.empty() &&
                (probe ? (probeSent && ms(probeTime) >= 800) : ms(start) >= 900))
                draw(false, true);
            return 0;
        case WM_SIZE:
            if (wp != SIZE_MINIMIZED && hasImage) {
                draw(false);
                updatePointer(hwnd);
            }
            return 0;
        case WM_DPICHANGED: {
            auto r = (RECT *)lp;
            SetWindowPos(hwnd, nullptr, r->left, r->top, r->right - r->left, r->bottom - r->top,
                         SWP_NOZORDER | SWP_NOACTIVATE);
            pointerStyle.refresh(hwnd);
            updatePointer(hwnd);
            return 0;
        }
        case WM_PAINT: {
            PAINTSTRUCT p;
            BeginPaint(hwnd, &p);
            EndPaint(hwnd, &p);
            return 0;
        }
        case WM_MOUSEMOVE:
            movePointer(lp, buttons != 0);
            return 0;
        case WM_LBUTTONDOWN:
        case WM_RBUTTONDOWN:
        case WM_MBUTTONDOWN: {
            keyboard.flush(sendKey);
            if (viewParent && GetFocus() != hwnd)
                SetFocus(hwnd);
            int b = msg == WM_LBUTTONDOWN ? 0 : msg == WM_RBUTTONDOWN ? 1 : 2;
            if (!movePointer(lp, false, b, 1))
                return 0;
            buttons |= 1u << b;
            SetCapture(hwnd);
            return 0;
        }
        case WM_LBUTTONUP:
        case WM_RBUTTONUP:
        case WM_MBUTTONUP: {
            int b = msg == WM_LBUTTONUP ? 0 : msg == WM_RBUTTONUP ? 1 : 2;
            if (buttons & (1u << b)) {
                movePointer(lp, true, b, 0);
                buttons &= ~(1u << b);
                if (!buttons)
                    ReleaseCapture();
            }
            return 0;
        }
        case WM_XBUTTONDOWN: {
            keyboard.flush(sendKey);
            if (viewParent && GetFocus() != hwnd)
                SetFocus(hwnd);
            int b = GET_XBUTTON_WPARAM(wp) == XBUTTON1 ? 3 : 4;
            if (!movePointer(lp, false, b, 1))
                return TRUE;
            buttons |= 1u << b;
            SetCapture(hwnd);
            return TRUE;
        }
        case WM_XBUTTONUP: {
            int b = GET_XBUTTON_WPARAM(wp) == XBUTTON1 ? 3 : 4;
            if (buttons & (1u << b)) {
                movePointer(lp, true, b, 0);
                buttons &= ~(1u << b);
                if (!buttons)
                    ReleaseCapture();
            }
            return TRUE;
        }
        case WM_MOUSEWHEEL: {
            keyboard.flush(sendKey);
            POINT p{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
            ScreenToClient(hwnd, &p);
            if (!movePointer(MAKELPARAM(p.x, p.y), false))
                return 0;
            wheel += GET_WHEEL_DELTA_WPARAM(wp);
            if (wheel / WHEEL_DELTA)
                command("w %d\n", (wheel / WHEEL_DELTA) * 3);
            wheel %= WHEEL_DELTA;
            return 0;
        }
        case WM_MOUSEHWHEEL: {
            keyboard.flush(sendKey);
            POINT p{GET_X_LPARAM(lp), GET_Y_LPARAM(lp)};
            ScreenToClient(hwnd, &p);
            if (!movePointer(MAKELPARAM(p.x, p.y), false))
                return 0;
            hwheel += GET_WHEEL_DELTA_WPARAM(wp);
            if (hwheel / WHEEL_DELTA)
                command("h %d\n", -(hwheel / WHEEL_DELTA) * 3);
            hwheel %= WHEEL_DELTA;
            return 0;
        }
        case WM_KEYDOWN:
        case WM_SYSKEYDOWN:
        case WM_KEYUP:
        case WM_SYSKEYUP: {
            const bool down = msg == WM_KEYDOWN || msg == WM_SYSKEYDOWN;
            if (workspace::owner) {
                const auto table = uint64_t(reinterpret_cast<UINT_PTR>(
                    GetPropW(viewParent, workspace::property)));
                if (msg == WM_SYSKEYDOWN && wp == VK_F4 && !keyboard.action(table, VK_F4))
                    return DefWindowProc(hwnd, msg, wp, lp);
                auto code = keyboard.route(table, UINT(wp), down, (lp & (1L << 30)) != 0, sendKey);
                if (code && workspace::validPanel(viewParent))
                    PostMessageW(viewParent, workspace::actionMessage, code, 0);
            } else {
                if (msg == WM_SYSKEYDOWN && wp == VK_F4)
                    return DefWindowProc(hwnd, msg, wp, lp);
                sendKey(UINT(wp), down);
            }
            return 0;
        }
        case WM_CAPTURECHANGED:
            if (!buttons)
                return 0;
            [[fallthrough]];
        case WM_KILLFOCUS:
            releaseInput();
            return 0;
        }
    } catch (const exception &e) {
        fail(e.what());
        return 0;
    }
    return DefWindowProc(hwnd, msg, wp, lp);
}
} // namespace quickview
