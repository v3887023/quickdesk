//! 仅用于 QuickDesk 入口。按真实目标固定证书，隧道端口可以每次变化。
pub mod tls;
use anyhow::{Context, Result, ensure};
use sha2::{Digest, Sha256};
use std::{
    fs,
    io::{ErrorKind, Write},
    path::Path,
};

fn fingerprint(data: &[u8]) -> String {
    use std::fmt::Write as _;
    let mut out = String::with_capacity(64);
    for byte in Sha256::digest(data) {
        write!(&mut out, "{byte:02X}").expect("writing to String");
    }
    out
}

fn check(path: &Path, hash: &str, confirm: impl FnOnce() -> bool) -> Result<()> {
    match fs::read_to_string(path) {
        Ok(known) => ensure!(known == hash, "证书已变化"),
        Err(e) if e.kind() == ErrorKind::NotFound => {
            ensure!(confirm(), "未确认远程设备");
            fs::File::create_new(path)?.write_all(hash.as_bytes())?;
        }
        Err(e) => return Err(e.into()),
    }
    Ok(())
}

pub fn verify(der: &[u8]) -> Result<()> {
    let target = std::env::var("QUICKDESK_RDP_ENDPOINT")?;
    ensure!(
        !target.is_empty() && !target.chars().any(char::is_control),
        "目标无效"
    );
    let dir = match std::env::var_os("QUICKDESK_RDP_TRUST_DIR") {
        Some(path) => std::path::PathBuf::from(path),
        None => std::env::current_exe()?.with_file_name("rdp-trust"),
    };
    fs::create_dir_all(&dir).context("无法保存设备证书指纹")?;
    let file = dir.join(fingerprint(target.as_bytes()));
    let hash = fingerprint(der);
    let result = check(&file, &hash, || confirm(&target, &hash));
    if result.is_err() {
        println!("QUICKRDP_UNTRUSTED");
    }
    result
}

#[cfg(windows)]
fn confirm(target: &str, hash: &str) -> bool {
    use windows::{
        Win32::UI::WindowsAndMessaging::{
            IDYES, MB_DEFBUTTON2, MB_ICONWARNING, MB_YESNO, MessageBoxW,
        },
        core::{PCWSTR, w},
    };
    let message = format!(
        "首次连接 {target}\n\n请与远端核对 RDP 证书的 SHA-256 指纹。\n{}\n{}\n\n仅在指纹一致时选择“是”，信任此证书并继续登录。",
        &hash[..32],
        &hash[32..]
    );
    let wide: Vec<u16> = message.encode_utf16().chain([0]).collect();
    // SAFETY: 两个以 NUL 结尾的字符串的生命周期覆盖整个同步调用。
    unsafe {
        MessageBoxW(
            None,
            PCWSTR(wide.as_ptr()),
            w!("QuickRDP · 核对远程设备"),
            MB_YESNO | MB_ICONWARNING | MB_DEFBUTTON2,
        ) == IDYES
    }
}

#[cfg(not(windows))]
fn confirm(_: &str, _: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_confirm_once_and_never_replace_a_changed_pin() {
        let path = std::env::temp_dir().join(format!("rdp-pin-test-{}", std::process::id()));
        let hash = fingerprint(b"one");
        assert_eq!(hash.len(), 64);
        assert!(check(&path, &hash, || false).is_err());
        assert!(!path.exists());
        check(&path, &hash, || true).unwrap();
        check(&path, &hash, || panic!()).unwrap();
        assert!(check(&path, &fingerprint(b"two"), || panic!()).is_err());
        assert_eq!(fs::read_to_string(&path).unwrap(), hash);
        fs::remove_file(path).unwrap();
    }
}
