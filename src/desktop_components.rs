use anyhow::Result;
use std::path::PathBuf;

pub enum Component {
    Rdp,
    #[cfg(windows)]
    Share,
    #[cfg(all(windows, any(feature = "dev-instance", feature = "desktop-release")))]
    QuickView,
    #[cfg(windows)]
    QuickViewHost,
}

pub fn executable(component: Component) -> Result<PathBuf> {
    let relative = match component {
        Component::Rdp => "quickrdp.exe",
        #[cfg(windows)]
        Component::Share => "QuickDeskShare.exe",
        #[cfg(all(windows, any(feature = "dev-instance", feature = "desktop-release")))]
        Component::QuickView => "QuickViewCursor.exe",
        #[cfg(windows)]
        Component::QuickViewHost => "QuickViewHost.exe",
    };
    #[cfg(all(windows, feature = "desktop-release", not(feature = "dev-instance")))]
    {
        let bytes: &[u8] = match component {
            Component::Rdp => include_bytes!(env!("QUICKDESK_PACKAGED_RDP")),
            Component::Share => include_bytes!(env!("QUICKDESK_PACKAGED_SHARE")),
            Component::QuickView => include_bytes!(env!("QUICKDESK_PACKAGED_QUICKVIEW")),
            Component::QuickViewHost => include_bytes!(env!("QUICKDESK_PACKAGED_QUICKVIEW_HOST")),
        };
        embedded::materialize("LOCALAPPDATA", relative, bytes)
    }
    #[cfg(not(all(windows, feature = "desktop-release", not(feature = "dev-instance"))))]
    {
        Ok(std::env::current_exe()?.with_file_name("").join(relative))
    }
}

#[cfg(all(windows, feature = "desktop-release", not(feature = "dev-instance")))]
pub fn session_helper() -> Result<PathBuf> {
    // SYSTEM's profile is not readable by a standard interactive user.
    embedded::materialize(
        "ProgramFiles",
        "QuickDeskShare.exe",
        include_bytes!(env!("QUICKDESK_PACKAGED_SHARE")),
    )
}

#[cfg(all(
    windows,
    any(not(feature = "desktop-release"), feature = "dev-instance")
))]
pub fn session_helper() -> Result<PathBuf> {
    executable(Component::Share)
}

#[cfg(all(windows, feature = "desktop-release", not(feature = "dev-instance")))]
mod embedded {
    use anyhow::{ensure, Context, Result};
    use sha2::{Digest, Sha256};
    use std::{fs, io::Write, path::PathBuf, sync::Mutex};

    static EXTRACT: Mutex<()> = Mutex::new(());

    pub fn materialize(root: &str, relative: &str, bytes: &[u8]) -> Result<PathBuf> {
        let _guard = EXTRACT.lock().expect("desktop component extraction lock");
        let digest = Sha256::digest(bytes);
        let base = PathBuf::from(std::env::var_os(root).context("找不到组件目录")?)
            .join("QuickDesk")
            .join("components")
            .join(format!("{digest:x}"));
        let path = base.join(relative);
        if path.exists() {
            verify(&path, digest.as_slice())?;
            return Ok(path);
        }
        fs::create_dir_all(path.parent().context("无效的组件目录")?)?;
        let stage = path.with_extension(format!("{}.tmp", std::process::id()));
        {
            let mut output = fs::OpenOptions::new()
                .create_new(true)
                .write(true)
                .open(&stage)?;
            output.write_all(bytes)?;
            output.sync_all()?;
        }
        if let Err(error) = fs::rename(&stage, &path) {
            let _ = fs::remove_file(stage);
            if !path.is_file() {
                return Err(error).context("无法安装桌面组件");
            }
            verify(&path, digest.as_slice())?;
        }
        Ok(path)
    }

    fn verify(path: &std::path::Path, expected: &[u8]) -> Result<()> {
        let mut file = fs::File::open(path)?;
        let mut hash = Sha256::new();
        std::io::copy(&mut file, &mut hash)?;
        ensure!(
            hash.finalize().as_slice() == expected,
            "桌面组件完整性校验失败"
        );
        Ok(())
    }
}
