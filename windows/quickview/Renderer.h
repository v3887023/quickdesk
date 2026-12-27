#pragma once
#include "Viewer.h"
#include <d3d11_4.h>
#include <mfidl.h>
#include <wrl/client.h>

namespace quickview {
using Microsoft::WRL::ComPtr;
struct Picture {
    ComPtr<IMFSample> sample;
    UINT stride = 0, lines = 0;
    Time received{};
};

// 设备在解码线程启动前创建，窗口线程独占 immediate context 和交换链。
extern ComPtr<ID3D11Device> gpu;
extern D3D11_VIEWPORT viewport;
extern bool hasImage;
void initGpu();
void publish(Picture pic);
Picture takePicture();
void upload(Picture &pic);
void draw(bool fresh, bool capture = false);
} // namespace quickview
