#pragma once
#include <windows.h>
#include <d3d11_4.h>
#include <mfapi.h>
#include <mfidl.h>
#include <mftransform.h>
#include <mferror.h>
#include <strmif.h>
#include <codecapi.h>
#include <wrl/client.h>
#include <algorithm>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <vector>

namespace quickview_host {

using Microsoft::WRL::ComPtr;

class H264Encoder {
    ID3D11Device *device_ = nullptr;
    ID3D11DeviceContext *ctx_ = nullptr;
    UINT width_ = 0, height_ = 0;
    int bitrateKbps_ = 24000;

    // GPU BGRA -> NV12 color converter
    ComPtr<ID3D11VideoDevice> videoDev_;
    ComPtr<ID3D11VideoContext> videoCtx_;
    ComPtr<ID3D11VideoProcessorEnumerator> vpEnum_;
    ComPtr<ID3D11VideoProcessor> vp_;
    ComPtr<ID3D11Texture2D> nv12Tex_;
    ComPtr<ID3D11VideoProcessorOutputView> vpOut_;
    ComPtr<ID3D11Texture2D> cpuBgraTex_;
    std::vector<BYTE> cpuNv12_;

    // Media Foundation encoder
    ComPtr<IMFDXGIDeviceManager> devMgr_;
    UINT resetToken_ = 0;
    ComPtr<IMFTransform> mft_;
    ComPtr<IMFMediaEventGenerator> evGen_;
    ComPtr<ICodecAPI> codecApi_;
    DWORD inStreamId_ = 0, outStreamId_ = 0;
    bool isAsync_ = false;
    bool isHardware_ = false;
    bool mftUsesDxgi_ = false;

    bool initColorConverter() {
        D3D11_TEXTURE2D_DESC nvDesc{};
        nvDesc.Width = width_;
        nvDesc.Height = height_;
        nvDesc.MipLevels = 1;
        nvDesc.ArraySize = 1;
        nvDesc.Format = DXGI_FORMAT_NV12;
        nvDesc.SampleDesc.Count = 1;
        nvDesc.Usage = D3D11_USAGE_DEFAULT;
        nvDesc.BindFlags = D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE;
        if (FAILED(device_->CreateTexture2D(&nvDesc, nullptr, &nv12Tex_)))
            return false;

        if (SUCCEEDED(device_->QueryInterface(IID_PPV_ARGS(&videoDev_))) &&
            SUCCEEDED(ctx_->QueryInterface(IID_PPV_ARGS(&videoCtx_)))) {
            D3D11_VIDEO_PROCESSOR_CONTENT_DESC cd{};
            cd.InputFrameFormat = D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE;
            cd.InputWidth = width_;
            cd.InputHeight = height_;
            cd.OutputWidth = width_;
            cd.OutputHeight = height_;
            cd.Usage = D3D11_VIDEO_USAGE_PLAYBACK_NORMAL;
            if (SUCCEEDED(videoDev_->CreateVideoProcessorEnumerator(&cd, &vpEnum_)) &&
                SUCCEEDED(videoDev_->CreateVideoProcessor(vpEnum_.Get(), 0, &vp_))) {
                D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC ov{};
                ov.ViewDimension = D3D11_VPOV_DIMENSION_TEXTURE2D;
                if (SUCCEEDED(videoDev_->CreateVideoProcessorOutputView(nv12Tex_.Get(), vpEnum_.Get(), &ov, &vpOut_))) {
                    videoCtx_->VideoProcessorSetStreamAutoProcessingMode(vp_.Get(), 0, FALSE);
                    ComPtr<ID3D11VideoContext1> videoCtx1;
                    if (SUCCEEDED(videoCtx_.As(&videoCtx1)) && videoCtx1) {
                        videoCtx1->VideoProcessorSetStreamColorSpace1(
                            vp_.Get(), 0, DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709);
                        videoCtx1->VideoProcessorSetOutputColorSpace1(
                            vp_.Get(), DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
                    } else {
                        D3D11_VIDEO_PROCESSOR_COLOR_SPACE csIn{}, csOut{};
                        csIn.RGB_Range = 0;
                        csIn.Nominal_Range = D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_0_255;
                        csOut.YCbCr_Matrix = 1; // BT.709
                        csOut.Nominal_Range = D3D11_VIDEO_PROCESSOR_NOMINAL_RANGE_16_235;
                        videoCtx_->VideoProcessorSetStreamColorSpace(vp_.Get(), 0, &csIn);
                        videoCtx_->VideoProcessorSetOutputColorSpace(vp_.Get(), &csOut);
                    }
                }
            }
        }
        if (!vpOut_) {
            D3D11_TEXTURE2D_DESC st{};
            st.Width = width_;
            st.Height = height_;
            st.MipLevels = 1;
            st.ArraySize = 1;
            st.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
            st.SampleDesc.Count = 1;
            st.Usage = D3D11_USAGE_STAGING;
            st.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
            if (FAILED(device_->CreateTexture2D(&st, nullptr, &cpuBgraTex_)))
                return false;
            cpuNv12_.resize(size_t(width_) * height_ * 3 / 2);
        }
        return true;
    }

    bool bgraToNv12Cpu(ID3D11Texture2D *bgraTex) {
        if (!cpuBgraTex_)
            return false;
        ctx_->CopyResource(cpuBgraTex_.Get(), bgraTex);
        D3D11_MAPPED_SUBRESOURCE m{};
        if (FAILED(ctx_->Map(cpuBgraTex_.Get(), 0, D3D11_MAP_READ, 0, &m)))
            return false;
        BYTE *yDst = cpuNv12_.data();
        BYTE *uvDst = yDst + size_t(width_) * height_;
        const BYTE *src = static_cast<const BYTE *>(m.pData);
        for (UINT y = 0; y < height_; ++y) {
            const BYTE *row = src + size_t(y) * m.RowPitch;
            BYTE *yRow = yDst + size_t(y) * width_;
            for (UINT x = 0; x < width_; ++x) {
                int b = row[4 * x + 0], g = row[4 * x + 1], r = row[4 * x + 2];
                int yv = ((47 * r + 157 * g + 16 * b + 128) >> 8) + 16;
                yRow[x] = BYTE(std::clamp(yv, 16, 235));
                if ((y & 1) == 0 && (x & 1) == 0) {
                    int u = ((-26 * r - 87 * g + 112 * b + 128) >> 8) + 128;
                    int v = ((112 * r - 102 * g - 10 * b + 128) >> 8) + 128;
                    BYTE *uv = uvDst + size_t(y / 2) * width_ + x;
                    uv[0] = BYTE(std::clamp(u, 16, 240));
                    uv[1] = BYTE(std::clamp(v, 16, 240));
                }
            }
        }
        ctx_->Unmap(cpuBgraTex_.Get(), 0);
        return true;
    }

    bool convertToNv12(ID3D11Texture2D *bgraTex, bool needCpuBytes) {
        if (vpOut_) {
            D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC iv{};
            iv.ViewDimension = D3D11_VPIV_DIMENSION_TEXTURE2D;
            ComPtr<ID3D11VideoProcessorInputView> inView;
            if (FAILED(videoDev_->CreateVideoProcessorInputView(bgraTex, vpEnum_.Get(), &iv, &inView)))
                return false;
            D3D11_VIDEO_PROCESSOR_STREAM stream{};
            stream.Enable = TRUE;
            stream.pInputSurface = inView.Get();
            if (FAILED(videoCtx_->VideoProcessorBlt(vp_.Get(), vpOut_.Get(), 0, 1, &stream)))
                return false;
            if (needCpuBytes) {
                if (!cpuBgraTex_) {
                    // Create NV12 staging texture on demand.
                    D3D11_TEXTURE2D_DESC st{};
                    st.Width = width_;
                    st.Height = height_;
                    st.MipLevels = 1;
                    st.ArraySize = 1;
                    st.Format = DXGI_FORMAT_NV12;
                    st.SampleDesc.Count = 1;
                    st.Usage = D3D11_USAGE_STAGING;
                    st.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
                    if (FAILED(device_->CreateTexture2D(&st, nullptr, &cpuBgraTex_)))
                        return false;
                    cpuNv12_.resize(size_t(width_) * height_ * 3 / 2);
                }
                ctx_->CopyResource(cpuBgraTex_.Get(), nv12Tex_.Get());
                D3D11_MAPPED_SUBRESOURCE m{};
                if (FAILED(ctx_->Map(cpuBgraTex_.Get(), 0, D3D11_MAP_READ, 0, &m)))
                    return false;
                const BYTE *s = static_cast<const BYTE *>(m.pData);
                for (UINT y = 0; y < height_ * 3 / 2; ++y)
                    std::memcpy(cpuNv12_.data() + size_t(y) * width_, s + size_t(y) * m.RowPitch, width_);
                ctx_->Unmap(cpuBgraTex_.Get(), 0);
            }
            return true;
        }
        if (!bgraToNv12Cpu(bgraTex))
            return false;
        if (!needCpuBytes) {
            ctx_->UpdateSubresource(nv12Tex_.Get(), 0, nullptr, cpuNv12_.data(), width_, 0);
        }
        return true;
    }

    bool configureMft(IMFActivate *activate, bool tryHardware) {
        ComPtr<IMFTransform> mft;
        if (FAILED(activate->ActivateObject(IID_PPV_ARGS(&mft))) || !mft)
            return false;

        ComPtr<IMFAttributes> attrs;
        UINT32 asyncVal = 0;
        if (SUCCEEDED(mft->GetAttributes(&attrs)) && attrs) {
            attrs->GetUINT32(MF_TRANSFORM_ASYNC, &asyncVal);
            if (asyncVal)
                attrs->SetUINT32(MF_TRANSFORM_ASYNC_UNLOCK, TRUE);
        }
        isAsync_ = asyncVal != 0;

        mftUsesDxgi_ = false;
        if (tryHardware && devMgr_) {
            UINT32 d3dAware = 0;
            if (attrs && SUCCEEDED(attrs->GetUINT32(MF_SA_D3D11_AWARE, &d3dAware)) && d3dAware) {
                if (SUCCEEDED(mft->ProcessMessage(MFT_MESSAGE_SET_D3D_MANAGER,
                                                  reinterpret_cast<ULONG_PTR>(devMgr_.Get())))) {
                    mftUsesDxgi_ = true;
                }
            }
        }

        DWORD inCount = 0, outCount = 0;
        if (FAILED(mft->GetStreamCount(&inCount, &outCount)) || !inCount || !outCount)
            return false;
        std::vector<DWORD> inIds(inCount), outIds(outCount);
        if (FAILED(mft->GetStreamIDs(inCount, inIds.data(), outCount, outIds.data()))) {
            inStreamId_ = 0;
            outStreamId_ = 0;
        } else {
            inStreamId_ = inIds[0];
            outStreamId_ = outIds[0];
        }

        ComPtr<IMFMediaType> outType;
        if (FAILED(MFCreateMediaType(&outType)))
            return false;
        outType->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
        outType->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_H264);
        outType->SetUINT32(MF_MT_AVG_BITRATE, UINT32(bitrateKbps_ * 1000));
        outType->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
        outType->SetUINT32(MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709);
        outType->SetUINT32(MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235);
        outType->SetUINT32(MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709);
        outType->SetUINT32(MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709);
        MFSetAttributeSize(outType.Get(), MF_MT_FRAME_SIZE, width_, height_);
        MFSetAttributeRatio(outType.Get(), MF_MT_FRAME_RATE, 60, 1);
        MFSetAttributeRatio(outType.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1);
        outType->SetUINT32(MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_High);
        if (FAILED(mft->SetOutputType(outStreamId_, outType.Get(), 0))) {
            outType->SetUINT32(MF_MT_MPEG2_PROFILE, eAVEncH264VProfile_Main);
            if (FAILED(mft->SetOutputType(outStreamId_, outType.Get(), 0)))
                return false;
        }

        ComPtr<IMFMediaType> inType;
        if (FAILED(MFCreateMediaType(&inType)))
            return false;
        inType->SetGUID(MF_MT_MAJOR_TYPE, MFMediaType_Video);
        inType->SetGUID(MF_MT_SUBTYPE, MFVideoFormat_NV12);
        inType->SetUINT32(MF_MT_INTERLACE_MODE, MFVideoInterlace_Progressive);
        inType->SetUINT32(MF_MT_YUV_MATRIX, MFVideoTransferMatrix_BT709);
        inType->SetUINT32(MF_MT_VIDEO_NOMINAL_RANGE, MFNominalRange_16_235);
        inType->SetUINT32(MF_MT_VIDEO_PRIMARIES, MFVideoPrimaries_BT709);
        inType->SetUINT32(MF_MT_TRANSFER_FUNCTION, MFVideoTransFunc_709);
        MFSetAttributeSize(inType.Get(), MF_MT_FRAME_SIZE, width_, height_);
        MFSetAttributeRatio(inType.Get(), MF_MT_FRAME_RATE, 60, 1);
        MFSetAttributeRatio(inType.Get(), MF_MT_PIXEL_ASPECT_RATIO, 1, 1);
        if (FAILED(mft->SetInputType(inStreamId_, inType.Get(), 0)))
            return false;

        ComPtr<ICodecAPI> capi;
        if (SUCCEEDED(mft.As(&capi)) && capi) {
            VARIANT v{};
            v.vt = VT_BOOL;
            v.boolVal = VARIANT_TRUE;
            capi->SetValue(&CODECAPI_AVLowLatencyMode, &v);
            VARIANT gop{};
            gop.vt = VT_UI4;
            gop.ulVal = 120;
            capi->SetValue(&CODECAPI_AVEncMPVGOPSize, &gop);
            VARIANT rc{};
            rc.vt = VT_UI4;
            rc.ulVal = eAVEncCommonRateControlMode_PeakConstrainedVBR;
            if (FAILED(capi->SetValue(&CODECAPI_AVEncCommonRateControlMode, &rc))) {
                rc.ulVal = eAVEncCommonRateControlMode_CBR;
                capi->SetValue(&CODECAPI_AVEncCommonRateControlMode, &rc);
            }
            VARIANT br{};
            br.vt = VT_UI4;
            br.ulVal = UINT32(bitrateKbps_ * 1000);
            capi->SetValue(&CODECAPI_AVEncCommonMeanBitRate, &br);
            VARIANT maxBr{};
            maxBr.vt = VT_UI4;
            maxBr.ulVal = UINT32(bitrateKbps_ * 1200);
            capi->SetValue(&CODECAPI_AVEncCommonMaxBitRate, &maxBr);
            VARIANT vbv{};
            vbv.vt = VT_UI4;
            vbv.ulVal = UINT32((bitrateKbps_ * 1000) / 4);
            capi->SetValue(&CODECAPI_AVEncCommonBufferSize, &vbv);
        }

        if (isAsync_) {
            if (FAILED(mft.As(&evGen_)) || !evGen_)
                return false;
        }

        if (FAILED(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_BEGIN_STREAMING, 0)) ||
            FAILED(mft->ProcessMessage(MFT_MESSAGE_NOTIFY_START_OF_STREAM, 0)))
            return false;

        mft_ = mft;
        codecApi_ = capi;
        isHardware_ = tryHardware;
        return true;
    }

    bool tryEnumAndInit(UINT32 enumFlags, bool tryHardware) {
        MFT_REGISTER_TYPE_INFO inInfo{MFMediaType_Video, MFVideoFormat_NV12};
        MFT_REGISTER_TYPE_INFO outInfo{MFMediaType_Video, MFVideoFormat_H264};
        IMFActivate **acts = nullptr;
        UINT32 count = 0;
        if (FAILED(MFTEnumEx(MFT_CATEGORY_VIDEO_ENCODER, enumFlags, &inInfo, &outInfo, &acts, &count)))
            return false;
        bool ok = false;
        for (UINT32 i = 0; i < count; ++i) {
            if (!ok && configureMft(acts[i], tryHardware))
                ok = true;
            acts[i]->Release();
        }
        CoTaskMemFree(acts);
        return ok;
    }

    bool pullOutputSample(std::vector<BYTE> &outAnnexB) {
        MFT_OUTPUT_STREAM_INFO osi{};
        if (FAILED(mft_->GetOutputStreamInfo(outStreamId_, &osi)))
            return false;
        ComPtr<IMFSample> outSample;
        if (!(osi.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)) {
            ComPtr<IMFMediaBuffer> buf;
            if (FAILED(MFCreateSample(&outSample)) ||
                FAILED(MFCreateMemoryBuffer(std::max<DWORD>(osi.cbSize, 1024 * 1024), &buf)) ||
                FAILED(outSample->AddBuffer(buf.Get())))
                return false;
        }
        MFT_OUTPUT_DATA_BUFFER odb{};
        odb.dwStreamID = outStreamId_;
        odb.pSample = outSample.Get();
        DWORD status = 0;
        HRESULT hr = mft_->ProcessOutput(0, 1, &odb, &status);
        if (odb.pEvents)
            odb.pEvents->Release();
        if (hr == MF_E_TRANSFORM_NEED_MORE_INPUT)
            return false;
        if (hr == MF_E_TRANSFORM_STREAM_CHANGE) {
            ComPtr<IMFMediaType> newType;
            if (SUCCEEDED(mft_->GetOutputAvailableType(outStreamId_, 0, &newType)))
                mft_->SetOutputType(outStreamId_, newType.Get(), 0);
            return false;
        }
        if (FAILED(hr) || !odb.pSample)
            return false;

        ComPtr<IMFMediaBuffer> outBuf;
        if (SUCCEEDED(odb.pSample->ConvertToContiguousBuffer(&outBuf)) && outBuf) {
            BYTE *p = nullptr;
            DWORD len = 0;
            if (SUCCEEDED(outBuf->Lock(&p, nullptr, &len)) && p && len) {
                outAnnexB.assign(p, p + len);
                outBuf->Unlock();
            }
        }
        if (osi.dwFlags & MFT_OUTPUT_STREAM_PROVIDES_SAMPLES)
            odb.pSample->Release();
        return !outAnnexB.empty();
    }

public:
    bool init(ID3D11Device *device, ID3D11DeviceContext *ctx, UINT width, UINT height, int bitrateKbps) {
        device_ = device;
        ctx_ = ctx;
        width_ = width;
        height_ = height;
        bitrateKbps_ = std::clamp(bitrateKbps, 1000, 40000);
        if (!initColorConverter())
            return false;

        if (SUCCEEDED(MFCreateDXGIDeviceManager(&resetToken_, &devMgr_)) && devMgr_)
            devMgr_->ResetDevice(device_, resetToken_);

        if (!tryEnumAndInit(MFT_ENUM_FLAG_HARDWARE | MFT_ENUM_FLAG_SORTANDFILTER, true)) {
            if (!tryEnumAndInit(MFT_ENUM_FLAG_SYNCMFT | MFT_ENUM_FLAG_SORTANDFILTER, false))
                return false;
        }
        fprintf(stderr, "WinQuickViewHost H264 %ux%u %s dxgi=%d kbps=%d\n", width_, height_,
                isHardware_ ? "hardware" : "software", int(mftUsesDxgi_), bitrateKbps_);
        return true;
    }

    void setBitrate(int kbps) {
        bitrateKbps_ = std::clamp(kbps, 1000, 40000);
        if (codecApi_) {
            VARIANT br{};
            br.vt = VT_UI4;
            br.ulVal = UINT32(bitrateKbps_ * 1000);
            codecApi_->SetValue(&CODECAPI_AVEncCommonMeanBitRate, &br);
            VARIANT maxBr{};
            maxBr.vt = VT_UI4;
            maxBr.ulVal = UINT32(bitrateKbps_ * 1200);
            codecApi_->SetValue(&CODECAPI_AVEncCommonMaxBitRate, &maxBr);
        }
    }

    bool encode(ID3D11Texture2D *bgraTex, uint64_t tsUs, bool forceIdr, std::vector<BYTE> &outAnnexB) {
        outAnnexB.clear();
        if (!mft_ || !convertToNv12(bgraTex, !mftUsesDxgi_))
            return false;

        if (forceIdr && codecApi_) {
            VARIANT v{};
            v.vt = VT_UI4;
            v.ulVal = 1;
            codecApi_->SetValue(&CODECAPI_AVEncVideoForceKeyFrame, &v);
        }

        ComPtr<IMFSample> sample;
        if (FAILED(MFCreateSample(&sample)))
            return false;
        ComPtr<IMFMediaBuffer> buf;
        if (mftUsesDxgi_) {
            if (FAILED(MFCreateDXGISurfaceBuffer(__uuidof(ID3D11Texture2D), nv12Tex_.Get(), 0, FALSE, &buf)))
                return false;
            ComPtr<IMF2DBuffer> buf2d;
            if (SUCCEEDED(buf.As(&buf2d)) && buf2d) {
                DWORD len2d = 0;
                if (SUCCEEDED(buf2d->GetContiguousLength(&len2d)))
                    buf->SetCurrentLength(len2d);
            }
        } else {
            DWORD sz = DWORD(cpuNv12_.size());
            if (FAILED(MFCreateMemoryBuffer(sz, &buf)))
                return false;
            BYTE *dst = nullptr;
            if (FAILED(buf->Lock(&dst, nullptr, nullptr)))
                return false;
            std::memcpy(dst, cpuNv12_.data(), sz);
            buf->Unlock();
            buf->SetCurrentLength(sz);
        }
        sample->AddBuffer(buf.Get());
        sample->SetSampleTime(LONGLONG(tsUs) * 10);
        sample->SetSampleDuration(166667);

        if (isAsync_) {
            for (int guard = 0; guard < 16; ++guard) {
                ComPtr<IMFMediaEvent> ev;
                HRESULT hr = evGen_->GetEvent(0, &ev);
                if (FAILED(hr) || !ev)
                    return false;
                MediaEventType met = MEUnknown;
                ev->GetType(&met);
                if (met == METransformNeedInput) {
                    if (FAILED(mft_->ProcessInput(inStreamId_, sample.Get(), 0)))
                        return false;
                    break;
                }
                if (met == METransformHaveOutput) {
                    pullOutputSample(outAnnexB);
                }
            }
            for (int guard = 0; guard < 16; ++guard) {
                ComPtr<IMFMediaEvent> ev;
                HRESULT hr = evGen_->GetEvent(0, &ev);
                if (FAILED(hr) || !ev)
                    return false;
                MediaEventType met = MEUnknown;
                ev->GetType(&met);
                if (met == METransformHaveOutput) {
                    if (pullOutputSample(outAnnexB))
                        return true;
                } else if (met == METransformNeedInput) {
                    // Drain any extra need-input? No, wait for output; break if no output yet.
                }
            }
            return !outAnnexB.empty();
        } else {
            if (FAILED(mft_->ProcessInput(inStreamId_, sample.Get(), 0)))
                return false;
            return pullOutputSample(outAnnexB);
        }
    }

    bool isHardware() const { return isHardware_; }

    ~H264Encoder() {
        if (mft_)
            mft_->ProcessMessage(MFT_MESSAGE_NOTIFY_END_OF_STREAM, 0);
        codecApi_.Reset();
        evGen_.Reset();
        mft_.Reset();
        devMgr_.Reset();
    }
};

} // namespace quickview_host
