#include "Renderer.h"
#include <d3dcompiler.h>
#include <dxgi1_3.h>
#include <mutex>

namespace quickview {
using namespace std;

ComPtr<ID3D11Device> gpu;
static ComPtr<ID3D11DeviceContext> ctx;
static ComPtr<IDXGISwapChain1> chain;
static ComPtr<ID3D11Texture2D> video;
static ComPtr<ID3D11ShaderResourceView> yView, uvView;
static ComPtr<ID3D11VertexShader> vs;
static ComPtr<ID3D11PixelShader> ps;
static ComPtr<ID3D11SamplerState> linear;
static ComPtr<ID3D11Buffer> scaleParams;
static ComPtr<ID3D11RenderTargetView> target;
struct ScaleParams {
    float srcW, srcH, dstW, dstH;
    float mode, sharpStrength, pad0, pad1;
};
static UINT screenW, screenH;
bool hasImage = false;
D3D11_VIEWPORT viewport{};

// The test window alternates the center tile between indigo and green.
// Read a single pixel away from the label, only in the opt-in latency test.
static bool greenTile() {
    ComPtr<ID3D11Texture2D> back, pixel;
    OK(chain->GetBuffer(0, IID_PPV_ARGS(&back)));
    D3D11_TEXTURE2D_DESC d{};
    back->GetDesc(&d);
    UINT x = UINT(viewport.TopLeftX + viewport.Width * (.5f - 60.f / width));
    UINT y = UINT(viewport.TopLeftY + viewport.Height * (.5f - 25.f / height));
    D3D11_BOX box{x, y, 0, x + 1, y + 1, 1};
    d.BindFlags = d.MiscFlags = 0;
    d.Width = d.Height = 1;
    d.Usage = D3D11_USAGE_STAGING;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    OK(gpu->CreateTexture2D(&d, nullptr, &pixel));
    ctx->CopySubresourceRegion(pixel.Get(), 0, 0, 0, 0, back.Get(), 0, &box);
    D3D11_MAPPED_SUBRESOURCE map{};
    OK(ctx->Map(pixel.Get(), 0, D3D11_MAP_READ, 0, &map));
    auto bgra = static_cast<BYTE*>(map.pData);
    bool green = bgra[1] > bgra[0]+35 && bgra[1] > bgra[2]+35;
    ctx->Unmap(pixel.Get(), 0);
    return green;
}

// The stream is limited-range BT.709 NV12. The whole frame is drawn into the
// back buffer before a synchronized flip. Texture and window sizes are independent.
static const char shaders[] = R"(
struct Vertex { float4 pos:SV_Position; float2 uv:TEXCOORD; };
Vertex mainVS(uint n:SV_VertexID){
    Vertex v;
    v.uv=float2((n<<1)&2,n&2);
    v.pos=float4(v.uv*float2(2,-2)+float2(-1,1),0,1);
    return v;
}
Texture2D<float> Y:register(t0);
Texture2D<float2> UV:register(t1);
SamplerState S:register(s0);
cbuffer Scale:register(b0){ float2 srcSize; float2 dstSize; float mode; float sharpStrength; float2 _pad; };
static const float PI = 3.14159265359;
float lanczos2(float x){
    float ax=abs(x);
    if(ax<1e-5) return 1.0;
    if(ax>=2.0) return 0.0;
    float px=PI*x;
    float hx=0.5*px;
    return (sin(px)/px)*(sin(hx)/hx);
}
float4 mainPS(Vertex v):SV_Target{
    float yc;
    if(mode<0.5){
        yc=Y.Sample(S,v.uv);
    }else{
        float2 pos=v.uv*srcSize-0.5;
        int2 base=int2(floor(pos));
        float2 f=pos-float2(base);
        int2 maxCoord=int2(srcSize)-1;
        float2 ratio=srcSize/max(dstSize,float2(1.0,1.0));
        float maxRatio=max(ratio.x,ratio.y);
        float sum=0.0;
        float wsum=0.0;
        float loRaw=1.0;
        float hiRaw=0.0;
        if(maxRatio<=1.15){
            float2 invScale=1.0/max(float2(1.0,1.0),ratio*0.94);
            float wx[4],wy[4];
            [unroll] for(int i=0;i<4;i++){
                float off=float(i-1);
                wx[i]=lanczos2((off-f.x)*invScale.x);
                wy[i]=lanczos2((off-f.y)*invScale.y);
            }
            [unroll] for(int dy=0;dy<4;dy++){
                [unroll] for(int dx=0;dx<4;dx++){
                    float s=Y.Load(int3(clamp(base+int2(dx-1,dy-1),int2(0,0),maxCoord),0));
                    float w=wx[dx]*wy[dy];
                    sum+=s*w;
                    wsum+=w;
                    if((dx==1||dx==2)&&(dy==1||dy==2)){
                        loRaw=min(loRaw,s);
                        hiRaw=max(hiRaw,s);
                    }
                }
            }
        }else{
            float2 invScale=1.0/clamp(ratio*0.92,float2(1.0,1.0),float2(1.5,1.5));
            float wx[6],wy[6];
            [unroll] for(int i=0;i<6;i++){
                float off=float(i-2);
                wx[i]=lanczos2((off-f.x)*invScale.x);
                wy[i]=lanczos2((off-f.y)*invScale.y);
            }
            [unroll] for(int dy=0;dy<6;dy++){
                [unroll] for(int dx=0;dx<6;dx++){
                    float s=Y.Load(int3(clamp(base+int2(dx-2,dy-2),int2(0,0),maxCoord),0));
                    float w=wx[dx]*wy[dy];
                    sum+=s*w;
                    wsum+=w;
                    if(dx>=1&&dx<=4&&dy>=1&&dy<=4){
                        loRaw=min(loRaw,s);
                        hiRaw=max(hiRaw,s);
                    }
                }
            }
        }
        float yL=(wsum>1e-5)?(sum/wsum):Y.Sample(S,v.uv);
        yc=lerp(yL,clamp(yL,loRaw,hiRaw),0.70);
        if(sharpStrength>0.001){
            float yB=Y.Sample(S,v.uv);
            yc=clamp(yc+sharpStrength*(yc-yB),loRaw,hiRaw);
        }
    }
    float y=(yc-16.0/255)*(255.0/219);
    float2 c=(UV.Sample(S,v.uv)-128.0/255)*(255.0/224);
    return float4(y+1.5748*c.y,y-0.187324*c.x-0.468124*c.y,y+1.8556*c.x,1);
})";
void initGpu() {
    UINT flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
    HRESULT hr = D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_HARDWARE, nullptr, flags, nullptr, 0,
                                   D3D11_SDK_VERSION, &gpu, nullptr, &ctx);
    if (FAILED(hr)) {
        software = true;
        OK(D3D11CreateDevice(nullptr, D3D_DRIVER_TYPE_WARP, nullptr, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                             nullptr, 0, D3D11_SDK_VERSION, &gpu, nullptr, &ctx));
    }
    ComPtr<ID3D11Multithread> lock;
    OK(ctx.As(&lock));
    lock->SetMultithreadProtected(TRUE);
    ComPtr<IDXGIDevice1> device;
    OK(gpu.As(&device));
    device->SetMaximumFrameLatency(1);
    ComPtr<IDXGIAdapter> adapter;
    OK(device->GetAdapter(&adapter));
    DXGI_ADAPTER_DESC desc{};
    OK(adapter->GetDesc(&desc));
    fprintf(logFile, "adapter=%ls sync=%u size=%ux%u\n", desc.Description, syncInterval, width, height);
    ComPtr<IDXGIFactory2> factory;
    OK(adapter->GetParent(IID_PPV_ARGS(&factory)));
    DXGI_SWAP_CHAIN_DESC1 sd{};
    sd.Format = DXGI_FORMAT_B8G8R8A8_UNORM;
    sd.BufferCount = 2;
    sd.SampleDesc.Count = 1;
    sd.SwapEffect = DXGI_SWAP_EFFECT_FLIP_DISCARD;
    sd.BufferUsage = DXGI_USAGE_RENDER_TARGET_OUTPUT;
    OK(factory->CreateSwapChainForHwnd(gpu.Get(), window, &sd, nullptr, nullptr, &chain));
    factory->MakeWindowAssociation(window, DXGI_MWA_NO_ALT_ENTER);
    D3D11_TEXTURE2D_DESC td{};
    td.Format = DXGI_FORMAT_NV12;
    td.Width = width;
    td.Height = height;
    td.MipLevels = td.ArraySize = td.SampleDesc.Count = 1;
    td.BindFlags = D3D11_BIND_SHADER_RESOURCE;
    OK(gpu->CreateTexture2D(&td, nullptr, &video));
    D3D11_SHADER_RESOURCE_VIEW_DESC vd{};
    vd.ViewDimension = D3D11_SRV_DIMENSION_TEXTURE2D;
    vd.Texture2D.MipLevels = 1;
    vd.Format = DXGI_FORMAT_R8_UNORM;
    OK(gpu->CreateShaderResourceView(video.Get(), &vd, &yView));
    vd.Format = DXGI_FORMAT_R8G8_UNORM;
    OK(gpu->CreateShaderResourceView(video.Get(), &vd, &uvView));
    ComPtr<ID3DBlob> code;
    OK(D3DCompile(shaders, strlen(shaders), nullptr, nullptr, nullptr, "mainVS", "vs_5_0", 0, 0, &code,
                  nullptr));
    OK(gpu->CreateVertexShader(code->GetBufferPointer(), code->GetBufferSize(), nullptr, &vs));
    code.Reset();
    OK(D3DCompile(shaders, strlen(shaders), nullptr, nullptr, nullptr, "mainPS", "ps_5_0", 0, 0, &code,
                  nullptr));
    OK(gpu->CreatePixelShader(code->GetBufferPointer(), code->GetBufferSize(), nullptr, &ps));
    D3D11_SAMPLER_DESC sampler{};
    sampler.Filter = D3D11_FILTER_MIN_MAG_MIP_LINEAR;
    sampler.AddressU = sampler.AddressV = sampler.AddressW = D3D11_TEXTURE_ADDRESS_CLAMP;
    sampler.MaxLOD = D3D11_FLOAT32_MAX;
    OK(gpu->CreateSamplerState(&sampler, &linear));
    D3D11_BUFFER_DESC cb{};
    cb.ByteWidth = sizeof(ScaleParams);
    cb.Usage = D3D11_USAGE_DEFAULT;
    cb.BindFlags = D3D11_BIND_CONSTANT_BUFFER;
    OK(gpu->CreateBuffer(&cb, nullptr, &scaleParams));
}

static void saveBMP() {
    ComPtr<ID3D11Texture2D> src, cpu;
    OK(chain->GetBuffer(0, IID_PPV_ARGS(&src)));
    D3D11_TEXTURE2D_DESC d{};
    src->GetDesc(&d);
    d.BindFlags = 0;
    d.MiscFlags = 0;
    d.Usage = D3D11_USAGE_STAGING;
    d.CPUAccessFlags = D3D11_CPU_ACCESS_READ;
    OK(gpu->CreateTexture2D(&d, nullptr, &cpu));
    ctx->CopyResource(cpu.Get(), src.Get());
    D3D11_MAPPED_SUBRESOURCE m{};
    OK(ctx->Map(cpu.Get(), 0, D3D11_MAP_READ, 0, &m));
    BITMAPFILEHEADER file{};
    BITMAPINFOHEADER info{};
    info.biSize = sizeof(info);
    info.biWidth = d.Width;
    info.biHeight = -LONG(d.Height);
    info.biPlanes = 1;
    info.biBitCount = 32;
    file.bfType = 0x4d42;
    file.bfOffBits = sizeof(file) + sizeof(info);
    file.bfSize = file.bfOffBits + 4 * d.Width * d.Height;
    FILE *f = nullptr;
    if (!_wfopen_s(&f, snapshot.c_str(), L"wb")) {
        fwrite(&file, 1, sizeof(file), f);
        fwrite(&info, 1, sizeof(info), f);
        for (UINT y = 0; y < d.Height; y++)
            fwrite(static_cast<BYTE *>(m.pData) + y * m.RowPitch, 4, d.Width, f);
        fclose(f);
    } else {
        fprintf(logFile, "snapshot open failed\n");
        resultCode = 1;
    }
    ctx->Unmap(cpu.Get(), 0);
    snapshot.clear();
}

static mutex readyLock;
static Picture ready;

// Only the latest decoded picture waits for the window thread. Never skip a
// compressed delta frame, as later H.264 pictures may refer to it.
void publish(Picture pic) {
    lock_guard<mutex> guard(readyLock);
    decoded++;
    bool replace = bool(ready.sample);
    ready = std::move(pic);
    if (replace)
        skipped++;
    else
        PostMessage(window, frameMessage, 0, 0);
}

Picture takePicture() {
    lock_guard<mutex> guard(readyLock);
    return std::move(ready);
}

void upload(Picture &pic) {
    ComPtr<IMFMediaBuffer> buf;
    OK(pic.sample->GetBufferByIndex(0, &buf));
    ComPtr<IMFDXGIBuffer> dx;
    if (SUCCEEDED(buf.As(&dx))) {
        ComPtr<ID3D11Texture2D> tex;
        UINT index = 0;
        OK(dx->GetResource(IID_PPV_ARGS(&tex)));
        OK(dx->GetSubresourceIndex(&index));
        D3D11_TEXTURE2D_DESC td{};
        tex->GetDesc(&td);
        if (td.Width < width || td.Height < height || td.Format != DXGI_FORMAT_NV12)
            throw runtime_error("bad DXGI picture");
        D3D11_BOX box{0, 0, 0, width, height, 1};
        ctx->CopySubresourceRegion(video.Get(), 0, 0, 0, 0, tex.Get(), index, &box);
        if (!hasImage)
            fprintf(logFile, "DXGI NV12 %ux%u bind=%#x\n", td.Width, td.Height, td.BindFlags);
        pathLabel = (td.BindFlags & D3D11_BIND_DECODER) ? "DXVA/D3D11" : "DXGI/D3D11";
    } else {
        BYTE *data = nullptr;
        DWORD len = 0;
        OK(buf->Lock(&data, nullptr, &len));
        if (pic.stride < width || pic.lines < height ||
            len < uint64_t(pic.stride) * (pic.lines + height / 2)) {
            buf->Unlock();
            throw runtime_error("bad CPU picture");
        }
        if (pic.lines != height) {
            memmove(data + height * pic.stride, data + pic.lines * pic.stride, height / 2 * pic.stride);
        }
        ctx->UpdateSubresource(video.Get(), 0, nullptr, data, pic.stride, 0);
        buf->Unlock();
        pathLabel = "CPU/D3D11";
    }
    hasImage = true;
}

void draw(bool fresh, bool capture) {
    if (!hasImage || !chain)
        return;
    RECT r{};
    GetClientRect(window, &r);
    if (!r.right || !r.bottom || IsIconic(window) || (viewParent && !visibleInHost(window))) {
        if (fresh)
            hidden++;
        return;
    }
    UINT w = r.right, h = r.bottom;
    if (!target || screenW != w || screenH != h) {
        ctx->OMSetRenderTargets(0, nullptr, nullptr);
        target.Reset();
        OK(chain->ResizeBuffers(0, w, h, DXGI_FORMAT_UNKNOWN, 0));
        ComPtr<ID3D11Texture2D> back;
        OK(chain->GetBuffer(0, IID_PPV_ARGS(&back)));
        OK(gpu->CreateRenderTargetView(back.Get(), nullptr, &target));
        screenW = w;
        screenH = h;
        float scale = min(float(w) / width, float(h) / height);
        float vw = roundf(scale * width), vh = roundf(scale * height);
        viewport = {floorf((w - vw) / 2), floorf((h - vh) / 2), vw, vh, 0, 1};
    }
    const float black[4] = {0, 0, 0, 1};
    ctx->ClearRenderTargetView(target.Get(), black);
    ctx->OMSetRenderTargets(1, target.GetAddressOf(), nullptr);
    ctx->RSSetViewports(1, &viewport);
    ctx->IASetPrimitiveTopology(D3D11_PRIMITIVE_TOPOLOGY_TRIANGLELIST);
    ctx->VSSetShader(vs.Get(), nullptr, 0);
    ctx->PSSetShader(ps.Get(), nullptr, 0);
    bool exact = (UINT(viewport.Width) == width && UINT(viewport.Height) == height);
    bool downscale = (viewport.Width < float(width) || viewport.Height < float(height));
    ScaleParams sp{
        float(width), float(height),
        viewport.Width, viewport.Height,
        exact ? 0.0f : 1.0f,
        exact ? 0.0f : (downscale ? 0.25f : 0.15f),
        0.0f, 0.0f
    };
    ctx->UpdateSubresource(scaleParams.Get(), 0, nullptr, &sp, 0, 0);
    ctx->PSSetConstantBuffers(0, 1, scaleParams.GetAddressOf());
    ctx->PSSetSamplers(0, 1, linear.GetAddressOf());
    ID3D11ShaderResourceView *views[] = {yView.Get(), uvView.Get()};
    ctx->PSSetShaderResources(0, 2, views);
    ctx->Draw(3, 0);
    views[0] = views[1] = nullptr;
    ctx->PSSetShaderResources(0, 2, views);
    if (capture) {
        saveBMP();
        return;
    }
    // Interval 0 allows the compositor to take the newest picture. The
    // tearing flags stay disabled on the windowed flip-discard swap chain.
    bool changed = latencyProbe && awaitingChange && fresh && (greenTile() == bool(clickCount & 1));
    HRESULT hr = chain->Present(syncInterval, 0);
    OK(hr);
    if (!fresh) {
        redisplays++;
        return;
    }
    if (hr != S_OK) {
        hidden++;
        return;
    }
    if (shown++)
        intervals.push_back(ms(lastPresent));
    lastPresent = Clock::now();
    if (changed) {
        awaitingChange = false;
        clickTimes.push_back(ms(clickTime));
        fprintf(logFile, "CLICK n=%u submit_ms=%.2f\n",clickCount,clickTimes.back());
    }
}
} // namespace quickview
