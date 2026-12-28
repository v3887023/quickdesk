//! QuickRDP：基于 IronRDP 协议栈的极简 RDP 客户端。
//!
//! 模块划分：
//! - [`cli`]：命令行参数。
//! - [`connection`]：连接配置、TCP/TLS 传输与 RDP 连接握手（含 NLA）。
//! - [`channels`]：可选通道装配（EGFX 图形管线、音频、剪贴板）。
//! - [`egfx`]：图形管线（AVC/H.264 硬件解码）。
//! - [`audio`]：远程音频播放（RDPSND）。
//! - [`clipboard`]：剪贴板同步（CLIPRDR）。
//! - [`screens`]：虚拟屏布局（分辨率、DPI 缩放、多显示器）。
//! - [`display`]：本机显示器探测（物理分辨率与 Windows 缩放比例，用于自动生成虚拟屏）。
//! - [`session`]：会话状态机封装（收帧、输入编码、输出事件处理）。
//! - [`input`]：winit 输入事件到 RDP 操作/扫描码的映射。
//! - [`hotkeys`]：Windows 低级键盘钩子，把 Win+R / Alt+Tab 等系统热键转发到远端。
//! - [`framebuffer`]：网络线程与界面线程共享的帧缓冲。
//! - [`resample`]：画面重采样（缩小面积平均、放大双线性、同尺寸拷贝）。
//! - [`font`]：界面文字光栅化（fontdue）。
//! - [`tabbar`]：多虚拟屏标签栏绘制与命中测试。
//! - [`app`]：窗口模式（winit + softbuffer）。
//! - [`screenshot`]：无窗口截图模式（用于验证与调试）。

#[cfg(target_os = "android")]
mod android;
#[cfg(all(test, not(target_os = "android")))]
#[path = "android/quickview_proto.rs"]
mod quickview_proto_tests;
#[cfg(not(target_os = "android"))]
pub mod app;
pub mod audio;
pub mod channels;
#[cfg(not(target_os = "android"))]
pub mod cli;
pub mod clipboard;
pub mod connection;
#[cfg(not(target_os = "android"))]
pub mod display;
pub mod egfx;
#[cfg(not(target_os = "android"))]
pub mod font;
pub mod framebuffer;
mod health;
#[cfg(not(target_os = "android"))]
pub mod hotkeys;
pub mod input;
pub mod resample;
pub mod screens;
#[cfg(not(target_os = "android"))]
pub mod screenshot;
pub mod session;
#[cfg(not(target_os = "android"))]
pub mod sidecar;
#[cfg(target_os = "android")]
pub mod sidecar {
    pub fn enabled() -> bool {
        false
    }
}
#[cfg(not(target_os = "android"))]
pub mod tabbar;
mod trust;
