#pragma once
#include <windows.h>
#include <audioclient.h>
#include <mmdeviceapi.h>
#include <wrl/client.h>
#include <algorithm>
#include <atomic>
#include <cmath>
#include <cstdint>
#include <functional>
#include <thread>
#include <vector>

namespace quickview_host {

using Microsoft::WRL::ComPtr;

class LoopbackAudio {
    std::atomic<bool> running_{false};
    std::atomic<bool> muted_{false};
    std::thread worker_;

    static int16_t floatToI16(float v) {
        float s = v * 32767.0f;
        if (s > 32767.0f) s = 32767.0f;
        if (s < -32768.0f) s = -32768.0f;
        return int16_t(std::lrintf(s));
    }

public:
    void setMuted(bool m) { muted_.store(m, std::memory_order_relaxed); }

    void start(std::function<bool(const void *bytes, size_t len)> sendPacket) {
        running_.store(true, std::memory_order_relaxed);
        worker_ = std::thread([this, sendPacket = std::move(sendPacket)]() {
            CoInitializeEx(nullptr, COINIT_MULTITHREADED);
            ComPtr<IMMDeviceEnumerator> enumerator;
            ComPtr<IMMDevice> device;
            ComPtr<IAudioClient> client;
            ComPtr<IAudioCaptureClient> capture;

            if (FAILED(CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL,
                                        IID_PPV_ARGS(&enumerator))) ||
                FAILED(enumerator->GetDefaultAudioEndpoint(eRender, eConsole, &device)) ||
                FAILED(device->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr,
                                        reinterpret_cast<void **>(client.GetAddressOf())))) {
                CoUninitialize();
                return;
            }

            WAVEFORMATEXTENSIBLE fmt{};
            fmt.Format.wFormatTag = WAVE_FORMAT_EXTENSIBLE;
            fmt.Format.nChannels = 2;
            fmt.Format.nSamplesPerSec = 48000;
            fmt.Format.wBitsPerSample = 32;
            fmt.Format.nBlockAlign = 8;
            fmt.Format.nAvgBytesPerSec = 48000 * 8;
            fmt.Format.cbSize = sizeof(WAVEFORMATEXTENSIBLE) - sizeof(WAVEFORMATEX);
            fmt.Samples.wValidBitsPerSample = 32;
            fmt.dwChannelMask = SPEAKER_FRONT_LEFT | SPEAKER_FRONT_RIGHT;
            fmt.SubFormat = KSDATAFORMAT_SUBTYPE_IEEE_FLOAT;

            DWORD flags = AUDCLNT_STREAMFLAGS_LOOPBACK | AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM |
                          AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
            if (FAILED(client->Initialize(AUDCLNT_SHAREMODE_SHARED, flags, 40 * 10000, 0, &fmt.Format, nullptr)) ||
                FAILED(client->GetService(IID_PPV_ARGS(&capture))) ||
                FAILED(client->Start())) {
                CoUninitialize();
                return;
            }

            int silentRuns = 0;
            std::vector<BYTE> pkt;
            while (running_.load(std::memory_order_relaxed)) {
                UINT32 packetFrames = 0;
                if (FAILED(capture->GetNextPacketSize(&packetFrames)))
                    break;
                if (!packetFrames) {
                    Sleep(10);
                    continue;
                }
                while (packetFrames && running_.load(std::memory_order_relaxed)) {
                    BYTE *data = nullptr;
                    UINT32 frames = 0;
                    DWORD bufFlags = 0;
                    if (FAILED(capture->GetBuffer(&data, &frames, &bufFlags, nullptr, nullptr)))
                        break;

                    if (!muted_.load(std::memory_order_relaxed) && frames > 0 && frames <= 4800) {
                        bool isSilent = (bufFlags & AUDCLNT_BUFFERFLAGS_SILENT) != 0;
                        float peak = 0.0f;
                        const auto *fsrc = reinterpret_cast<const float *>(data);
                        if (!isSilent) {
                            for (UINT32 i = 0; i < frames * 2; ++i) {
                                float a = std::fabs(fsrc[i]);
                                if (a > peak) peak = a;
                            }
                            if (peak < 0.0005f)
                                isSilent = true;
                        }
                        if (isSilent) {
                            silentRuns++;
                        } else {
                            silentRuns = 0;
                        }
                        if (silentRuns <= 12) {
                            size_t payloadBytes = size_t(frames) * 2 * sizeof(int16_t);
                            pkt.resize(16 + payloadBytes);
                            uint32_t header[4] = {htonl(0x80000000u | uint32_t(payloadBytes)), htonl(1), 0, 0};
                            std::memcpy(pkt.data(), header, 16);
                            auto *out = reinterpret_cast<int16_t *>(pkt.data() + 16);
                            if (bufFlags & AUDCLNT_BUFFERFLAGS_SILENT) {
                                std::memset(out, 0, payloadBytes);
                            } else {
                                for (UINT32 i = 0; i < frames * 2; ++i)
                                    out[i] = floatToI16(fsrc[i]);
                            }
                            if (!sendPacket(pkt.data(), pkt.size())) {
                                capture->ReleaseBuffer(frames);
                                running_.store(false, std::memory_order_relaxed);
                                break;
                            }
                        }
                    }
                    capture->ReleaseBuffer(frames);
                    if (FAILED(capture->GetNextPacketSize(&packetFrames)))
                        break;
                }
            }
            client->Stop();
            capture.Reset();
            client.Reset();
            device.Reset();
            enumerator.Reset();
            CoUninitialize();
        });
    }

    void stop() {
        running_.store(false, std::memory_order_relaxed);
        if (worker_.joinable())
            worker_.join();
    }

    ~LoopbackAudio() { stop(); }
};

} // namespace quickview_host
