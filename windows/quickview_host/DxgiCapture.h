#pragma once
#include <windows.h>
#include <d3d11_4.h>
#include <dxgi1_2.h>
#include <wrl/client.h>
#include <algorithm>
#include <cstdint>
#include <cstring>
#include <functional>
#include <vector>
#include "DesktopSwitch.h"

#ifndef DXGI_ERROR_MODE_CHANGE_IN_PROGRESS
#define DXGI_ERROR_MODE_CHANGE_IN_PROGRESS ((HRESULT)0x887A0025L)
#endif
#ifndef DXGI_ERROR_SESSION_DISCONNECTED
#define DXGI_ERROR_SESSION_DISCONNECTED ((HRESULT)0x887A0028L)
#endif

namespace quickview_host {

using Microsoft::WRL::ComPtr;

class DxgiCapture {
    ComPtr<ID3D11Device> device_;
    ComPtr<ID3D11DeviceContext> ctx_;
    ComPtr<IDXGIOutput1> output1_;
    ComPtr<IDXGIOutputDuplication> dup_;
    ComPtr<ID3D11Texture2D> frameTex_;
    std::vector<BYTE> cursorBuf_;
    std::vector<BYTE> lastQvc1_;
    UINT width_ = 0, height_ = 0;
    int originX_ = 0, originY_ = 0;
    bool useGdi_ = false;
    bool tempGdiFallback_ = false;
    HDESK captureDesk_ = nullptr;
    std::wstring captureDeskName_;
    ULONGLONG lastDeskCheckMs_ = 0;
    ULONGLONG lastDxgiRetryMs_ = 0;
    DWORD processSessionId_ = 0;
    bool startedOnConsole_ = false;
    std::function<bool()> onTopologyLost_;
    int consecutiveDupFail_ = 0;
    bool needsReconnect_ = false;
    HDC screenDc_ = nullptr;
    HDC memDc_ = nullptr;
    HBITMAP dib_ = nullptr;
    void *dibBits_ = nullptr;
    std::vector<BYTE> prevGdiBuf_;
    HCURSOR lastGdiCursor_ = nullptr;

    void releaseGdiDc() {
        if (screenDc_) {
            ReleaseDC(nullptr, screenDc_);
            screenDc_ = nullptr;
        }
    }

    bool ensureGdiSurfaces() {
        if (!screenDc_)
            screenDc_ = GetDC(nullptr);
        if (!memDc_)
            memDc_ = CreateCompatibleDC(screenDc_);
        if (!dib_) {
            BITMAPINFO bi{};
            bi.bmiHeader.biSize = sizeof(bi.bmiHeader);
            bi.bmiHeader.biWidth = LONG(width_);
            bi.bmiHeader.biHeight = -LONG(height_);
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 32;
            dib_ = CreateDIBSection(memDc_, &bi, DIB_RGB_COLORS, &dibBits_, nullptr, 0);
        }
        return screenDc_ && memDc_ && dib_ && dibBits_;
    }

    bool captureGdiIntoFrameTex(bool &hasNewFrame, std::vector<BYTE> &outCursorQvc1) {
        int curScrW = GetSystemMetrics(SM_CXSCREEN);
        int curScrH = GetSystemMetrics(SM_CYSCREEN);
        if (curScrW < int(width_) || curScrH < int(height_)) {
            fprintf(stderr, "DxgiCapture GDI primary screen %dx%d < capture %ux%u, skipping splice\n",
                    curScrW, curScrH, width_, height_);
            return false;
        }
        if (!ensureGdiSurfaces())
            return true;
        HGDIOBJ old = SelectObject(memDc_, dib_);
        BOOL ok = BitBlt(memDc_, 0, 0, int(width_), int(height_), screenDc_, originX_, originY_, SRCCOPY | CAPTUREBLT);
        SelectObject(memDc_, old);
        if (ok) {
            size_t bytes = size_t(width_) * height_ * 4;
            if (prevGdiBuf_.size() != bytes || std::memcmp(prevGdiBuf_.data(), dibBits_, bytes) != 0) {
                prevGdiBuf_.resize(bytes);
                std::memcpy(prevGdiBuf_.data(), dibBits_, bytes);
                ctx_->UpdateSubresource(frameTex_.Get(), 0, nullptr, dibBits_, width_ * 4, 0);
                hasNewFrame = true;
            }
        }
        CURSORINFO ci{sizeof(ci)};
        if (GetCursorInfo(&ci) && (ci.flags & CURSOR_SHOWING) && ci.hCursor != lastGdiCursor_) {
            lastGdiCursor_ = ci.hCursor;
            auto next = cursorHandleToQvc1(ci.hCursor);
            if (!next.empty() && next != lastQvc1_) {
                lastQvc1_ = next;
                outCursorQvc1 = std::move(next);
            }
        }
        return true;
    }

    bool refreshOutputOnCurrentDevice() {
        if (!device_)
            return false;
        ComPtr<IDXGIDevice> dxgiDev;
        ComPtr<IDXGIAdapter> curAdapter;
        DXGI_ADAPTER_DESC curDesc{};
        if (FAILED(device_.As(&dxgiDev)) || !dxgiDev ||
            FAILED(dxgiDev->GetAdapter(&curAdapter)) || !curAdapter ||
            FAILED(curAdapter->GetDesc(&curDesc)))
            return false;

        auto pickFromAdapter = [&](IDXGIAdapter *ad) -> bool {
            ComPtr<IDXGIOutput1> firstAttached;
            for (UINT oi = 0;; ++oi) {
                ComPtr<IDXGIOutput> out;
                if (ad->EnumOutputs(oi, &out) == DXGI_ERROR_NOT_FOUND)
                    break;
                DXGI_OUTPUT_DESC od{};
                if (FAILED(out->GetDesc(&od)) || !od.AttachedToDesktop)
                    continue;
                ComPtr<IDXGIOutput1> out1;
                if (FAILED(out.As(&out1)))
                    continue;
                if (od.DesktopCoordinates.left == 0 && od.DesktopCoordinates.top == 0) {
                    output1_ = out1;
                    return true;
                }
                if (!firstAttached)
                    firstAttached = out1;
            }
            if (firstAttached) {
                output1_ = firstAttached;
                return true;
            }
            return false;
        };

        ComPtr<IDXGIFactory1> freshFactory;
        if (SUCCEEDED(CreateDXGIFactory1(IID_PPV_ARGS(&freshFactory))) && freshFactory) {
            for (UINT ai = 0;; ++ai) {
                ComPtr<IDXGIAdapter1> ad;
                if (freshFactory->EnumAdapters1(ai, &ad) == DXGI_ERROR_NOT_FOUND)
                    break;
                DXGI_ADAPTER_DESC1 desc{};
                if (FAILED(ad->GetDesc1(&desc)))
                    continue;
                if (desc.AdapterLuid.LowPart == curDesc.AdapterLuid.LowPart &&
                    desc.AdapterLuid.HighPart == curDesc.AdapterLuid.HighPart) {
                    if (pickFromAdapter(ad.Get()))
                        return true;
                    break;
                }
            }
        }
        return pickFromAdapter(curAdapter.Get());
    }

    bool recreateDuplication(bool *shouldExit = nullptr) {
        dup_.Reset();
        if (onTopologyLost_) {
            onTopologyLost_();
            if (needsReconnect_) {
                if (shouldExit)
                    *shouldExit = true;
                return false;
            }
        }
        refreshOutputOnCurrentDevice();
        if (!output1_)
            return false;
        DXGI_OUTPUT_DESC od{};
        if (SUCCEEDED(output1_->GetDesc(&od))) {
            UINT nw = UINT(od.DesktopCoordinates.right - od.DesktopCoordinates.left) & ~1u;
            UINT nh = UINT(od.DesktopCoordinates.bottom - od.DesktopCoordinates.top) & ~1u;
            if (!od.AttachedToDesktop || (nw >= 200 && nh >= 200 && (nw != width_ || nh != height_))) {
                fprintf(stderr, "DxgiCapture output changed attached=%d %ux%u (was %ux%u), requesting reconnect\n",
                        od.AttachedToDesktop ? 1 : 0, nw, nh, width_, height_);
                needsReconnect_ = true;
                if (shouldExit)
                    *shouldExit = true;
                return false;
            }
        }
        HRESULT hr = E_FAIL;
        for (int retry = 0; retry < 3; ++retry) {
            hr = output1_->DuplicateOutput(device_.Get(), &dup_);
            if (SUCCEEDED(hr) && dup_) {
                consecutiveDupFail_ = 0;
                return true;
            }
            dup_.Reset();
            if (hr == DXGI_ERROR_SESSION_DISCONNECTED) {
                fprintf(stderr, "DxgiCapture session disconnected (0x%08lx), exiting\n", hr);
                needsReconnect_ = true;
                if (shouldExit)
                    *shouldExit = true;
                return false;
            }
            if (hr == DXGI_ERROR_MODE_CHANGE_IN_PROGRESS ||
                hr == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE ||
                hr == DXGI_ERROR_ACCESS_LOST ||
                hr == E_ACCESSDENIED) {
                Sleep(80);
                refreshOutputOnCurrentDevice();
                continue;
            }
            break;
        }
        fprintf(stderr, "DxgiCapture DuplicateOutput hr=0x%08lx\n", hr);
        ++consecutiveDupFail_;
        if (consecutiveDupFail_ >= 3) {
            fprintf(stderr, "DxgiCapture persistent DuplicateOutput failure (%d), requesting clean reconnect\n",
                    consecutiveDupFail_);
            needsReconnect_ = true;
            if (shouldExit)
                *shouldExit = true;
        }
        return false;
    }

    static std::vector<BYTE> cursorHandleToQvc1(HCURSOR hCur) {
        ICONINFO ii{};
        if (!hCur || !GetIconInfo(hCur, &ii))
            return {};
        BITMAP bm{};
        HBITMAP bmp = ii.hbmColor ? ii.hbmColor : ii.hbmMask;
        GetObject(bmp, sizeof(bm), &bm);
        int cw = std::clamp(int(bm.bmWidth), 1, 64);
        int ch = std::clamp(int(ii.hbmColor ? bm.bmHeight : bm.bmHeight / 2), 1, 64);
        int w2 = cw * 2, h2 = ch * 2;
        BITMAPINFO bi{};
        bi.bmiHeader.biSize = sizeof(bi.bmiHeader);
        bi.bmiHeader.biWidth = w2;
        bi.bmiHeader.biHeight = -h2;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        void *bits = nullptr;
        HDC memDc = CreateCompatibleDC(nullptr);
        HBITMAP dib = CreateDIBSection(memDc, &bi, DIB_RGB_COLORS, &bits, nullptr, 0);
        std::vector<BYTE> qvc1;
        if (dib && bits) {
            HGDIOBJ old = SelectObject(memDc, dib);
            std::memset(bits, 0, size_t(w2) * h2 * 4);
            DrawIconEx(memDc, 0, 0, hCur, w2, h2, 0, nullptr, DI_NORMAL);
            SelectObject(memDc, old);
            qvc1.resize(8 + size_t(w2) * h2 * 4);
            qvc1[0] = 'Q'; qvc1[1] = 'V'; qvc1[2] = 'C'; qvc1[3] = '1';
            qvc1[4] = BYTE(cw);
            qvc1[5] = BYTE(ch);
            qvc1[6] = BYTE(std::min<int>(cw - 1, int(ii.xHotspot / 2)));
            qvc1[7] = BYTE(std::min<int>(ch - 1, int(ii.yHotspot / 2)));
            auto *px = static_cast<BYTE *>(bits);
            for (size_t i = 0; i < size_t(w2) * h2; ++i) {
                BYTE a = px[4 * i + 3];
                if (a && a < 255) {
                    px[4 * i + 0] = BYTE((px[4 * i + 0] * a + 127) / 255);
                    px[4 * i + 1] = BYTE((px[4 * i + 1] * a + 127) / 255);
                    px[4 * i + 2] = BYTE((px[4 * i + 2] * a + 127) / 255);
                }
            }
            std::memcpy(qvc1.data() + 8, px, size_t(w2) * h2 * 4);
        }
        if (dib) DeleteObject(dib);
        if (memDc) DeleteDC(memDc);
        if (ii.hbmColor) DeleteObject(ii.hbmColor);
        if (ii.hbmMask) DeleteObject(ii.hbmMask);
        return qvc1;
    }

    static std::vector<BYTE> buildDefaultArrowQvc1() {
        return cursorHandleToQvc1(LoadCursor(nullptr, IDC_ARROW));
    }

    static std::vector<BYTE> pointerToQvc1(const DXGI_OUTDUPL_POINTER_SHAPE_INFO &info, const BYTE *src) {
        if (!src || !info.Width || !info.Height)
            return {};
        int sw = int(info.Width);
        int sh = int(info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME ? info.Height / 2 : info.Height);
        if (sw <= 0 || sh <= 0)
            return {};
        // Clamp logical size to 1..96 so MacCursor accepts it.
        int cw = std::clamp(sw, 1, 96);
        int ch = std::clamp(sh, 1, 96);
        int hx = std::clamp(int(info.HotSpot.x) * cw / sw, 0, cw - 1);
        int hy = std::clamp(int(info.HotSpot.y) * ch / sh, 0, ch - 1);
        int w2 = cw * 2, h2 = ch * 2;

        std::vector<BYTE> qvc1(8 + size_t(w2) * h2 * 4, 0);
        qvc1[0] = 'Q'; qvc1[1] = 'V'; qvc1[2] = 'C'; qvc1[3] = '1';
        qvc1[4] = BYTE(cw);
        qvc1[5] = BYTE(ch);
        qvc1[6] = BYTE(hx);
        qvc1[7] = BYTE(hy);
        BYTE *dst = qvc1.data() + 8;
        std::vector<uint8_t> xorMask(size_t(w2) * h2, 0);
        bool hasXor = false;

        auto samplePixel = [&](int x, int y, BYTE &b, BYTE &g, BYTE &r, BYTE &a, bool &isXor) {
            isXor = false;
            int sx = std::clamp(x * sw / w2, 0, sw - 1);
            int sy = std::clamp(y * sh / h2, 0, sh - 1);
            if (info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME) {
                BYTE andBit = (src[sy * info.Pitch + sx / 8] >> (7 - (sx % 8))) & 1;
                BYTE xorBit = (src[(sy + sh) * info.Pitch + sx / 8] >> (7 - (sx % 8))) & 1;
                if (andBit == 1 && xorBit == 0) {
                    b = g = r = a = 0;
                } else if (andBit == 0 && xorBit == 0) {
                    b = g = r = 0; a = 255;
                } else if (andBit == 0 && xorBit == 1) {
                    b = g = r = a = 255;
                } else {
                    // Inverted pixel (XOR, e.g. IDC_IBEAM): render crisp white with a thin dark outline.
                    b = g = r = a = 255;
                    isXor = true;
                }
            } else if (info.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR) {
                const BYTE *p = src + size_t(sy) * info.Pitch + size_t(sx) * 4;
                if (p[3] == 0x00) {
                    b = p[0]; g = p[1]; r = p[2]; a = 255;
                } else if (p[0] == 0 && p[1] == 0 && p[2] == 0) {
                    b = g = r = a = 0;
                } else {
                    b = g = r = a = 255;
                    isXor = true;
                }
            } else {
                const BYTE *p = src + size_t(sy) * info.Pitch + size_t(sx) * 4;
                b = p[0]; g = p[1]; r = p[2]; a = p[3];
                if (a && a < 255) {
                    b = BYTE((b * a + 127) / 255);
                    g = BYTE((g * a + 127) / 255);
                    r = BYTE((r * a + 127) / 255);
                }
            }
        };

        bool anyAlpha = false;
        for (int y = 0; y < h2; ++y) {
            for (int x = 0; x < w2; ++x) {
                BYTE b = 0, g = 0, r = 0, a = 0;
                bool isXor = false;
                samplePixel(x, y, b, g, r, a, isXor);
                size_t idx = size_t(y) * w2 + x;
                BYTE *o = dst + idx * 4;
                o[0] = b; o[1] = g; o[2] = r; o[3] = a;
                if (isXor) {
                    xorMask[idx] = 1;
                    hasXor = true;
                }
                if (a) anyAlpha = true;
            }
        }
        if (hasXor) {
            for (int y = 0; y < h2; ++y) {
                for (int x = 0; x < w2; ++x) {
                    size_t idx = size_t(y) * w2 + x;
                    BYTE *o = dst + idx * 4;
                    if (o[3] != 0)
                        continue;
                    bool nearXor = false;
                    for (int dy = -1; dy <= 1 && !nearXor; ++dy) {
                        int ny = y + dy;
                        if (ny < 0 || ny >= h2) continue;
                        for (int dx = -1; dx <= 1; ++dx) {
                            int nx = x + dx;
                            if (nx < 0 || nx >= w2) continue;
                            if (xorMask[size_t(ny) * w2 + nx]) {
                                nearXor = true;
                                break;
                            }
                        }
                    }
                    if (nearXor) {
                        o[0] = 24; o[1] = 24; o[2] = 24; o[3] = 255;
                        anyAlpha = true;
                    }
                }
            }
        }
        return anyAlpha ? qvc1 : std::vector<BYTE>{};
    }

public:
    bool init() {
        ProcessIdToSessionId(GetCurrentProcessId(), &processSessionId_);
        DWORD activeSid = WTSGetActiveConsoleSessionId();
        startedOnConsole_ = (processSessionId_ != 0 && activeSid != 0xFFFFFFFFu && activeSid == processSessionId_);
        syncThreadToInputDesktop(captureDesk_, captureDeskName_);
        UINT flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
        for (int outer = 0; outer < 8 && !dup_; ++outer) {
            if (outer > 0)
                Sleep(250);
            ComPtr<IDXGIFactory1> factory;
            HRESULT hr = CreateDXGIFactory1(IID_PPV_ARGS(&factory));
            if (FAILED(hr) || !factory) {
                fprintf(stderr, "DxgiCapture CreateDXGIFactory1 hr=0x%08lx\n", hr);
                continue;
            }
            for (int pass = 0; pass < 2 && !dup_; ++pass) {
                for (UINT ai = 0;; ++ai) {
                    ComPtr<IDXGIAdapter1> ad;
                    if (factory->EnumAdapters1(ai, &ad) == DXGI_ERROR_NOT_FOUND)
                        break;
                    for (UINT oi = 0;; ++oi) {
                        ComPtr<IDXGIOutput> out;
                        if (ad->EnumOutputs(oi, &out) == DXGI_ERROR_NOT_FOUND)
                            break;
                        DXGI_OUTPUT_DESC od{};
                        if (FAILED(out->GetDesc(&od)) || !od.AttachedToDesktop)
                            continue;
                        bool isPrimary = od.DesktopCoordinates.left == 0 && od.DesktopCoordinates.top == 0;
                        if (pass == 0 && !isPrimary)
                            continue;
                        ComPtr<ID3D11Device> dev;
                        ComPtr<ID3D11DeviceContext> ctx;
                        ComPtr<IDXGIOutput1> out1;
                        D3D_FEATURE_LEVEL level{};
                        if (FAILED(D3D11CreateDevice(ad.Get(), D3D_DRIVER_TYPE_UNKNOWN, nullptr, flags, nullptr, 0,
                                                     D3D11_SDK_VERSION, &dev, &level, &ctx)) ||
                            FAILED(out.As(&out1)))
                            continue;
                        ComPtr<IDXGIOutputDuplication> dup;
                        for (int retry = 0; retry < 3; ++retry) {
                            HRESULT dhr = out1->DuplicateOutput(dev.Get(), &dup);
                            if (SUCCEEDED(dhr) && dup)
                                break;
                            dup.Reset();
                            if (dhr == DXGI_ERROR_NOT_CURRENTLY_AVAILABLE || dhr == E_ACCESSDENIED ||
                                dhr == DXGI_ERROR_ACCESS_LOST) {
                                Sleep(80);
                                continue;
                            }
                            break;
                        }
                        if (dup) {
                            device_ = dev;
                            ctx_ = ctx;
                            output1_ = out1;
                            dup_ = dup;
                            originX_ = od.DesktopCoordinates.left;
                            originY_ = od.DesktopCoordinates.top;
                            width_ = UINT(od.DesktopCoordinates.right - od.DesktopCoordinates.left) & ~1u;
                            height_ = UINT(od.DesktopCoordinates.bottom - od.DesktopCoordinates.top) & ~1u;
                            break;
                        }
                    }
                    if (dup_)
                        break;
                }
            }
        }

        if (!dup_) {
            // Fallback to GDI BitBlt + hardware D3D11 device for encoding (e.g., active RDP/Winlogon/virtual adapter).
            useGdi_ = true;
            originX_ = 0;
            originY_ = 0;
            width_ = UINT(std::max(200, GetSystemMetrics(SM_CXSCREEN))) & ~1u;
            height_ = UINT(std::max(200, GetSystemMetrics(SM_CYSCREEN))) & ~1u;
            D3D_FEATURE_LEVEL level{};
            HRESULT hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, flags, nullptr, 0,
                                           D3D11_SDK_VERSION, &device_, &level, &ctx_);
            if (FAILED(hr) || !device_) {
                fprintf(stderr, "DxgiCapture GDI fallback D3D11CreateDevice hr=0x%08lx\n", hr);
                return false;
            }
            if (!ensureGdiSurfaces())
                return false;
            fprintf(stderr, "DxgiCapture using GDI fallback %ux%u\n", width_, height_);
        }

        ComPtr<ID3D11Multithread> mt;
        if (SUCCEEDED(ctx_.As(&mt)) && mt)
            mt->SetMultithreadProtected(TRUE);

        if (width_ < 200 || height_ < 200)
            return false;

        D3D11_TEXTURE2D_DESC td{};
        td.Width = width_;
        td.Height = height_;
        td.MipLevels = 1;
        td.ArraySize = 1;
        td.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
        td.SampleDesc.Count = 1;
        td.Usage = D3D11_USAGE_DEFAULT;
        td.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        HRESULT hr = device_->CreateTexture2D(&td, nullptr, &frameTex_);
        if (FAILED(hr)) {
            fprintf(stderr, "DxgiCapture CreateTexture2D hr=0x%08lx\n", hr);
            return false;
        }
        return true;
    }

    ID3D11Device *device() const { return device_.Get(); }
    ID3D11DeviceContext *context() const { return ctx_.Get(); }
    ID3D11Texture2D *frameTexture() const { return frameTex_.Get(); }
    UINT width() const { return width_; }
    UINT height() const { return height_; }
    int originX() const { return originX_; }
    int originY() const { return originY_; }
    bool isGdi() const { return useGdi_; }
    void setOnTopologyLost(std::function<bool()> cb) { onTopologyLost_ = std::move(cb); }
    void requestReconnect() { needsReconnect_ = true; }
    bool needsReconnect() const { return needsReconnect_; }

    std::vector<BYTE> initialCursor() {
        if (lastQvc1_.empty())
            lastQvc1_ = buildDefaultArrowQvc1();
        return lastQvc1_;
    }

    bool isLockScreenDesktop() const {
        return _wcsicmp(captureDeskName_.c_str(), L"Winlogon") == 0;
    }

    bool acquire(UINT timeoutMs, bool &hasNewFrame, std::vector<BYTE> &outCursorQvc1) {
        hasNewFrame = false;
        outCursorQvc1.clear();
        ULONGLONG tickMs = GetTickCount64();
        if (tickMs - lastDeskCheckMs_ >= 250) {
            lastDeskCheckMs_ = tickMs;
            if (startedOnConsole_) {
                DWORD activeSid = WTSGetActiveConsoleSessionId();
                if (activeSid != 0xFFFFFFFFu && activeSid != processSessionId_) {
                    fprintf(stderr, "DxgiCapture console session switched %lu -> %lu, exiting\n",
                            processSessionId_, activeSid);
                    needsReconnect_ = true;
                    return false;
                }
            }
            if (syncThreadToInputDesktop(captureDesk_, captureDeskName_)) {
                releaseGdiDc();
                if (!useGdi_) {
                    if (onTopologyLost_) {
                        onTopologyLost_();
                        if (needsReconnect_)
                            return false;
                    }
                    bool shouldExit = false;
                    if (recreateDuplication(&shouldExit)) {
                        tempGdiFallback_ = false;
                    } else if (shouldExit) {
                        return false;
                    } else {
                        tempGdiFallback_ = true;
                    }
                }
            }
        }
        if (useGdi_) {
            captureGdiIntoFrameTex(hasNewFrame, outCursorQvc1);
            return true;
        }
        if (tempGdiFallback_) {
            if (tickMs - lastDxgiRetryMs_ >= 1000) {
                lastDxgiRetryMs_ = tickMs;
                bool shouldExit = false;
                if (recreateDuplication(&shouldExit)) {
                    tempGdiFallback_ = false;
                    releaseGdiDc();
                } else if (shouldExit) {
                    return false;
                }
            }
            if (tempGdiFallback_) {
                if (!captureGdiIntoFrameTex(hasNewFrame, outCursorQvc1)) {
                    needsReconnect_ = true;
                    return false;
                }
                Sleep(16);
                return true;
            }
        }
        if (!dup_) {
            bool shouldExit = false;
            if (!recreateDuplication(&shouldExit)) {
                if (shouldExit)
                    return false;
                tempGdiFallback_ = true;
                if (!captureGdiIntoFrameTex(hasNewFrame, outCursorQvc1)) {
                    needsReconnect_ = true;
                    return false;
                }
                Sleep(16);
                return true;
            }
        }
        DXGI_OUTDUPL_FRAME_INFO info{};
        ComPtr<IDXGIResource> res;
        HRESULT hr = dup_->AcquireNextFrame(timeoutMs, &info, &res);
        if (hr == DXGI_ERROR_WAIT_TIMEOUT)
            return true;
        if (hr == DXGI_ERROR_ACCESS_LOST || hr == E_ACCESSDENIED) {
            syncThreadToInputDesktop(captureDesk_, captureDeskName_);
            releaseGdiDc();
            bool shouldExit = false;
            if (!recreateDuplication(&shouldExit)) {
                if (shouldExit)
                    return false;
                tempGdiFallback_ = true;
                captureGdiIntoFrameTex(hasNewFrame, outCursorQvc1);
            }
            return true;
        }
        if (FAILED(hr))
            return false;

        if (info.PointerShapeBufferSize > 0) {
            cursorBuf_.resize(info.PointerShapeBufferSize);
            UINT req = 0;
            DXGI_OUTDUPL_POINTER_SHAPE_INFO pinfo{};
            if (SUCCEEDED(dup_->GetFramePointerShape(UINT(cursorBuf_.size()), cursorBuf_.data(), &req, &pinfo))) {
                auto next = pointerToQvc1(pinfo, cursorBuf_.data());
                if (!next.empty() && next != lastQvc1_) {
                    lastQvc1_ = next;
                    outCursorQvc1 = std::move(next);
                }
            }
        }

        if (info.LastPresentTime.QuadPart != 0 || info.AccumulatedFrames > 0) {
            ComPtr<ID3D11Texture2D> srcTex;
            if (res && SUCCEEDED(res.As(&srcTex)) && srcTex) {
                D3D11_BOX box{0, 0, 0, width_, height_, 1};
                ctx_->CopySubresourceRegion(frameTex_.Get(), 0, 0, 0, 0, srcTex.Get(), 0, &box);
                hasNewFrame = true;
            }
        }
        dup_->ReleaseFrame();
        return true;
    }

    ~DxgiCapture() {
        if (dib_) DeleteObject(dib_);
        if (memDc_) DeleteDC(memDc_);
        if (screenDc_) ReleaseDC(nullptr, screenDc_);
        if (captureDesk_) CloseDesktop(captureDesk_);
    }
};

} // namespace quickview_host
