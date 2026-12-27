#pragma once
// 仅由接收线程持有 MFT。输出统一为 NV12，可回退 CPU 解码。
#include "Renderer.h"
#include <mfapi.h>
#include <mferror.h>
#include <mftransform.h>
#include <wmcodecdsp.h>
#include <codecapi.h>

namespace quickview {
using std::vector;

inline ComPtr<IMFSample> sampleOf(DWORD n, const BYTE *input = nullptr) {
    ComPtr<IMFMediaBuffer> buf;
    OK(MFCreateMemoryBuffer(n, &buf));
    if (input) {
        BYTE *p = nullptr;
        OK(buf->Lock(&p, nullptr, nullptr));
        memcpy(p, input, n);
        OK(buf->Unlock());
        OK(buf->SetCurrentLength(n));
    }
    ComPtr<IMFSample> s;
    OK(MFCreateSample(&s));
    OK(s->AddBuffer(buf.Get()));
    return s;
}

struct Decoder {
    ComPtr<IMFDXGIDeviceManager> manager;
    ComPtr<IMFTransform> mft;
    UINT stride = 0, lines = 0;
    LONGLONG pts = 0;
    Decoder() {
        OK(CoCreateInstance(__uuidof(CMSH264DecoderMFT), nullptr, CLSCTX_INPROC_SERVER, IID_PPV_ARGS(&mft)));
        ComPtr<IMFAttributes> attributes;
        OK(mft->GetAttributes(&attributes));
        OK(attributes->SetUINT32(MF_LOW_LATENCY, TRUE));
        ComPtr<ICodecAPI> api;
        if (SUCCEEDED(mft.As(&api))) {
            VARIANT v{};
            v.vt = VT_UI4;
            v.ulVal = 1;
            auto result = api->SetValue(&MF_LOW_LATENCY, &v);
            fprintf(logFile, "decoder low-latency HRESULT=0x%08lx\n", result);
        }
        if (!software && MFGetAttributeUINT32(attributes.Get(), MF_SA_D3D11_AWARE, 0)) {
            UINT reset = 0;
            OK(MFCreateDXGIDeviceManager(&reset, &manager));
            OK(manager->ResetDevice(gpu.Get(), reset));
            OK(mft->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER, ULONG_PTR(manager.Get())));
        }
        ComPtr<IMFMediaType> input;
        OK(MFCreateMediaType(&input));
        OK(input->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video));
        OK(input->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_H264));
        OK(MFSetAttributeSize(input.Get(), MF_MT_FRAME_SIZE, width, height));
        OK(MFSetAttributeRatio(input.Get(), MF_MT_FRAME_RATE, 60, 1));
        OK(mft->SetInputType(0, input.Get(), 0));
        selectFormat();
        OK(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0));
        OK(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0));
    }
    void selectFormat() {
        for (DWORD i = 0;; i++) {
            ComPtr<IMFMediaType> type;
            GUID fmt;
            OK(mft->GetOutputAvailableType(0, i, &type));
            OK(type->GetGUID(MF_MT_SUBTYPE, &fmt));
            if (fmt != MFVideoFormat_NV12)
                continue;
            UINT w = 0;
            OK(MFGetAttributeSize(type.Get(), MF_MT_FRAME_SIZE, &w, &lines));
            stride = MFGetAttributeUINT32(type.Get(), MF_MT_DEFAULT_STRIDE, w);
            OK(mft->SetOutputType(0, type.Get(), 0));
            fprintf(logFile, "MF NV12 %u x %u stride=%u D3D-manager=%d\n", w, lines, stride, manager ? 1 : 0);
            return;
        }
    }
    void drain(Time received) {
        for (;;) {
            MFT_OUTPUT_STREAM_INFO info{};
            OK(mft->GetOutputStreamInfo(0, &info));
            MFT_OUTPUT_DATA_BUFFER out{};
            DWORD status = 0;
            ComPtr<IMFSample> sample;
            if (!(info.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)) {
                sample = sampleOf(info.cbSize);
                out.pSample = sample.Get();
            }
            HRESULT hr = mft->ProcessOutput(0, 1, &out, &status);
            if (out.pEvents)
                out.pEvents->Release();
            if (!sample)
                sample.Attach(out.pSample);
            if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT)
                return;
            if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
                selectFormat();
                continue;
            }
            OK(hr);
            if (sample)
                publish({sample, stride, lines, received});
        }
    }
    void push(const vector<BYTE> &data, Time received) {
        auto s = sampleOf(DWORD(data.size()), data.data());
        OK(s->SetSampleTime(pts));
        OK(s->SetSampleDuration(166667));
        pts += 166667;
        HRESULT hr = mft->ProcessInput(0, s.Get(), 0);
        if (hr == MF_E_NOTACCEPTING) {
            drain(received);
            hr = mft->ProcessInput(0, s.Get(), 0);
        }
        OK(hr);
        drain(received);
    }
};
} // namespace quickview
