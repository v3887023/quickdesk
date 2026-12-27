//! 信令注册的恢复策略。只重建注册通道，不取消仍健康的中继会话。
//! 主动停止通过同一个 CancellationToken 打断解析、注册和退避等待。
use super::host::{register_once, HostCallbacks, HostRuntimeState};
use crate::config::ServerConfig;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;
use tokio_util::sync::CancellationToken;

pub const HEARTBEAT: Duration = Duration::from_secs(18);
const INITIAL_DELAY: Duration = Duration::from_secs(2);
const MAX_DELAY: Duration = Duration::from_secs(60);

pub async fn maintain(
    config: impl Fn() -> ServerConfig,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: HostCallbacks,
) {
    retry_loop(config, shared, cancel, callbacks, HEARTBEAT, INITIAL_DELAY).await
}

async fn retry_loop(
    config: impl Fn() -> ServerConfig,
    shared: Arc<Mutex<HostRuntimeState>>,
    cancel: CancellationToken,
    callbacks: HostCallbacks,
    heartbeat: Duration,
    initial: Duration,
) {
    let span = crate::diagnostics::Span::new("registration");
    let mut delay = initial;
    loop {
        let started = Instant::now();
        let result = tokio::select! {
            biased;
            _ = cancel.cancelled() => { span.mark("cancelled"); return; },
            result = register_once(config(),shared.clone(),cancel.clone(),callbacks.clone(),heartbeat) => result,
        };
        let Err(error) = result else { return };
        if cancel.is_cancelled() {
            return;
        }
        // A session lasting longer than the initial acknowledgement deadline
        // has received at least one registration response during normal operation.
        if started.elapsed() >= heartbeat * 4 {
            delay = initial;
        }
        span.error("offline", &error);
        span.event("retry_wait", &[("delay_ms", delay.as_millis() as i64)]);
        (callbacks.on_status)(
            false,
            format!("信令离线，{} 秒后重试 · {error}", delay.as_secs()),
        );
        tokio::select! {
            _ = cancel.cancelled() => { span.mark("cancelled"); return; },
            _ = tokio::time::sleep(delay) => {}
        }
        delay = delay.saturating_mul(2).min(MAX_DELAY);
    }
}

#[cfg(test)]
mod tests;
