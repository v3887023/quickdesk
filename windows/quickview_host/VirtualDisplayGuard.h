#pragma once
#include <windows.h>
#include <setupapi.h>
#include <cfgmgr32.h>
#include <dxgi1_2.h>
#include <wrl/client.h>
#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <cwctype>
#include <string>
#include <thread>
#include <vector>
#include "DesktopSwitch.h"
#include "DisplayModeGuard.h"

#ifndef SDC_VIRTUAL_MODE_AWARE
#define SDC_VIRTUAL_MODE_AWARE 0x00008000u
#endif

namespace quickview_host {

class VirtualDisplayGuard {
    static constexpr GUID kVddAdapterGuid = {
        0x00b41627, 0x04c4, 0x429e, {0xa2, 0x6e, 0x02, 0x65, 0xcf, 0x50, 0xc8, 0xfa}};
    static constexpr DWORD kVddIoctlAdd = 0x0022e004;
    static constexpr DWORD kVddIoctlRemove = 0x0022a008;
    static constexpr DWORD kVddIoctlUpdate = 0x0022a00c;
    static constexpr DWORD kVddIoctlSetRenderAdapter = 0x0022a014;

    HANDLE vdd_ = INVALID_HANDLE_VALUE;
    int displayIdx_ = -1;
    std::atomic<bool> heartbeatRunning_{false};
    HANDLE heartbeatStopEvent_ = nullptr;
    std::thread heartbeatThread_;
    bool active_ = false;
    bool physicalDisconnected_ = false;
    bool skipPhysicalRestore_ = false;
    int missingTargetCount_ = 0;
    UINT reqW_ = 0;
    UINT reqH_ = 0;
    int reqDpiPct_ = 0;
    bool forceVirtualOnly_ = false;
    std::vector<DISPLAYCONFIG_PATH_INFO> origPaths_;
    std::vector<DISPLAYCONFIG_MODE_INFO> origModes_;
    HDESK ccdDesk_ = nullptr;
    std::wstring ccdDeskName_;

    void syncDesktop() { syncThreadToInputDesktop(ccdDesk_, ccdDeskName_); }

    static DWORD vddIoControl(HANDLE vdd, DWORD code, const void *data, size_t size) {
        if (vdd == nullptr || vdd == INVALID_HANDLE_VALUE)
            return DWORD(-1);
        BYTE inBuf[32]{};
        if (data && size > 0)
            std::memcpy(inBuf, data, std::min(size, sizeof(inBuf)));
        OVERLAPPED ov{};
        ov.hEvent = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        if (!ov.hEvent)
            return DWORD(-1);
        DWORD outBuf = 0;
        DWORD bytesTransferred = 0;
        BOOL ok = DeviceIoControl(vdd, code, inBuf, sizeof(inBuf), &outBuf, sizeof(outBuf), nullptr, &ov);
        if (!ok && GetLastError() != ERROR_IO_PENDING) {
            CloseHandle(ov.hEvent);
            return DWORD(-1);
        }
        if (!GetOverlappedResultEx(vdd, &ov, &bytesTransferred, 5000, FALSE)) {
            CloseHandle(ov.hEvent);
            return DWORD(-1);
        }
        CloseHandle(ov.hEvent);
        return outBuf;
    }

    static void vddUpdate(HANDLE vdd) { vddIoControl(vdd, kVddIoctlUpdate, nullptr, 0); }

    static int vddAddDisplay(HANDLE vdd) {
        DWORD res = vddIoControl(vdd, kVddIoctlAdd, nullptr, 0);
        vddUpdate(vdd);
        return (res == DWORD(-1)) ? -1 : int(res);
    }

    static void vddRemoveDisplay(HANDLE vdd, int index) {
        UINT16 indexData = UINT16(((index & 0xFF) << 8) | ((index >> 8) & 0xFF));
        vddIoControl(vdd, kVddIoctlRemove, &indexData, sizeof(indexData));
        vddUpdate(vdd);
    }

    static bool containsInsensitive(const wchar_t *haystack, const wchar_t *needle) {
        if (!haystack || !needle || !*needle)
            return false;
        std::wstring h(haystack);
        std::wstring n(needle);
        for (auto &c : h) c = wchar_t(std::towlower(c));
        for (auto &c : n) c = wchar_t(std::towlower(c));
        return h.find(n) != std::wstring::npos;
    }

    static void vddSetRenderAdapter(HANDLE vdd) {
        Microsoft::WRL::ComPtr<IDXGIFactory1> factory;
        if (FAILED(CreateDXGIFactory1(IID_PPV_ARGS(&factory))) || !factory)
            return;
        LUID bestLuid{};
        SIZE_T bestVram = 0;
        bool found = false;
        for (UINT i = 0;; ++i) {
            Microsoft::WRL::ComPtr<IDXGIAdapter1> ad;
            if (factory->EnumAdapters1(i, &ad) == DXGI_ERROR_NOT_FOUND)
                break;
            DXGI_ADAPTER_DESC1 desc{};
            if (FAILED(ad->GetDesc1(&desc)))
                continue;
            if (desc.Flags & DXGI_ADAPTER_FLAG_SOFTWARE)
                continue;
            if (containsInsensitive(desc.Description, L"Parsec") ||
                containsInsensitive(desc.Description, L"GameViewer") ||
                containsInsensitive(desc.Description, L"MuMu") ||
                containsInsensitive(desc.Description, L"USB Mobile") ||
                containsInsensitive(desc.Description, L"Virtual") ||
                containsInsensitive(desc.Description, L"Microsoft Basic Render"))
                continue;
            if (!found || desc.DedicatedVideoMemory > bestVram) {
                bestLuid = desc.AdapterLuid;
                bestVram = desc.DedicatedVideoMemory;
                found = true;
            }
        }
        if (found) {
            for (UINT i = 0;; ++i) {
                Microsoft::WRL::ComPtr<IDXGIAdapter1> ad;
                if (factory->EnumAdapters1(i, &ad) == DXGI_ERROR_NOT_FOUND)
                    break;
                DXGI_ADAPTER_DESC1 desc{};
                if (SUCCEEDED(ad->GetDesc1(&desc)) &&
                    desc.AdapterLuid.LowPart == bestLuid.LowPart &&
                    desc.AdapterLuid.HighPart == bestLuid.HighPart) {
                    fprintf(stderr, "VirtualDisplayGuard render adapter: %ls\n", desc.Description);
                    break;
                }
            }
            BYTE buf[9]{};
            std::memcpy(buf + 1, &bestLuid, sizeof(LUID));
            vddIoControl(vdd, kVddIoctlSetRenderAdapter, buf, sizeof(buf));
        }
    }

    static HANDLE openVddHandle() {
        HDEVINFO devInfo = SetupDiGetClassDevsA(&kVddAdapterGuid, nullptr, nullptr,
                                               DIGCF_PRESENT | DIGCF_DEVICEINTERFACE);
        if (devInfo == INVALID_HANDLE_VALUE)
            return INVALID_HANDLE_VALUE;

        HANDLE handle = INVALID_HANDLE_VALUE;
        SP_DEVICE_INTERFACE_DATA devIface{};
        devIface.cbSize = sizeof(devIface);
        for (DWORD i = 0; SetupDiEnumDeviceInterfaces(devInfo, nullptr, &kVddAdapterGuid, i, &devIface); ++i) {
            DWORD detailSize = 0;
            SetupDiGetDeviceInterfaceDetailA(devInfo, &devIface, nullptr, 0, &detailSize, nullptr);
            if (detailSize < sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_A))
                continue;
            auto *detail = static_cast<SP_DEVICE_INTERFACE_DETAIL_DATA_A *>(std::calloc(1, detailSize));
            if (!detail)
                continue;
            detail->cbSize = sizeof(SP_DEVICE_INTERFACE_DETAIL_DATA_A);
            if (SetupDiGetDeviceInterfaceDetailA(devInfo, &devIface, detail, detailSize, &detailSize, nullptr)) {
                handle = CreateFileA(detail->DevicePath, GENERIC_READ | GENERIC_WRITE,
                                     FILE_SHARE_READ | FILE_SHARE_WRITE, nullptr, OPEN_EXISTING,
                                     FILE_ATTRIBUTE_NORMAL | FILE_FLAG_NO_BUFFERING | FILE_FLAG_OVERLAPPED |
                                         FILE_FLAG_WRITE_THROUGH,
                                     nullptr);
                if (handle != nullptr && handle != INVALID_HANDLE_VALUE) {
                    std::free(detail);
                    break;
                }
                handle = INVALID_HANDLE_VALUE;
            }
            std::free(detail);
        }
        SetupDiDestroyDeviceInfoList(devInfo);
        return handle;
    }

    static bool queryActiveConfig(std::vector<DISPLAYCONFIG_PATH_INFO> &paths,
                                  std::vector<DISPLAYCONFIG_MODE_INFO> &modes) {
        paths.clear();
        modes.clear();
        UINT32 np = 0, nm = 0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &np, &nm) != ERROR_SUCCESS || np == 0)
            return false;
        paths.resize(np);
        modes.resize(std::max<UINT32>(nm, 1));
        if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &np, paths.data(), &nm, modes.data(), nullptr) != ERROR_SUCCESS) {
            paths.clear();
            modes.clear();
            return false;
        }
        paths.resize(np);
        modes.resize(nm);
        return !paths.empty();
    }

    static bool primarySupportsMode(UINT reqW, UINT reqH) {
        HMONITOR hmon = MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
        if (!hmon)
            return false;
        MONITORINFOEXW mi{};
        mi.cbSize = sizeof(mi);
        if (!GetMonitorInfoW(hmon, &mi))
            return false;
        DEVMODEW cur{};
        cur.dmSize = sizeof(cur);
        if (!EnumDisplaySettingsW(mi.szDevice, ENUM_CURRENT_SETTINGS, &cur))
            return false;
        for (DWORD i = 0;; ++i) {
            DEVMODEW cand{};
            cand.dmSize = sizeof(cand);
            if (!EnumDisplaySettingsW(mi.szDevice, i, &cand))
                break;
            if (cand.dmPelsWidth == reqW && cand.dmPelsHeight == reqH && cand.dmBitsPerPel == cur.dmBitsPerPel)
                return true;
        }
        return false;
    }

    static bool findVirtualTargetPath(DISPLAYCONFIG_PATH_INFO &outPath) {
        UINT32 np = 0, nm = 0;
        if (GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &np, &nm) != ERROR_SUCCESS || np == 0)
            return false;
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(np);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(std::max<UINT32>(nm, 1));
        if (QueryDisplayConfig(QDC_ALL_PATHS, &np, paths.data(), &nm, modes.data(), nullptr) != ERROR_SUCCESS)
            return false;
        paths.resize(np);
        for (const auto &p : paths) {
            if (!p.targetInfo.targetAvailable)
                continue;
            DISPLAYCONFIG_TARGET_DEVICE_NAME tname{};
            tname.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
            tname.header.size = sizeof(tname);
            tname.header.adapterId = p.targetInfo.adapterId;
            tname.header.id = p.targetInfo.id;
            if (DisplayConfigGetDeviceInfo(&tname.header) != ERROR_SUCCESS)
                continue;
            if (containsInsensitive(tname.monitorFriendlyDeviceName, L"ParsecVDA") ||
                containsInsensitive(tname.monitorDevicePath, L"PSCCDD0")) {
                outPath = p;
                return true;
            }
        }
        return false;
    }

    static bool isVirtualTarget(const DISPLAYCONFIG_PATH_INFO &p) {
        DISPLAYCONFIG_TARGET_DEVICE_NAME tname{};
        tname.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_TARGET_NAME;
        tname.header.size = sizeof(tname);
        tname.header.adapterId = p.targetInfo.adapterId;
        tname.header.id = p.targetInfo.id;
        if (DisplayConfigGetDeviceInfo(&tname.header) != ERROR_SUCCESS)
            return false;
        const wchar_t *fn = tname.monitorFriendlyDeviceName;
        const wchar_t *dp = tname.monitorDevicePath;
        return containsInsensitive(fn, L"Parsec") ||
               containsInsensitive(fn, L"GameViewer") ||
               containsInsensitive(fn, L"MuMu") ||
               containsInsensitive(fn, L"Virtual Display") ||
               containsInsensitive(dp, L"PSCCDD0") ||
               containsInsensitive(dp, L"VDD");
    }

    static bool buildPhysicalRestorePaths(std::vector<DISPLAYCONFIG_PATH_INFO> &outPaths) {
        outPaths.clear();
        UINT32 np = 0, nm = 0;
        if (GetDisplayConfigBufferSizes(QDC_ALL_PATHS, &np, &nm) != ERROR_SUCCESS || np == 0)
            return false;
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(np);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(std::max<UINT32>(nm, 1));
        if (QueryDisplayConfig(QDC_ALL_PATHS, &np, paths.data(), &nm, modes.data(), nullptr) != ERROR_SUCCESS)
            return false;
        paths.resize(np);

        auto sameLuid = [](const LUID &a, const LUID &b) {
            return a.LowPart == b.LowPart && a.HighPart == b.HighPart;
        };
        std::vector<std::pair<LUID, UINT32>> seenTargets;
        std::vector<std::pair<LUID, UINT32>> usedSources;

        for (auto p : paths) {
            if (!p.targetInfo.targetAvailable || isVirtualTarget(p))
                continue;
            bool dupTarget = std::any_of(seenTargets.begin(), seenTargets.end(), [&](const auto &kv) {
                return sameLuid(kv.first, p.targetInfo.adapterId) && kv.second == p.targetInfo.id;
            });
            bool dupSource = std::any_of(usedSources.begin(), usedSources.end(), [&](const auto &kv) {
                return sameLuid(kv.first, p.sourceInfo.adapterId) && kv.second == p.sourceInfo.id;
            });
            if (dupTarget || dupSource)
                continue;
            seenTargets.emplace_back(p.targetInfo.adapterId, p.targetInfo.id);
            usedSources.emplace_back(p.sourceInfo.adapterId, p.sourceInfo.id);
            p.flags = DISPLAYCONFIG_PATH_ACTIVE;
            p.sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            p.targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            p.sourceInfo.statusFlags = 0;
            p.targetInfo.statusFlags = 0;
            outPaths.push_back(p);
        }
        return !outPaths.empty();
    }

    static bool applyPrimaryModeAndDpi(UINT reqW, UINT reqH, int reqDpiPct, UINT &appliedW, UINT &appliedH) {
        HMONITOR hmon = MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
        if (!hmon)
            return false;
        MONITORINFOEXW mi{};
        mi.cbSize = sizeof(mi);
        if (!GetMonitorInfoW(hmon, &mi))
            return false;
        DEVMODEW cur{};
        cur.dmSize = sizeof(cur);
        if (!EnumDisplaySettingsW(mi.szDevice, ENUM_CURRENT_SETTINGS, &cur))
            return false;
        appliedW = cur.dmPelsWidth;
        appliedH = cur.dmPelsHeight;

        if (reqW >= 640 && reqH >= 480 && (cur.dmPelsWidth != reqW || cur.dmPelsHeight != reqH)) {
            std::vector<DEVMODEW> modes;
            for (DWORD i = 0;; ++i) {
                DEVMODEW cand{};
                cand.dmSize = sizeof(cand);
                if (!EnumDisplaySettingsW(mi.szDevice, i, &cand))
                    break;
                if (cand.dmDisplayOrientation == cur.dmDisplayOrientation)
                    modes.push_back(cand);
            }
            int idx = DisplayModeGuard::pickBestRefreshIndex(modes, reqW, reqH, cur.dmBitsPerPel, 60);
            if (idx < 0)
                idx = DisplayModeGuard::pickNearestModeIndex(modes, reqW, reqH, cur.dmBitsPerPel, 60);
            if (idx >= 0) {
                DEVMODEW target = modes[size_t(idx)];
                target.dmSize = sizeof(target);
                target.dmDriverExtra = 0;
                target.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
                if (ChangeDisplaySettingsExW(mi.szDevice, &target, nullptr, CDS_TEST, nullptr) ==
                        DISP_CHANGE_SUCCESSFUL &&
                    ChangeDisplaySettingsExW(mi.szDevice, &target, nullptr, 0, nullptr) ==
                        DISP_CHANGE_SUCCESSFUL) {
                    appliedW = target.dmPelsWidth;
                    appliedH = target.dmPelsHeight;
                }
            }
        }
        if (reqDpiPct >= 100 && reqDpiPct <= 500)
            DisplayModeGuard::setDpiPct(mi.szDevice, reqDpiPct);
        return true;
    }

    void cleanup() {
        syncDesktop();
        heartbeatRunning_.store(false, std::memory_order_relaxed);
        if (heartbeatStopEvent_)
            SetEvent(heartbeatStopEvent_);
        if (heartbeatThread_.joinable())
            heartbeatThread_.join();
        if (heartbeatStopEvent_) {
            CloseHandle(heartbeatStopEvent_);
            heartbeatStopEvent_ = nullptr;
        }
        if (vdd_ != INVALID_HANDLE_VALUE) {
            if (displayIdx_ >= 0)
                vddRemoveDisplay(vdd_, displayIdx_);
            CloseHandle(vdd_);
            vdd_ = INVALID_HANDLE_VALUE;
            displayIdx_ = -1;
        }
        if (physicalDisconnected_ && !skipPhysicalRestore_) {
            DISPLAYCONFIG_PATH_INFO dummyPath{};
            for (int wait = 0; wait < 14; ++wait) {
                if (!findVirtualTargetPath(dummyPath))
                    break;
                Sleep(25);
            }
            syncDesktop();
            auto applyWithRetry = [&](UINT32 np, DISPLAYCONFIG_PATH_INFO *paths,
                                      UINT32 nm, DISPLAYCONFIG_MODE_INFO *modes, UINT32 flags) -> LONG {
                LONG rc = ERROR_SUCCESS;
                for (int attempt = 0; attempt < 3; ++attempt) {
                    rc = SetDisplayConfig(np, paths, nm, modes, flags);
                    if (rc == ERROR_SUCCESS)
                        return rc;
                    if (rc != ERROR_ACCESS_DENIED)
                        break;
                    Sleep(200);
                    syncDesktop();
                }
                return rc;
            };

            LONG rc = ERROR_GEN_FAILURE;
            if (!origPaths_.empty()) {
                rc = applyWithRetry(UINT32(origPaths_.size()), origPaths_.data(),
                                    UINT32(origModes_.size()), origModes_.data(),
                                    SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES);
                fprintf(stderr, "VirtualDisplayGuard restore origPaths(%zu) rc=%ld\n", origPaths_.size(), rc);
            }
            if (rc != ERROR_SUCCESS) {
                std::vector<DISPLAYCONFIG_PATH_INFO> physPaths;
                if (buildPhysicalRestorePaths(physPaths)) {
                    rc = applyWithRetry(UINT32(physPaths.size()), physPaths.data(), 0, nullptr,
                                        SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES);
                    fprintf(stderr, "VirtualDisplayGuard restore physPaths(%zu) rc=%ld\n", physPaths.size(), rc);
                }
            }
            if (rc != ERROR_SUCCESS) {
                rc = applyWithRetry(0, nullptr, 0, nullptr, SDC_APPLY | SDC_TOPOLOGY_EXTEND);
                fprintf(stderr, "VirtualDisplayGuard restore extend rc=%ld\n", rc);
            }
            physicalDisconnected_ = false;
            fprintf(stderr, "VirtualDisplayGuard restored physical displays\n");
        } else if (physicalDisconnected_) {
            physicalDisconnected_ = false;
            fprintf(stderr, "VirtualDisplayGuard skipped physical restore for hot-swap\n");
        }
        active_ = false;
        if (ccdDesk_) {
            CloseDesktop(ccdDesk_);
            ccdDesk_ = nullptr;
        }
    }

    bool applyVirtualOnlyTopology(DISPLAYCONFIG_PATH_INFO vddPath, UINT reqW, UINT reqH) {
        UINT w1 = (reqW >= 640 && reqW <= 7680) ? reqW : 1920;
        UINT h1 = (reqH >= 480 && reqH <= 4320) ? reqH : 1080;

        DISPLAYCONFIG_PATH_INFO p = vddPath;
        p.flags = DISPLAYCONFIG_PATH_ACTIVE;
        p.sourceInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        p.targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
        p.sourceInfo.statusFlags = 0;
        p.targetInfo.statusFlags = 0;

        auto tryExplicitMode = [&](UINT w, UINT h) -> LONG {
            DISPLAYCONFIG_MODE_INFO mode{};
            mode.infoType = DISPLAYCONFIG_MODE_INFO_TYPE_SOURCE;
            mode.id = vddPath.sourceInfo.id;
            mode.adapterId = vddPath.sourceInfo.adapterId;
            mode.sourceMode.width = w;
            mode.sourceMode.height = h;
            mode.sourceMode.pixelFormat = DISPLAYCONFIG_PIXELFORMAT_32BPP;
            mode.sourceMode.position = {0, 0};

            DISPLAYCONFIG_PATH_INFO mp = vddPath;
            mp.flags = DISPLAYCONFIG_PATH_ACTIVE;
            mp.sourceInfo.modeInfoIdx = 0;
            mp.targetInfo.modeInfoIdx = DISPLAYCONFIG_PATH_MODE_IDX_INVALID;
            mp.sourceInfo.statusFlags = 0;
            mp.targetInfo.statusFlags = 0;
            LONG rc = ERROR_SUCCESS;
            for (int attempt = 0; attempt < 3; ++attempt) {
                rc = SetDisplayConfig(1, &mp, 1, &mode,
                                      SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG |
                                          SDC_ALLOW_CHANGES | SDC_VIRTUAL_MODE_AWARE);
                if (rc == ERROR_SUCCESS || rc != ERROR_ACCESS_DENIED)
                    return rc;
                Sleep(100);
                syncDesktop();
            }
            return rc;
        };

        LONG rc1 = ERROR_SUCCESS;
        for (int attempt = 0; attempt < 3; ++attempt) {
            rc1 = SetDisplayConfig(1, &p, 0, nullptr,
                                   SDC_APPLY | SDC_USE_SUPPLIED_DISPLAY_CONFIG | SDC_ALLOW_CHANGES);
            if (rc1 == ERROR_SUCCESS) {
                fprintf(stderr, "VirtualDisplayGuard CCD switched (USE_SUPPLIED no-mode)\n");
                return true;
            }
            if (rc1 != ERROR_ACCESS_DENIED)
                break;
            Sleep(150);
            syncDesktop();
        }
        fprintf(stderr, "VirtualDisplayGuard CCD attempt1 (no-mode) rc=%ld\n", rc1);

        if (reqW >= 640 && reqH >= 480) {
            LONG rcExplicit = tryExplicitMode(w1, h1);
            if (rcExplicit == ERROR_SUCCESS) {
                fprintf(stderr, "VirtualDisplayGuard CCD switched (direct explicit %ux%u)\n", w1, h1);
                return true;
            }
            fprintf(stderr, "VirtualDisplayGuard CCD direct explicit (%ux%u) rc=%ld\n", w1, h1, rcExplicit);
        }

        if (w1 != 1920 || h1 != 1080) {
            LONG rc3 = tryExplicitMode(1920, 1080);
            if (rc3 == ERROR_SUCCESS) {
                fprintf(stderr, "VirtualDisplayGuard CCD switched (explicit 1920x1080)\n");
                return true;
            }
            fprintf(stderr, "VirtualDisplayGuard CCD attempt3 (1920x1080) rc=%ld\n", rc3);
        }

        LONG rc4 = SetDisplayConfig(1, &p, 0, nullptr,
                                    SDC_APPLY | SDC_TOPOLOGY_SUPPLIED |
                                        SDC_ALLOW_PATH_ORDER_CHANGES | SDC_VIRTUAL_MODE_AWARE);
        if (rc4 == ERROR_SUCCESS) {
            fprintf(stderr, "VirtualDisplayGuard CCD switched (SDC_TOPOLOGY_SUPPLIED)\n");
            return true;
        }
        fprintf(stderr, "VirtualDisplayGuard CCD attempt4 rc=%ld\n", rc4);
        return false;
    }

public:
    VirtualDisplayGuard(UINT reqW, UINT reqH, int reqDpiPct, bool forceVirtualOnly)
        : reqW_(reqW), reqH_(reqH), reqDpiPct_(reqDpiPct), forceVirtualOnly_(forceVirtualOnly) {
        syncDesktop();
        fprintf(stderr, "VirtualDisplayGuard desktop=%ls\n", ccdDeskName_.c_str());
        queryActiveConfig(origPaths_, origModes_);
        bool hasRealOrig = std::any_of(origPaths_.begin(), origPaths_.end(),
                                       [](const auto &p) { return !isVirtualTarget(p); });
        if (!hasRealOrig && !origPaths_.empty()) {
            origPaths_.clear();
            origModes_.clear();
        }
        bool headless = origPaths_.empty();
        bool physSupportsReq = (!headless && reqW >= 640 && reqH >= 480) ? primarySupportsMode(reqW, reqH) : true;
        if (!forceVirtualOnly && !headless && (reqW < 640 || reqH < 480 || physSupportsReq))
            return;

        vdd_ = openVddHandle();
        if (vdd_ == INVALID_HANDLE_VALUE) {
            fprintf(stderr, "VirtualDisplayGuard openVddHandle failed err=%lu\n", GetLastError());
            return;
        }

        vddSetRenderAdapter(vdd_);
        displayIdx_ = vddAddDisplay(vdd_);
        fprintf(stderr, "VirtualDisplayGuard vddAddDisplay idx=%d\n", displayIdx_);
        if (displayIdx_ < 0) {
            CloseHandle(vdd_);
            vdd_ = INVALID_HANDLE_VALUE;
            return;
        }

        heartbeatStopEvent_ = CreateEventW(nullptr, TRUE, FALSE, nullptr);
        heartbeatRunning_.store(true, std::memory_order_relaxed);
        heartbeatThread_ = std::thread([this]() {
            while (heartbeatRunning_.load(std::memory_order_relaxed)) {
                vddUpdate(vdd_);
                if (heartbeatStopEvent_) {
                    if (WaitForSingleObject(heartbeatStopEvent_, 80) == WAIT_OBJECT_0)
                        break;
                } else {
                    Sleep(80);
                }
            }
        });

        DISPLAYCONFIG_PATH_INFO vddPath{};
        bool foundPath = false;
        for (int attempt = 0; attempt < 120; ++attempt) {
            if (findVirtualTargetPath(vddPath)) {
                foundPath = true;
                break;
            }
            Sleep(25);
        }
        if (!foundPath) {
            fprintf(stderr, "VirtualDisplayGuard findVirtualTargetPath timed out\n");
            cleanup();
            return;
        }

        if (!applyVirtualOnlyTopology(vddPath, reqW, reqH)) {
            cleanup();
            return;
        }

        physicalDisconnected_ = true;
        Sleep(60);

        UINT appliedW = 0, appliedH = 0;
        for (int attempt = 0; attempt < 12; ++attempt) {
            if (applyPrimaryModeAndDpi(reqW, reqH, reqDpiPct, appliedW, appliedH) &&
                appliedW > 0 && appliedH > 0) {
                break;
            }
            Sleep(30);
        }
        active_ = true;
        fprintf(stderr, "VirtualDisplayGuard enabled idx=%d %ux%u@%d%%\n",
                displayIdx_, appliedW, appliedH, reqDpiPct);
    }

    static bool hasActivePhysicalDisplays() {
        std::vector<DISPLAYCONFIG_PATH_INFO> paths;
        std::vector<DISPLAYCONFIG_MODE_INFO> modes;
        if (!queryActiveConfig(paths, modes))
            return false;
        return std::any_of(paths.begin(), paths.end(), [](const auto &p) { return !isVirtualTarget(p); });
    }

    bool ensureVirtualOnlyActive() {
        if (!active_ || !physicalDisconnected_)
            return false;
        syncDesktop();
        if (!hasActivePhysicalDisplays())
            return false;
        fprintf(stderr, "VirtualDisplayGuard physical displays re-enabled on %ls, re-applying virtual-only\n",
                ccdDeskName_.c_str());
        DISPLAYCONFIG_PATH_INFO vddPath{};
        if (!findVirtualTargetPath(vddPath)) {
            vddUpdate(vdd_);
            Sleep(80);
            if (!findVirtualTargetPath(vddPath)) {
                ++missingTargetCount_;
                if (missingTargetCount_ <= 3) {
                    fprintf(stderr, "VirtualDisplayGuard ensureVirtualOnlyActive: virtual target missing (%d)\n",
                            missingTargetCount_);
                }
                return false;
            }
        }
        missingTargetCount_ = 0;
        if (!applyVirtualOnlyTopology(vddPath, reqW_, reqH_))
            return false;
        Sleep(350);
        UINT appliedW = 0, appliedH = 0;
        for (int attempt = 0; attempt < 3; ++attempt) {
            if (applyPrimaryModeAndDpi(reqW_, reqH_, reqDpiPct_, appliedW, appliedH) &&
                appliedW > 0 && appliedH > 0) {
                break;
            }
            Sleep(120);
        }
        return true;
    }

    bool isActive() const { return active_; }
    bool isPhysicalDisconnected() const { return physicalDisconnected_; }
    bool isTargetLost() const { return missingTargetCount_ >= 3; }
    void skipPhysicalRestoreOnCleanup() { skipPhysicalRestore_ = true; }

    ~VirtualDisplayGuard() { cleanup(); }
};

} // namespace quickview_host
