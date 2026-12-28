//! 嵌入查看器在初始化子窗口后通过私有管道确认。独立查看器通过原生窗口确认。
use crate::workspace::SessionViews;
use anyhow::{bail, ensure, Context, Result};
use std::time::Duration;
use tokio::{
    io::{AsyncBufReadExt, AsyncReadExt, BufReader},
    process::Child,
    time::{sleep, timeout},
};
use windows_sys::Win32::Foundation::{HWND, LPARAM};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetClassNameW, GetWindowThreadProcessId, IsWindowVisible,
};
struct Viewer {
    pid: u32,
    found: bool,
}
unsafe extern "system" fn inspect(h: HWND, param: LPARAM) -> i32 {
    // SAFETY: EnumWindows 在本线程同步回调，指针只在枚举期间有效。
    let v = unsafe { &mut *(param as *mut Viewer) };
    let mut owner = 0;
    let mut name = [0u16; 32];
    unsafe {
        GetWindowThreadProcessId(h, &mut owner);
        if owner == v.pid && IsWindowVisible(h) != 0 {
            let n = GetClassNameW(h, name.as_mut_ptr(), name.len() as i32);
            if String::from_utf16_lossy(&name[..n as usize]) == "QuickView" {
                v.found = true;
                return 0;
            }
        }
    }
    1
}

pub(super) async fn wait_viewer(child: &mut Child) -> Result<()> {
    let mut viewer = Viewer {
        pid: child.id().context("查看器已退出")?,
        found: false,
    };
    for _ in 0..120 {
        ensure!(
            child.try_wait()?.is_none(),
            "Mac 查看器未收到画面，请检查录屏授权"
        );
        // SAFETY: inspect 只检查本次子进程的窗口，不切换焦点。
        unsafe {
            EnumWindows(Some(inspect), (&mut viewer as *mut Viewer) as isize);
        }
        if viewer.found {
            return Ok(());
        }
        sleep(Duration::from_millis(100)).await;
    }
    bail!("等待 Mac 画面超时")
}

fn ready(line: &str) -> bool {
    let Some(size) = line
        .strip_prefix("QUICKVIEW_READY ")
        .and_then(|v| v.strip_suffix('\n'))
    else {
        return false;
    };
    let Some((w, h)) = size.trim_end_matches('\r').split_once('x') else {
        return false;
    };
    [w, h].iter().all(|v| {
        v.bytes().all(|b| b.is_ascii_digit())
            && v.parse::<u32>()
                .is_ok_and(|n| (2..=8192).contains(&n) && n % 2 == 0)
    })
}

pub(super) async fn attach(
    child: &mut Child,
    tab: &mut SessionViews,
) -> Result<Option<(BufReader<tokio::process::ChildStdout>, u32, u32)>> {
    let mut line = String::new();
    let pipe = child.stdout.take().context("缺少 Mac 窗口状态管道")?;
    let mut reader = BufReader::new(pipe);
    timeout(Duration::from_secs(14), async {
        let mut limited = (&mut reader).take(64);
        limited.read_line(&mut line).await
    })
    .await
    .context("等待 Mac 画面超时")??;
    ensure!(ready(&line), "Mac 查看器没有就绪，请检查连接和权限");
    let (w, h) = line
        .strip_prefix("QUICKVIEW_READY ")
        .and_then(|s| s.trim().split_once('x'))
        .and_then(|(ws, hs)| Some((ws.parse::<u32>().ok()?, hs.parse::<u32>().ok()?)))
        .unwrap_or((0, 0));
    // 工作区还会校验该 PID 和面板的父子关系。Mac 暂不接受 RDP 布局指令。
    if !tab
        .present(child.id().context("Mac 查看器已退出")?, String::new())
        .await?
    {
        return Ok(None);
    }
    Ok(Some((reader, w, h)))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn requires_one_bounded_ready_record() {
        for s in [
            "QUICKVIEW_READY 1920x1080\n",
            "QUICKVIEW_READY 2560x1440\r\n",
        ] {
            assert!(ready(s))
        }
        for s in [
            "",
            "QUICKRDP_READY 1920x1080\n",
            "QUICKVIEW_READY 0x1080\n",
            "QUICKVIEW_READY 20000x1080\n",
            "QUICKVIEW_READY 1920x1079\n",
            "QUICKVIEW_READY 1920x1080",
            "QUICKVIEW_READY 1920x1080 extra\n",
        ] {
            assert!(!ready(s))
        }
    }
}
