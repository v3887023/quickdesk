//! One prompt per live share. Snapshots expose display fields, never a password
//! or the private host-side check. Closing the dialog drops the reply channel.
use super::{emit_state_and_tray, show_main_window_impl, AppBackend};
use crate::{config::DeviceConfig, rdp::Login};
use std::{sync::Arc, time::Duration};
use tauri::{AppHandle, State};
use tokio::sync::oneshot;

#[derive(Clone, Debug, serde::Serialize)]
pub struct TakeoverPrompt {
    id: String,
    device: String,
    username: String,
    domain: String,
}
pub struct Pending {
    pub prompt: TakeoverPrompt,
    reply: oneshot::Sender<Login>,
}

pub struct TakeoverUi {
    pub app: AppHandle,
    pub backend: Arc<AppBackend>,
}

struct Cleanup<'a>(&'a TakeoverUi, String);
impl Drop for Cleanup<'_> {
    fn drop(&mut self) {
        self.0
            .backend
            .takeovers
            .lock()
            .unwrap()
            .retain(|p| p.prompt.id != self.1);
        emit_state_and_tray(&self.0.app, &self.0.backend);
    }
}
impl TakeoverUi {
    pub async fn ask(&self, d: &DeviceConfig, username: &str, domain: &str) -> Option<Login> {
        let (tx, rx) = oneshot::channel();
        let id = uuid::Uuid::new_v4().to_string();
        let _cleanup = Cleanup(self, id.clone());
        self.backend.takeovers.lock().unwrap().push(Pending {
            prompt: TakeoverPrompt {
                id,
                device: d.id.clone(),
                username: username.into(),
                domain: domain.into(),
            },
            reply: tx,
        });
        show_main_window_impl(&self.app, &self.backend);
        emit_state_and_tray(&self.app, &self.backend);
        tokio::time::timeout(Duration::from_secs(60), rx)
            .await
            .ok()?
            .ok()
    }
}

#[tauri::command]
pub fn answer_takeover(
    backend: State<'_, Arc<AppBackend>>,
    id: String,
    rdp: Option<Login>,
) -> Result<(), String> {
    let mut list = backend.takeovers.lock().unwrap();
    let index = list
        .iter()
        .position(|p| p.prompt.id == id)
        .ok_or("接管请求已结束")?;
    let pending = list.remove(index);
    drop(list);
    if let Some(login) = rdp {
        pending.reply.send(login).map_err(|_| "接管请求已结束")?;
    }
    Ok(())
}
