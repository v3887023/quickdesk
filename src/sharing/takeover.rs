//! A completed share can suggest a regular Windows login. It never grants login
//! rights. Only the paired viewer can check its original Windows session.
use crate::{
    config::{AppConfig, DeviceConfig},
    diagnostics::Span,
    protocol::{
        host::SHARE_HOST,
        tunnel::{login_forward, FramedPeerStream, PeerAuth},
    },
};
use anyhow::{ensure, Result};
use std::{
    ptr::null_mut,
    sync::Mutex,
    time::{Duration, Instant},
};
use windows_sys::Win32::System::RemoteDesktop::*;

#[derive(Clone, Debug, PartialEq)]
struct Desktop {
    id: u32,
    logon: i64,
    user: String,
    domain: String,
}

fn text(buf: &[u16]) -> String {
    String::from_utf16_lossy(&buf[..buf.iter().position(|c| *c == 0).unwrap_or(buf.len())])
}

fn inspect(id: u32) -> Option<(Desktop, WTS_CONNECTSTATE_CLASS, i64)> {
    let mut data = null_mut();
    let mut len = 0;
    // WTS owns the buffer. Copy the fixed-size record before freeing it.
    unsafe {
        if WTSQuerySessionInformationW(null_mut(), id, WTSSessionInfo, &mut data, &mut len) == 0
            || data.is_null()
        {
            return None;
        }
        let row = (len as usize >= std::mem::size_of::<WTSINFOW>())
            .then(|| data.cast::<WTSINFOW>().read_unaligned());
        WTSFreeMemory(data.cast());
        let row = row?;
        let user = text(&row.UserName);
        if user.is_empty() || row.LogonTime == 0 {
            return None;
        }
        Some((
            Desktop {
                id: row.SessionId,
                logon: row.LogonTime,
                user,
                domain: text(&row.Domain),
            },
            row.State,
            row.DisconnectTime,
        ))
    }
}

pub(super) struct Watch {
    desktop: Desktop,
    client: Vec<u8>,
    pub nonce: String,
}
struct Ended {
    watch: Watch,
    at: Instant,
    disconnected: i64,
}
// Only one share can own DESKTOP. Replace its previous prompt on a new grant.
static LAST: Mutex<Option<Ended>> = Mutex::new(None);
const TTL: Duration = Duration::from_secs(90);

impl Watch {
    pub fn begin(client: &[u8]) -> Option<Self> {
        *LAST.lock().unwrap() = None;
        let id = if super::background::in_service_session().ok()? {
            super::background::active_desktop().ok()?
        } else {
            WTS_CURRENT_SESSION
        };
        let (desktop, state, _) = inspect(id)?;
        (state == WTSActive).then(|| Self {
            desktop,
            client: client.into(),
            nonce: uuid::Uuid::new_v4().to_string(),
        })
    }

    pub async fn finish(self, span: &Span) {
        // Windows can signal the sharing control just before WTS changes state.
        for _ in 0..10 {
            let Some((current, state, disconnected)) = inspect(self.desktop.id) else {
                return;
            };
            if current != self.desktop {
                return;
            }
            if state == WTSDisconnected {
                *LAST.lock().unwrap() = Some(Ended {
                    watch: self,
                    at: Instant::now(),
                    disconnected,
                });
                span.mark("takeover_available");
                return;
            }
            tokio::time::sleep(Duration::from_millis(80)).await;
        }
    }
}

#[derive(Clone, PartialEq, prost::Message)]
struct Check {
    #[prost(string, tag = "1")]
    nonce: String,
    #[prost(bool, tag = "2")]
    confirm: bool,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Account {
    #[prost(string, tag = "1")]
    pub username: String,
    #[prost(string, tag = "2")]
    pub domain: String,
    #[prost(bool, tag = "3")]
    local: bool,
}

impl Ended {
    fn eligible(
        &self,
        client: &[u8],
        request: &Check,
        current: &(Desktop, WTS_CONNECTSTATE_CLASS, i64),
    ) -> bool {
        self.at.elapsed() < TTL
            && self.watch.client == client
            && self.watch.nonce == request.nonce
            && self.watch.desktop == current.0
            && current.1 == WTSDisconnected
            && current.2 == self.disconnected
    }
}

fn lookup(client: &[u8], request: &Check) -> Option<Account> {
    let mut slot = LAST.lock().unwrap();
    let ended = slot.as_ref()?;
    let desktop = &ended.watch.desktop;
    if ended.watch.client != client || ended.watch.nonce != request.nonce {
        return None;
    }
    let current = inspect(desktop.id)?;
    if !ended.eligible(client, request, &current) {
        *slot = None;
        return None;
    }
    let account = Account {
        username: desktop.user.clone(),
        domain: desktop.domain.clone(),
        local: desktop
            .domain
            .eq_ignore_ascii_case(&crate::config::get_computer_name()),
    };
    if request.confirm {
        *slot = None;
    }
    Some(account)
}

pub async fn reply(mut stream: FramedPeerStream, client: &[u8]) -> Result<()> {
    let Some(request) = stream.recv_proto::<Check>(Duration::from_secs(5)).await? else {
        return Ok(());
    };
    let mut account = lookup(client, &request);
    if !request.confirm && account.is_none() {
        tokio::time::sleep(Duration::from_millis(950)).await;
        account = lookup(client, &request);
    }
    stream.send_proto(&account.unwrap_or_default()).await
}

async fn query(
    cfg: &AppConfig,
    d: &DeviceConfig,
    span: &Span,
    nonce: &str,
    confirm: bool,
) -> Result<Account> {
    let auth = PeerAuth::TrustedKey {
        client_sk: crate::config::decode_key_32(&cfg.client_sk_b64)?,
        client_name: cfg.client_name.clone(),
        expected_peer_pk: Some(crate::config::decode_key_32(&d.peer_pk_b64)?),
    };
    let (mut stream, _) = login_forward(
        span,
        &cfg.server,
        &cfg.my_id,
        d.peer_id.trim(),
        &auth,
        (SHARE_HOST, 1),
        true,
    )
    .await?;
    stream
        .send_proto(&Check {
            nonce: nonce.into(),
            confirm,
        })
        .await?;
    Ok(stream
        .recv_proto::<Account>(Duration::from_secs(5))
        .await?
        .unwrap_or_default())
}

pub async fn prompt(
    cfg: &AppConfig,
    d: &DeviceConfig,
    span: &Span,
    nonce: &str,
    ui: &crate::commands::TakeoverUi,
) -> Result<Option<crate::rdp::Login>> {
    if nonce.is_empty() || d.remote_port != 3389 {
        return Ok(None);
    }
    let Ok(Ok(account)) =
        tokio::time::timeout(Duration::from_secs(8), query(cfg, d, span, nonce, false)).await
    else {
        span.mark("takeover_check_failed");
        return Ok(None);
    };
    if account.username.is_empty() {
        return Ok(None);
    }
    span.mark("takeover_prompt");
    let saved = crate::rdp::credentials::account(d)
        .ok()
        .flatten()
        .filter(|s| {
            s.username.eq_ignore_ascii_case(&account.username)
                && (s.domain.eq_ignore_ascii_case(&account.domain)
                    || (account.local && matches!(s.domain.as_str(), "" | ".")))
        });
    let (user, domain) = saved
        .as_ref()
        .map(|s| (&s.username, &s.domain))
        .unwrap_or((&account.username, &account.domain));
    let Some(login) = ui.ask(d, user, domain).await else {
        return Ok(None);
    };
    ensure!(
        login.matches_desktop(user, domain),
        "请用原桌面的 Windows 账号登录"
    );
    let latest = query(cfg, d, span, nonce, true).await?;
    ensure!(account == latest, "原会话已恢复、注销或接管请求已过期");
    span.mark("takeover_confirmed");
    Ok(Some(login))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_the_same_viewer_can_resume_the_same_disconnection() {
        let desktop = Desktop {
            id: 2,
            logon: 12,
            user: "user".into(),
            domain: "pc".into(),
        };
        let mut ended = Ended {
            watch: Watch {
                desktop: desktop.clone(),
                client: vec![1],
                nonce: "test".into(),
            },
            at: Instant::now(),
            disconnected: 45,
        };
        let mut request = Check {
            nonce: "test".into(),
            confirm: true,
        };
        let mut current = (desktop, WTSDisconnected, 45);
        assert!(ended.eligible(&[1], &request, &current));
        assert!(!ended.eligible(&[2], &request, &current));
        current.1 = WTSActive;
        assert!(!ended.eligible(&[1], &request, &current));
        current.1 = WTSDisconnected;
        current.2 += 1;
        assert!(!ended.eligible(&[1], &request, &current));
        current.2 -= 1;
        current.0.logon += 1;
        assert!(!ended.eligible(&[1], &request, &current));
        current.0.logon -= 1;
        request.nonce.clear();
        assert!(!ended.eligible(&[1], &request, &current));
        request.nonce = "test".into();
        ended.at -= TTL;
        assert!(!ended.eligible(&[1], &request, &current));
    }
}
