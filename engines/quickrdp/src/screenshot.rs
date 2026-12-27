//! 无窗口截图模式：连接 RDP 服务器，等待画面到达后保存为 PNG 并退出。
//! 用于快速验证连接、认证、图形解码链路，也便于在 CI 或脚本里做冒烟测试。

use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::Context as _;
use ironrdp::session::image::DecodedImage;
use tracing::info;

use crate::channels::{self, ChannelAttachments};
use crate::cli::Args;
use crate::connection::{self, ConnectionOptions};
use crate::session::{Session, SessionEvent};

/// 无窗口模式下单次读取的最长等待时间。
const READ_SLICE: Duration = Duration::from_millis(200);

pub fn run(args: &Args, output: &Path) -> anyhow::Result<()> {
    let options = ConnectionOptions::from_args(args)?;
    let (result, framed) = connection::connect(&options, |connector| {
        channels::attach(connector, &options, ChannelAttachments::basic())
    })
    .context("连接 RDP 服务器失败")?;
    info!(
        width = result.desktop_size.width,
        height = result.desktop_size.height,
        protocol = ?result.selected_protocol,
        "连接成功，等待画面"
    );
    let mut session = Session::new(result, framed);

    let mut deadline = Instant::now() + Duration::from_secs(args.first_frame_timeout_secs);
    let mut got_frame = false;

    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let wait = (deadline - now).min(READ_SLICE);
        session
            .set_read_timeout(Some(wait))
            .context("设置读取超时失败")?;

        let Some(outputs) = session.read_frame()? else {
            continue;
        };

        for event in session.handle_outputs(outputs, None)? {
            match event {
                SessionEvent::FrameUpdated { .. } if !got_frame => {
                    got_frame = true;
                    info!("收到首帧画面");
                    deadline = Instant::now() + Duration::from_secs(args.grace_secs);
                }
                SessionEvent::FrameUpdated { .. } => {}
                SessionEvent::LogonComplete { session_id } => {
                    info!(?session_id, "远程登录完成");
                }
                SessionEvent::Terminated { reason } => {
                    anyhow::bail!("会话被服务端终止: {reason}");
                }
                // 无窗口模式不渲染光标。
                SessionEvent::PointerDefault
                | SessionEvent::PointerHidden
                | SessionEvent::PointerBitmap(_) => {}
            }
        }
    }

    if !got_frame {
        anyhow::bail!(
            "在 {} 秒内没有收到任何画面更新",
            args.first_frame_timeout_secs
        );
    }

    save_png(session.image(), output)?;
    info!(path = %output.display(), "截图已保存");
    Ok(())
}

/// 把解码图像（`BgrX32`）保存为 PNG。
pub fn save_png(image: &DecodedImage, path: &Path) -> anyhow::Result<()> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("创建目录 {} 失败", parent.display()))?;
    }
    let width = u32::from(image.width());
    let height = u32::from(image.height());
    let data = image.data();

    // 源像素为 B、G、R、X 四个字节，PNG 需要 RGB 三字节。
    let mut rgb = Vec::with_capacity(data.len() / 4 * 3);
    for pixel in data.chunks_exact(4) {
        rgb.extend_from_slice(&[pixel[2], pixel[1], pixel[0]]);
    }

    let buffer = image::RgbImage::from_raw(width, height, rgb).context("构造图像缓冲失败")?;
    buffer
        .save(path)
        .with_context(|| format!("保存截图到 {} 失败", path.display()))?;
    Ok(())
}
