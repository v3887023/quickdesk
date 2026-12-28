//! 一台设备的 RDP 客户端和可选隧道共用一个取消令牌。
use super::{normalize, process, recovery::Progress, AppConfig, Client, DeviceConfig, Login};
use crate::diagnostics::Span;
use crate::launcher::{forward_device, ActiveTunnel, ConnPhase, Notify, TunnelMap};
use crate::protocol::tunnel::ForwardEvent;
use anyhow::{bail, ensure, Result};
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

pub struct Session {
    tunnels: TunnelMap,
    id: String,
    pub(crate) active: Arc<ActiveTunnel>,
}

impl Session {
    // 先占位再启动任务，让用户可以立即取消，也避免双击时启动两个客户端。
    pub fn reserve(tunnels: &TunnelMap, id: &str) -> Result<Self> {
        let mut map = tunnels.lock().unwrap();
        ensure!(!map.contains_key(id), "此设备已有连接，请先断开");
        let active = Arc::new(ActiveTunnel {
            cancel: CancellationToken::new(),
        });
        map.insert(id.to_owned(), active.clone());
        Ok(Self {
            tunnels: tunnels.clone(),
            id: id.to_owned(),
            active,
        })
    }

    pub async fn run(
        self,
        cfg: AppConfig,
        mut d: DeviceConfig,
        once: Option<Login>,
        notify: Notify,
        takeover: Option<crate::commands::TakeoverUi>,
    ) {
        let span = Span::new(if d.mode == "quickview" {
            "quickview"
        } else {
            "rdp"
        });
        span.mark("start");
        let result = tokio::select! {
            biased;
            _=self.active.cancel.cancelled()=>{span.mark("cancelled");return},
            result=async {
                #[cfg(windows)]
                if let Some(ui) = takeover {
                    let nonce=crate::sharing::join(&cfg,&d,&notify,&span).await?;
                    if nonce.is_empty(){return Ok(());}
                    notify(d.id.clone(),"正在核对原会话".into(),ConnPhase::Connecting,None);
                    let Some(login)=crate::sharing::takeover::prompt(&cfg,&d,&span,&nonce,&ui).await? else{return Ok(())};
                    notify(d.id.clone(),"正在接管桌面".into(),ConnPhase::Connecting,None);
                    d.force_relay=true;
                    if d.rdp_preset=="multimon" {d.rdp_preset="1080p_window".into();}
                    return self.connect(&cfg,&mut d,Some(login),&notify,&span).await;
                }
                self.connect(&cfg,&mut d,once,&notify,&span).await
            }=>result,
        };
        match &result {
            Ok(()) => span.mark("closed"),
            Err(e) => span.error("failed", e),
        }
        let message = match result {
            Ok(()) => "远程桌面已关闭".into(),
            Err(e) if e.to_string().starts_with("连接失败") => e.to_string(),
            Err(e) => format!("连接失败: {e:#}"),
        };
        if !self.active.cancel.is_cancelled() {
            notify(self.id.clone(), message, ConnPhase::Idle, None);
        }
    }

    async fn connect(
        &self,
        cfg: &AppConfig,
        d: &mut DeviceConfig,
        once: Option<Login>,
        notify: &Notify,
        span: &Span,
    ) -> Result<()> {
        normalize(d)?;
        #[cfg(all(windows, any(feature = "dev-instance", feature = "desktop-release")))]
        if d.mode == "quickview" {
            ensure!(once.is_none(), "Mac 直连不接受 RDP 登录信息");
            #[cfg(feature = "dev-instance")]
            ensure!(!crate::preview::active(), "预览包不支持 Mac 直连");
            return crate::quickview::run(cfg, d, self.active.cancel.clone(), notify, span).await;
        }
        let login = Login::resolve(d, once)?;
        let client = login.client;
        let (tx, mut events) = mpsc::unbounded_channel();
        let lan = d.auth_mode == "lan";
        span.event(
            "client",
            &[
                ("lan", lan as i64),
                ("mstsc", (client == Client::Mstsc) as i64),
            ],
        );
        let (host, port) = if lan {
            (d.peer_id.clone(), u16::try_from(d.remote_port)?)
        } else {
            forward_device(cfg, d, self.active.cancel.clone(), move |event| {
                let _ = tx.send(event);
            })
            .await?
        };
        let (signal, mut ready) = mpsc::unbounded_channel();
        if !lan {
            span.event("tunnel", &[("local_port", port.into())]);
        }
        let client_task = process::run(cfg, d, &host, port, login, signal, span);
        tokio::pin!(client_task);
        let mut route = lan.then(|| "LAN".to_string());
        let mut started = false;
        let mut retrying = false;
        let mut password_not_saved = false;
        loop {
            tokio::select! {
                biased;
                Some(event) = events.recv() => match event {
                    ForwardEvent::Connected(mode) => {span.mark("tunnel_connected");route = Some(mode.into());},
                    // 转发失败也会关闭本地 TCP。侧车在协商阶段收到断流，沿用同一重试预算。
                    ForwardEvent::Failed { transient: true, .. } if retrying => {span.mark("tunnel_retry_failed");continue},
                    ForwardEvent::Failed { message, transient } => {span.event("tunnel_failed",&[("transient",transient as i64)]);bail!("{message}")},
                },
                Some(progress)=ready.recv()=>match progress{
                    Progress::Ready=>{started=true;retrying=false;},
                    Progress::PasswordNotSaved=>{started=true;retrying=false;password_not_saved=true;},
                    Progress::Retrying(n,limit)=>{
                        started=false;retrying=true;
                        if !lan{route=None;}
                        notify(self.id.clone(),format!("正在重连 {n}/{limit}"),ConnPhase::Connecting,None);
                    }
                },
                result=&mut client_task=>return result,
            }
            if let Some(route) = &route {
                if started {
                    let (label, msg) = match client {
                        Client::Mstsc => ("mstsc", "已启动系统远程桌面"),
                        Client::QuickRdp if std::mem::take(&mut password_not_saved) => {
                            ("QuickRDP", "QuickRDP 已登录，但 Windows 未保存密码")
                        }
                        Client::QuickRdp => ("QuickRDP", "QuickRDP 已登录"),
                    };
                    notify(
                        self.id.clone(),
                        msg.into(),
                        ConnPhase::Connected,
                        Some(format!("{route} · {label}")),
                    );
                }
            }
        }
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.active.cancel.cancel();
        let mut map = self.tunnels.lock().unwrap();
        // 旧任务迟到的退出通知不能移除重连后的新会话。
        if map
            .get(&self.id)
            .is_some_and(|v| Arc::ptr_eq(v, &self.active))
        {
            map.remove(&self.id);
        }
    }
}
