//! 只管理本次连接创建的客户端。取消 future 会同时回收对应的子进程。
use super::{
    live::End,
    mstsc_args, quickrdp_args,
    recovery::{Progress, Recovery},
    AppConfig, Client, DeviceConfig, Login,
};
use crate::diagnostics::Span;
use anyhow::{bail, ensure, Context, Result};
use std::{path::PathBuf, process::Stdio, time::Duration};
use tokio::{
    io::{AsyncBufReadExt, AsyncWriteExt, BufReader},
    process::Command,
    sync::mpsc::UnboundedSender,
    time::timeout,
};

fn endpoint(device: &DeviceConfig) -> String {
    if device.auth_mode == "lan" {
        format!("{}:{}", device.peer_id, device.remote_port)
    } else {
        let host = device.remote_host.trim();
        let host = if host.is_empty() { "127.0.0.1" } else { host };
        format!("设备 {} / {}:{}", device.peer_id, host, device.remote_port)
    }
}

fn mstsc(cfg: &AppConfig, d: &DeviceConfig, host: &str, port: u16) -> Result<Command> {
    let root = std::env::var_os("SystemRoot").context("无法确定 Windows 安装目录")?;
    let mut cmd = Command::new(PathBuf::from(root).join("System32").join("mstsc.exe"));
    cmd.args(mstsc_args(host, port, d));
    if crate::edition::DEV {
        cmd.arg("/prompt");
    } else {
        let _ = crate::platform::apply_mstsc_options(crate::platform::RdpClientOptions {
            hide_bar: cfg.hide_rdp_bar,
            audio_mode: cfg.rdp_audio_mode,
            redirect_clipboard: cfg.rdp_redirect_clipboard,
        });
    }
    Ok(cmd)
}

fn quickrdp(
    cfg: &AppConfig,
    d: &DeviceConfig,
    host: &str,
    port: u16,
    login: &Login,
    recovery: &Recovery,
) -> Result<Command> {
    let exe = crate::desktop_components::executable(crate::desktop_components::Component::Rdp)?;
    ensure!(
        exe.is_file(),
        "缺少同目录的 quickrdp.exe，请重新构建或改用系统 RDP"
    );
    let mut cmd = Command::new(exe);
    cmd.env_remove("QUICKDESK_LINUX_RDP");
    if d.os == "linux" {
        cmd.env("QUICKDESK_LINUX_RDP", "1");
    }
    cmd.env_remove("QUICKDESK_CLIPBOARD_SCOPE");
    cmd.env(
        "QUICKDESK_RDP_TRUST_DIR",
        std::env::current_exe()?.with_file_name("rdp-trust"),
    );
    if crate::workspace::tauri_active() || (crate::edition::DEV && login.clipboard) {
        cmd.env("QUICKDESK_CLIPBOARD_SCOPE", "workspace");
    }
    cmd.args(recovery.args(quickrdp_args(host, port, d, login, cfg)?))
        .env("QUICKDESK_RDP_SIDECAR", "1")
        .env("QUICKDESK_RDP_ENDPOINT", endpoint(d))
        .env_remove("QUICKDESK_VIEW_PARENT")
        .env_remove("RDP_PASSWORD")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW 仅隐藏控制台
    Ok(cmd)
}

fn exited(span: &Span, pid: u32, status: std::process::ExitStatus) -> bool {
    span.event(
        "child_exit",
        &[
            ("child_pid", pid.into()),
            ("code", status.code().unwrap_or(-1).into()),
        ],
    );
    status.success()
}

pub(super) async fn run(
    cfg: &AppConfig,
    d: &DeviceConfig,
    host: &str,
    port: u16,
    login: Login,
    progress: UnboundedSender<Progress>,
    span: &Span,
) -> Result<()> {
    if login.client == Client::Mstsc {
        let mut child = mstsc(cfg, d, host, port)?
            .kill_on_drop(true)
            .spawn()
            .context("启动系统远程桌面失败")?;
        let _ = progress.send(Progress::Ready);
        let pid = child.id().unwrap_or_default();
        span.event("mstsc_started", &[("child_pid", pid.into())]);
        exited(span, pid, child.wait().await?);
        return Ok(());
    }
    let display = super::Display::resolve(d);
    let mut view =
        crate::workspace::SessionViews::open(&d.id, &d.name, display.screens, display.fullscreen)
            .await?;
    let mut recovery = Recovery::default();
    let mut login = login;
    let allow = crate::workspace::supports_recovery();
    loop {
        let since = std::time::Instant::now();
        let mut command = quickrdp(cfg, d, host, port, &login, &recovery)?;
        command
            .env("QUICKDESK_TAB_PARENT", view.panel_list())
            .env("QUICKDESK_TAB_OWNER", view.owner.to_string());
        let mut child = command
            .kill_on_drop(true)
            .spawn()
            .context("启动 QuickRDP 失败")?;
        let pid = child.id().context("QuickRDP PID")?;
        span.event("child_start", &[("child_pid", pid.into())]);
        if let Some(stream) = child.stderr.take() {
            tokio::spawn(super::telemetry::drain(stream, span.clone(), pid));
        }
        let mut pipe = child.stdin.take().context("无法打开 QuickRDP 登录管道")?;
        pipe.write_u32_le(login.password.len().try_into()?).await?;
        pipe.write_all(login.password.as_bytes())
            .await
            .context("无法提交本次登录")?;

        let mut lines =
            BufReader::new(child.stdout.take().context("无法读取 QuickRDP 状态")?).lines();

        if !allow && !login.remember_password {
            use zeroize::Zeroize;
            login.password.zeroize();
        }
        let limit = if recovery.layout.is_empty() { 90 } else { 25 };
        let signal = tokio::select! {
            biased;
            closed=view.wait_closed()=>{span.mark("view_closed");return closed},
            line=timeout(Duration::from_secs(limit),lines.next_line())=>line.inspect_err(|_|span.mark("login_timeout")).context("等待 QuickRDP 登录超时")??,
        };
        let end = match signal.as_deref() {
            Some("QUICKRDP_NETWORK") => End::Network,
            Some("QUICKRDP_UNTRUSTED") => {
                span.mark("untrusted");
                bail!("证书未确认、已变化或无法保存，请核对远端 RDP 证书")
            }
            Some(line) if line.starts_with("QUICKRDP_READY ") => {
                let layout = line.trim_start_matches("QUICKRDP_READY ");
                recovery.confirmed(layout)?;
                span.event(
                    "login_ready",
                    &[
                        ("child_pid", pid.into()),
                        ("login_ms", since.elapsed().as_millis() as i64),
                    ],
                );
                if !view
                    .present(child.id().context("QuickRDP 已退出")?, layout.into())
                    .await?
                {
                    span.mark("view_closed");
                    return Ok(());
                }
                let mut ready = Progress::Ready;
                if std::mem::take(&mut login.remember_password) {
                    #[cfg(windows)]
                    if super::credentials::save(d, &login).is_err() {
                        span.mark("credential_save_failed");
                        ready = Progress::PasswordNotSaved;
                    }
                    if !allow {
                        use zeroize::Zeroize;
                        login.password.zeroize();
                    }
                }
                let _ = progress.send(ready);
                // stdout 有序给出最后的断线原因。先 wait 会丢掉已到达管道的尾行。
                super::live::monitor(&mut view, &mut pipe, &mut lines, &mut recovery.layout).await?
            }
            None if exited(span, pid, child.wait().await?) => return Ok(()),
            _ => bail!("QuickRDP 未完成登录，请检查网络、登录账号及远程桌面权限"),
        };
        match end {
            End::Closed => {
                span.mark("view_closed");
                return Ok(());
            }
            End::Eof => {
                ensure!(
                    exited(span, pid, child.wait().await?),
                    "QuickRDP 会话异常结束"
                );
                return Ok(());
            }
            End::Network => {
                span.event(
                    "network_lost",
                    &[
                        ("child_pid", pid.into()),
                        ("recovery_enabled", allow as i64),
                    ],
                );
                ensure!(allow, "网络连接中断");
            }
        }
        let (attempt, limit, delay) = recovery.next().inspect_err(|_| {
            span.mark(if recovery.layout.is_empty() {
                "initial_login_failed"
            } else {
                "retries_exhausted"
            })
        })?;
        span.event(
            "retry",
            &[
                ("attempt", attempt as i64),
                ("limit", limit as i64),
                ("delay_ms", delay.as_millis() as i64),
            ],
        );
        view.recovering(attempt, limit)?;
        let _ = progress.send(Progress::Retrying(attempt, limit));
        // 先等旧窗口释放，避免同一面板短时间拥有两代渲染进程。
        tokio::select! {
            biased;
            closed=view.wait_closed()=>{span.mark("view_closed");return closed},
            reaped=async {
                match timeout(Duration::from_secs(2),child.wait()).await{
                    Ok(status)=>{exited(span,pid,status?);}
                    Err(_)=>{span.event("child_kill_timeout",&[("child_pid",pid.into())]);child.kill().await?;},
                }
                tokio::time::sleep(delay).await;
                Ok::<_,std::io::Error>(())
            }=>reaped?,
        }
    }
}
