#pragma once
#include <windows.h>
#include <audioclient.h>
#include <mmdeviceapi.h>
#include <wrl/client.h>
#include <algorithm>
#include <atomic>
#include <cstdint>
#include <cstring>
#include <mutex>
#include <vector>

namespace quickview {

class AudioPlayer {
    std::mutex lock_;
    std::vector<float> scratch_;
    Microsoft::WRL::ComPtr<IMMDeviceEnumerator> enumerator_;
    Microsoft::WRL::ComPtr<IMMDevice> device_;
    Microsoft::WRL::ComPtr<IAudioClient> client_;
    Microsoft::WRL::ComPtr<IAudioRenderClient> render_;
    UINT32 bufferFrames_ = 0;
    bool initialized_ = false;
    bool failed_ = false;
    bool started_ = false;
    std::atomic<bool> muted_{false};

    bool ensureInit() {
        if (initialized_)
            return true;
        if (failed_)
            return false;
        HRESULT hr = CoCreateInstance(__uuidof(MMDeviceEnumerator), nullptr, CLSCTX_ALL,
                                      IID_PPV_ARGS(&enumerator_));
        if (FAILED(hr) || !enumerator_) {
            failed_ = true;
            return false;
        }
        hr = enumerator_->GetDefaultAudioEndpoint(eRender, eConsole, &device_);
        if (FAILED(hr) || !device_) {
            failed_ = true;
            return false;
        }
        hr = device_->Activate(__uuidof(IAudioClient), CLSCTX_ALL, nullptr,
                               reinterpret_cast<void **>(client_.GetAddressOf()));
        if (FAILED(hr) || !client_) {
            failed_ = true;
            return false;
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

        DWORD streamFlags = AUDCLNT_STREAMFLAGS_AUTOCONVERTPCM | AUDCLNT_STREAMFLAGS_SRC_DEFAULT_QUALITY;
        hr = client_->Initialize(AUDCLNT_SHAREMODE_SHARED, streamFlags, 100 * 10000, 0, &fmt.Format,
                                 nullptr);
        if (FAILED(hr)) {
            failed_ = true;
            client_.Reset();
            return false;
        }
        hr = client_->GetBufferSize(&bufferFrames_);
        if (FAILED(hr) || !bufferFrames_) {
            failed_ = true;
            client_.Reset();
            return false;
        }
        hr = client_->GetService(IID_PPV_ARGS(&render_));
        if (FAILED(hr) || !render_) {
            failed_ = true;
            client_.Reset();
            return false;
        }
        initialized_ = true;
        return true;
    }

public:
    void setMuted(bool m) { muted_.store(m, std::memory_order_relaxed); }
    bool isMuted() const { return muted_.load(std::memory_order_relaxed); }

    void push(const BYTE *pcm, size_t bytes, bool isInt16 = false) {
        size_t step = isInt16 ? 4 : 8;
        if (muted_.load(std::memory_order_relaxed) || !pcm || bytes < step || (bytes % step) != 0)
            return;
        std::lock_guard<std::mutex> guard(lock_);
        if (!ensureInit())
            return;
        UINT32 padding = 0;
        if (FAILED(client_->GetCurrentPadding(&padding))) {
            stopLocked();
            return;
        }
        // Keep latency tight by dropping audio if buffer already holds >80ms.
        if (padding > 3840)
            return;
        UINT32 frames = UINT32(bytes / step);
        UINT32 avail = bufferFrames_ > padding ? (bufferFrames_ - padding) : 0;
        UINT32 writeFrames = std::min(frames, avail);
        if (!writeFrames)
            return;
        BYTE *dst = nullptr;
        if (FAILED(render_->GetBuffer(writeFrames, &dst)) || !dst)
            return;
        if (isInt16) {
            const auto *src = reinterpret_cast<const int16_t *>(pcm);
            size_t samples = size_t(writeFrames) * 2;
            scratch_.resize(samples);
            for (size_t i = 0; i < samples; ++i)
                scratch_[i] = float(src[i]) * (1.0f / 32768.0f);
            std::memcpy(dst, scratch_.data(), samples * sizeof(float));
        } else {
            std::memcpy(dst, pcm, size_t(writeFrames) * 8);
        }
        render_->ReleaseBuffer(writeFrames, 0);
        if (!started_) {
            if (SUCCEEDED(client_->Start()))
                started_ = true;
        }
    }

    void stop() {
        std::lock_guard<std::mutex> guard(lock_);
        stopLocked();
    }

private:
    void stopLocked() {
        if (client_ && started_)
            client_->Stop();
        started_ = false;
        initialized_ = false;
        render_.Reset();
        client_.Reset();
        device_.Reset();
        enumerator_.Reset();
        bufferFrames_ = 0;
    }
};

} // namespace quickview
