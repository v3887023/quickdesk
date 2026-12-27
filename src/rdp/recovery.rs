//! 同一设备在同一组窗口里恢复。仅接受侧车明确标记的网络中断。
use super::live::valid_layout;
use anyhow::{ensure, Result};
use std::time::{Duration, Instant};

const BACKOFF: [u64; 5] = [1, 2, 4, 8, 15];
const STABLE: Duration = Duration::from_secs(60);

pub(super) enum Progress {
    Ready,
    PasswordNotSaved,
    Retrying(usize, usize),
}

#[derive(Default)]
pub(super) struct Recovery {
    pub layout: String,
    online_since: Option<Instant>,
    attempts: usize,
}

impl Recovery {
    pub fn confirmed(&mut self, layout: &str) -> Result<()> {
        ensure!(valid_layout(layout), "渲染进程返回的屏幕布局无效");
        self.layout = layout.to_owned();
        self.online_since = Some(Instant::now());
        Ok(())
    }

    pub fn next(&mut self) -> Result<(usize, usize, Duration)> {
        ensure!(!self.layout.is_empty(), "首次连接未能完成，请检查网络");
        // 防止线路抖动导致刚登录便断线、无限循环。
        if self
            .online_since
            .take()
            .is_some_and(|t| t.elapsed() >= STABLE)
        {
            self.attempts = 0;
        }
        let Some(&seconds) = BACKOFF.get(self.attempts) else {
            anyhow::bail!("网络未恢复，已停止自动重连，请稍后重新连接");
        };
        self.attempts += 1;
        Ok((self.attempts, BACKOFF.len(), Duration::from_secs(seconds)))
    }

    pub fn args(&self, mut args: Vec<String>) -> Vec<String> {
        if !self.layout.is_empty() {
            args.retain(|a| !a.starts_with("--screen="));
            args.extend(self.layout.split(',').map(|s| format!("--screen={s}")));
        }
        args
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn require_a_real_login_and_limit_flapping() {
        let mut r = Recovery::default();
        assert!(r.next().is_err());
        for (n, s) in BACKOFF.into_iter().enumerate() {
            r.confirmed("2560x1440@125").unwrap();
            assert_eq!(r.next().unwrap(), (n + 1, 5, Duration::from_secs(s)));
        }
        assert!(r.next().is_err());
        r.online_since = Some(Instant::now() - STABLE);
        assert_eq!(r.next().unwrap().0, 1);
    }
    #[test]
    fn restore_only_the_last_confirmed_layout() {
        let mut r = Recovery::default();
        let base = vec![
            "--port=3389".into(),
            "--screen=1920x1080@auto".into(),
            "--fullscreen".into(),
        ];
        assert_eq!(r.args(base.clone()), base);
        r.confirmed("2560x1440@125,1600x900@150").unwrap();
        assert!(r.confirmed("bad").is_err());
        assert_eq!(
            r.args(base),
            [
                "--port=3389",
                "--fullscreen",
                "--screen=2560x1440@125",
                "--screen=1600x900@150"
            ]
        );
    }
}
