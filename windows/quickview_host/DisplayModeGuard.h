#pragma once
#include <windows.h>
#include <algorithm>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>

namespace quickview_host {

class DisplayModeGuard {
private:
    bool hasOriginalDm_ = false;
    DEVMODEW originalDm_{};
    bool hasOriginalDpi_ = false;
    int originalDpiPct_ = 0;
    wchar_t deviceName_[32]{};
    bool switched_ = false;

public:
    static int pickBestRefreshIndex(const std::vector<DEVMODEW> &modes, UINT targetW, UINT targetH,
                                    DWORD curBpp, DWORD curHz) {
        DWORD capHz = std::max<DWORD>(curHz, 60);
        int bestIdx = -1;
        for (size_t i = 0; i < modes.size(); ++i) {
            const auto &m = modes[i];
            if (m.dmPelsWidth != targetW || m.dmPelsHeight != targetH || m.dmBitsPerPel != curBpp)
                continue;
            if (bestIdx < 0) {
                bestIdx = int(i);
                continue;
            }
            const auto &b = modes[size_t(bestIdx)];
            bool m60 = m.dmDisplayFrequency >= 60, b60 = b.dmDisplayFrequency >= 60;
            if (m60 != b60) {
                if (m60) bestIdx = int(i);
                continue;
            }
            DWORD mc = m.dmDisplayFrequency <= capHz ? m.dmDisplayFrequency : 0;
            DWORD bc = b.dmDisplayFrequency <= capHz ? b.dmDisplayFrequency : 0;
            if (mc != bc) {
                if (mc > bc) bestIdx = int(i);
                continue;
            }
            if (m.dmDisplayFrequency > b.dmDisplayFrequency)
                bestIdx = int(i);
        }
        return bestIdx;
    }

    static int pickNearestModeIndex(const std::vector<DEVMODEW> &modes, UINT targetW, UINT targetH,
                                    DWORD curBpp, DWORD curHz) {
        if (targetW == 0 || targetH == 0)
            return -1;
        DWORD capHz = std::max<DWORD>(curHz, 60);
        double targetAspect = double(targetW) / double(targetH);
        bool anyWithin = false;
        for (const auto &m : modes) {
            if (m.dmBitsPerPel == curBpp && m.dmPelsWidth <= targetW && m.dmPelsHeight <= targetH &&
                m.dmPelsWidth >= 800 && m.dmPelsHeight >= 600) {
                anyWithin = true;
                break;
            }
        }
        int bestIdx = -1;
        double bestScore = 1e18;
        DWORD bestHz = 0;
        for (size_t i = 0; i < modes.size(); ++i) {
            const auto &m = modes[i];
            if (m.dmBitsPerPel != curBpp || m.dmPelsWidth < 800 || m.dmPelsHeight < 600)
                continue;
            if (anyWithin && (m.dmPelsWidth > targetW || m.dmPelsHeight > targetH))
                continue;
            double aspect = double(m.dmPelsWidth) / double(m.dmPelsHeight);
            double dw = std::abs(double(m.dmPelsWidth) - double(targetW)) / double(targetW);
            double dh = std::abs(double(m.dmPelsHeight) - double(targetH)) / double(targetH);
            double da = std::abs(aspect - targetAspect) / targetAspect;
            double score = dw + dh + da * 1.5;
            bool m60 = m.dmDisplayFrequency >= 60;
            DWORD mc = m.dmDisplayFrequency <= capHz ? m.dmDisplayFrequency : 0;
            if (bestIdx < 0 || score + 1e-6 < bestScore ||
                (std::abs(score - bestScore) <= 1e-6 &&
                 ((m60 && bestHz < 60) || (m60 == (bestHz >= 60) && mc > bestHz)))) {
                bestIdx = int(i);
                bestScore = score;
                bestHz = m.dmDisplayFrequency;
            }
        }
        return bestIdx;
    }

    static int dpiRelToPct(int minRel, int rel) {
        static constexpr int kLadder[12] = {100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500};
        int idx = rel - minRel;
        if (idx < 0 || idx >= 12)
            return 0;
        return kLadder[idx];
    }

    static int computeTargetDpiRel(int minRel, int maxRel, int targetPct) {
        static constexpr int kLadder[12] = {100, 125, 150, 175, 200, 225, 250, 300, 350, 400, 450, 500};
        int bestIdx = 0;
        int bestDiff = 1000000;
        for (int i = 0; i < 12; ++i) {
            int diff = std::abs(kLadder[i] - targetPct);
            if (diff < bestDiff) {
                bestDiff = diff;
                bestIdx = i;
            }
        }
        return std::clamp(bestIdx + minRel, minRel, maxRel);
    }

    struct DpiSource {
        LUID adapterId{};
        UINT32 sourceId = 0;
    };

    static bool findSourceForDevice(const wchar_t *gdiDevice, DpiSource &out) {
        UINT32 np = 0, nm = 0;
        if (GetDisplayConfigBufferSizes(QDC_ONLY_ACTIVE_PATHS, &np, &nm) != ERROR_SUCCESS || np == 0)
            return false;
        std::vector<DISPLAYCONFIG_PATH_INFO> paths(np);
        std::vector<DISPLAYCONFIG_MODE_INFO> modes(std::max<UINT32>(nm, 1));
        if (QueryDisplayConfig(QDC_ONLY_ACTIVE_PATHS, &np, paths.data(), &nm, modes.data(), nullptr) != ERROR_SUCCESS)
            return false;
        for (UINT32 i = 0; i < np; ++i) {
            DISPLAYCONFIG_SOURCE_DEVICE_NAME nameReq{};
            nameReq.header.type = DISPLAYCONFIG_DEVICE_INFO_GET_SOURCE_NAME;
            nameReq.header.size = sizeof(nameReq);
            nameReq.header.adapterId = paths[i].sourceInfo.adapterId;
            nameReq.header.id = paths[i].sourceInfo.id;
            if (DisplayConfigGetDeviceInfo(&nameReq.header) == ERROR_SUCCESS &&
                wcscmp(nameReq.viewGdiDeviceName, gdiDevice) == 0) {
                out.adapterId = paths[i].sourceInfo.adapterId;
                out.sourceId = paths[i].sourceInfo.id;
                return true;
            }
        }
        return false;
    }

    struct DpiScaleGetPacket {
        DISPLAYCONFIG_DEVICE_INFO_HEADER header{};
        int32_t minScaleRel = 0;
        int32_t curScaleRel = 0;
        int32_t maxScaleRel = 0;
    };

    struct DpiScaleSetPacket {
        DISPLAYCONFIG_DEVICE_INFO_HEADER header{};
        int32_t scaleRel = 0;
    };

public:
    static int queryDpiPct(const wchar_t *gdiDevice) {
        DpiSource src{};
        if (!findSourceForDevice(gdiDevice, src))
            return 0;
        DpiScaleGetPacket req{};
        req.header.type = static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-3);
        req.header.size = sizeof(req);
        req.header.adapterId = src.adapterId;
        req.header.id = src.sourceId;
        if (DisplayConfigGetDeviceInfo(&req.header) != ERROR_SUCCESS)
            return 0;
        return dpiRelToPct(req.minScaleRel, req.curScaleRel);
    }

    static bool setDpiPct(const wchar_t *gdiDevice, int targetPct) {
        DpiSource src{};
        if (!findSourceForDevice(gdiDevice, src))
            return false;
        DpiScaleGetPacket getReq{};
        getReq.header.type = static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-3);
        getReq.header.size = sizeof(getReq);
        getReq.header.adapterId = src.adapterId;
        getReq.header.id = src.sourceId;
        if (DisplayConfigGetDeviceInfo(&getReq.header) != ERROR_SUCCESS)
            return false;
        int targetRel = computeTargetDpiRel(getReq.minScaleRel, getReq.maxScaleRel, targetPct);
        if (targetRel == getReq.curScaleRel)
            return false;
        DpiScaleSetPacket setReq{};
        setReq.header.type = static_cast<DISPLAYCONFIG_DEVICE_INFO_TYPE>(-4);
        setReq.header.size = sizeof(setReq);
        setReq.header.adapterId = src.adapterId;
        setReq.header.id = src.sourceId;
        setReq.scaleRel = targetRel;
        return DisplayConfigSetDeviceInfo(&setReq.header) == ERROR_SUCCESS;
    }

public:
    DisplayModeGuard(UINT reqW, UINT reqH, int reqDpiPct) {
        if (reqW < 640 || reqW > 7680 || reqH < 480 || reqH > 4320)
            return;
        HMONITOR hmon = MonitorFromPoint(POINT{0, 0}, MONITOR_DEFAULTTOPRIMARY);
        if (!hmon)
            return;
        MONITORINFOEXW mi{};
        mi.cbSize = sizeof(mi);
        if (!GetMonitorInfoW(hmon, &mi))
            return;
        wcsncpy_s(deviceName_, mi.szDevice, _TRUNCATE);

        DEVMODEW cur{};
        cur.dmSize = sizeof(cur);
        if (!EnumDisplaySettingsW(deviceName_, ENUM_CURRENT_SETTINGS, &cur))
            return;

        int initialDpi = queryDpiPct(deviceName_);
        UINT effW = cur.dmPelsWidth;
        UINT effH = cur.dmPelsHeight;

        if (effW != reqW || effH != reqH) {
            std::vector<DEVMODEW> modes;
            for (DWORD i = 0;; ++i) {
                DEVMODEW cand{};
                cand.dmSize = sizeof(cand);
                if (!EnumDisplaySettingsW(deviceName_, i, &cand))
                    break;
                if (cand.dmDisplayOrientation == cur.dmDisplayOrientation)
                    modes.push_back(cand);
            }
            int idx = pickBestRefreshIndex(modes, reqW, reqH, cur.dmBitsPerPel, cur.dmDisplayFrequency);
            if (idx >= 0) {
                DEVMODEW target = modes[size_t(idx)];
                target.dmSize = sizeof(target);
                target.dmDriverExtra = 0;
                target.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
                if (ChangeDisplaySettingsExW(deviceName_, &target, nullptr, CDS_TEST, nullptr) == DISP_CHANGE_SUCCESSFUL &&
                    ChangeDisplaySettingsExW(deviceName_, &target, nullptr, 0, nullptr) == DISP_CHANGE_SUCCESSFUL) {
                    originalDm_ = cur;
                    hasOriginalDm_ = true;
                    switched_ = true;
                    effW = reqW;
                    effH = reqH;
                }
            }
        }

        if (effW == reqW && effH == reqH && reqDpiPct >= 100 && reqDpiPct <= 500) {
            if (setDpiPct(deviceName_, reqDpiPct)) {
                if (initialDpi >= 100) {
                    originalDpiPct_ = initialDpi;
                    hasOriginalDpi_ = true;
                }
                switched_ = true;
            }
        }
    }

    bool didSwitch() const { return switched_; }

    ~DisplayModeGuard() {
        if (hasOriginalDm_) {
            originalDm_.dmSize = sizeof(originalDm_);
            originalDm_.dmDriverExtra = 0;
            originalDm_.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_BITSPERPEL | DM_DISPLAYFREQUENCY;
            if (ChangeDisplaySettingsExW(deviceName_, &originalDm_, nullptr, 0, nullptr) != DISP_CHANGE_SUCCESSFUL) {
                ChangeDisplaySettingsExW(deviceName_, nullptr, nullptr, 0, nullptr);
            }
        }
        if (hasOriginalDpi_ && originalDpiPct_ >= 100) {
            setDpiPct(deviceName_, originalDpiPct_);
        }
    }
};

} // namespace quickview_host
