use std::env;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

pub fn canonical_install_dir() -> Option<PathBuf> {
    env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join("QuickDesk"))
}

pub fn canonical_exe_path() -> Option<PathBuf> {
    canonical_install_dir().map(|dir| dir.join("quickdesk.exe"))
}

fn normalized_path(path: &Path) -> String {
    let path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    if let Some(unc) = path.strip_prefix(r"\\?\unc\") {
        format!(r"\\{unc}")
    } else {
        path.strip_prefix(r"\\?\").unwrap_or(&path).to_owned()
    }
}

pub fn paths_equal_ignore_case(a: &Path, b: &Path) -> bool {
    normalized_path(a) == normalized_path(b)
}

pub fn write_utf8_bom_file(path: &Path, content: &str) -> io::Result<()> {
    fs::write(path, format!("\u{feff}{content}"))
}

pub fn parse_version_tuple(s: &str) -> (u16, u16, u16, u16) {
    let mut parts = s
        .trim()
        .trim_start_matches(['v', 'V'])
        .split(['-', '+'])
        .next()
        .unwrap_or_default()
        .split('.')
        .map(|part| part.trim().parse().unwrap_or(0));
    std::array::from_fn::<_, 4, _>(|_| parts.next().unwrap_or(0)).into()
}

#[cfg(windows)]
pub fn read_pe_file_version(path: &Path) -> Option<(u16, u16, u16, u16)> {
    use std::ffi::c_void;
    use std::os::windows::ffi::OsStrExt;

    #[repr(C)]
    struct VsFixedFileInfo {
        signature: u32,
        struct_version: u32,
        file_version_ms: u32,
        file_version_ls: u32,
        remaining_fields: [u32; 9],
    }

    #[link(name = "version")]
    extern "system" {
        fn GetFileVersionInfoSizeW(file: *const u16, handle: *mut u32) -> u32;
        fn GetFileVersionInfoW(file: *const u16, handle: u32, len: u32, data: *mut c_void) -> i32;
        fn VerQueryValueW(
            block: *const c_void,
            key: *const u16,
            value: *mut *mut c_void,
            len: *mut u32,
        ) -> i32;
    }

    let file: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    // The root query returns a pointer into data. Copy it before dropping the buffer.
    unsafe {
        let size = GetFileVersionInfoSizeW(file.as_ptr(), std::ptr::null_mut());
        if size == 0 {
            return None;
        }
        let mut data = vec![0u8; size as usize];
        if GetFileVersionInfoW(file.as_ptr(), 0, size, data.as_mut_ptr().cast()) == 0 {
            return None;
        }
        let mut ptr = std::ptr::null_mut();
        let mut len = 0;
        if VerQueryValueW(
            data.as_ptr().cast(),
            [b'\\' as u16, 0].as_ptr(),
            &mut ptr,
            &mut len,
        ) == 0
            || ptr.is_null()
            || (len as usize) < std::mem::size_of::<VsFixedFileInfo>()
        {
            return None;
        }
        let info = ptr.cast::<VsFixedFileInfo>().read_unaligned();
        if info.signature != 0xfeef04bd {
            return None;
        }
        let (ms, ls) = (info.file_version_ms, info.file_version_ls);
        Some(((ms >> 16) as u16, ms as u16, (ls >> 16) as u16, ls as u16))
    }
}

fn is_target_build(exe: &Path) -> bool {
    let path = normalized_path(exe);
    path.contains(r"\target\debug\") || path.contains(r"\target\release\")
}

fn is_portable(exe: &Path, args: &[String]) -> bool {
    args.iter().any(|s| s == "--portable")
        || env::var_os("QUICKDESK_PORTABLE").as_deref() == Some("1".as_ref())
        || exe.with_file_name("portable.flag").exists()
}

pub fn should_skip_canonical_bootstrap(current_exe: &Path, args: &[String]) -> bool {
    let force = args.iter().any(|s| s == "--force-install");
    (!force && (cfg!(debug_assertions) || is_target_build(current_exe)))
        || args.iter().any(|s| {
            matches!(
                s.as_str(),
                "--agent" | "--check-online" | "--self-test-e2e" | "--pair" | "--no-redirect"
            )
        })
        || is_portable(current_exe, args)
        || canonical_exe_path().is_some_and(|exe| paths_equal_ignore_case(current_exe, &exe))
}

pub fn is_installed_mode(exe: &Path) -> bool {
    cfg!(windows)
        && !cfg!(debug_assertions)
        && !is_target_build(exe)
        && !is_portable(exe, &env::args().collect::<Vec<_>>())
}

pub fn expected_autostart_exe() -> io::Result<PathBuf> {
    let current = env::current_exe()?;
    if is_installed_mode(&current) {
        if let Some(exe) = canonical_exe_path().filter(|p| p.is_file()) {
            return Ok(exe);
        }
    }
    Ok(current)
}

#[cfg(windows)]
fn migrate_config(source_dir: &Path, install_dir: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    #[link(name = "kernel32")]
    extern "system" {
        fn CopyFileW(source: *const u16, target: *const u16, fail_if_exists: i32) -> i32;
    }

    let source = source_dir.join("quickdesk.json");
    let target = install_dir.join("quickdesk.json");
    if target.try_exists()? || !source.try_exists()? {
        return Ok(());
    }
    // FailIfExists also protects a configuration created by a concurrent launch.
    let from: Vec<_> = source.as_os_str().encode_wide().chain([0]).collect();
    let to: Vec<_> = target.as_os_str().encode_wide().chain([0]).collect();
    if unsafe { CopyFileW(from.as_ptr(), to.as_ptr(), 1) } == 0 {
        let err = io::Error::last_os_error();
        if err.kind() != io::ErrorKind::AlreadyExists {
            return Err(err);
        }
    }
    Ok(())
}

#[cfg(windows)]
pub fn hidden_powershell(script: &Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let mut cmd = std::process::Command::new("powershell.exe");
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-ExecutionPolicy",
        "Bypass",
        "-File",
    ])
    .arg(script)
    .creation_flags(CREATE_NO_WINDOW);
    cmd
}

#[cfg(windows)]
pub fn ensure_start_menu_shortcut(exe: &Path, refresh: bool) -> anyhow::Result<()> {
    use anyhow::Context;
    if !canonical_exe_path().is_some_and(|path| paths_equal_ignore_case(exe, &path)) {
        return Ok(());
    }
    let link = PathBuf::from(env::var_os("APPDATA").context("找不到 APPDATA")?)
        .join(r"Microsoft\Windows\Start Menu\Programs\QuickDesk.lnk");
    if !refresh && link.is_file() {
        return Ok(());
    }
    fs::create_dir_all(link.parent().unwrap())?;
    let script = env::temp_dir().join(format!("quickdesk_link_{}.ps1", uuid::Uuid::new_v4()));
    write_utf8_bom_file(
        &script,
        r#"
$ErrorActionPreference = 'Stop'
$link = (New-Object -ComObject WScript.Shell).CreateShortcut($env:QD_LINK_PATH)
$link.TargetPath = $env:QD_LINK_EXE
$link.WorkingDirectory = [IO.Path]::GetDirectoryName($env:QD_LINK_EXE)
$link.Arguments = ''
$link.Save()
"#,
    )?;
    let status = hidden_powershell(&script)
        .env("QD_LINK_PATH", link)
        .env("QD_LINK_EXE", exe)
        .status();
    let _ = fs::remove_file(script);
    anyhow::ensure!(status?.success(), "创建开始菜单快捷方式失败");
    Ok(())
}

fn forwarded_args(args: &[String]) -> Vec<String> {
    args.iter()
        .skip(1)
        .filter(|arg| *arg != "--force-install")
        .cloned()
        .collect()
}

#[cfg(windows)]
fn bootstrap(current: &Path, canonical: &Path, args: &[String]) -> anyhow::Result<()> {
    use anyhow::Context;
    let dir = canonical.parent().context("无法定位安装目录")?;
    fs::create_dir_all(dir).context("创建 QuickDesk 安装目录失败")?;
    migrate_config(current.parent().context("无法定位原程序目录")?, dir)
        .context("复制 quickdesk.json 失败")?;

    let force = args.iter().any(|s| s == "--force-install");
    let current_ver = read_pe_file_version(current)
        .unwrap_or_else(|| parse_version_tuple(crate::updater::current_version()));
    let upgrade = force
        || !canonical.try_exists()?
        || current_ver > read_pe_file_version(canonical).unwrap_or_default();
    let args = forwarded_args(args);
    let mut staged = None;
    let mut staged_elevated = None;
    if upgrade {
        if let Err(err) = fs::copy(current, canonical) {
            if !canonical.is_file() && err.kind() != io::ErrorKind::PermissionDenied {
                return Err(err).context("复制 QuickDesk 失败");
            }
            let new = dir.join("quickdesk.exe.new");
            match fs::copy(current, &new) {
                Ok(_) => staged = Some(new),
                Err(stage_err) if stage_err.kind() == io::ErrorKind::PermissionDenied => {
                    let temp_new =
                        env::temp_dir().join(format!("quickdesk_staged_{}.exe", uuid::Uuid::new_v4()));
                    fs::copy(current, &temp_new).context("暂存 QuickDesk 更新失败")?;
                    staged_elevated = Some(temp_new);
                }
                Err(stage_err) => return Err(stage_err).context("暂存 QuickDesk 更新失败"),
            }
        }
        crate::platform::sync_user_autostart_to(canonical);
    }
    let _ = ensure_start_menu_shortcut(canonical, upgrade);
    if let Some(new) = staged_elevated {
        return crate::updater::spawn_apply_update_elevated(canonical, &new, Some(&args));
    }
    if let Some(new) = staged {
        return crate::updater::spawn_apply_update(canonical, &new, Some(&args));
    }
    std::process::Command::new(canonical)
        .current_dir(dir)
        .args(&args)
        .spawn()
        .context("启动已安装的 QuickDesk 失败")?;
    Ok(())
}

pub fn maybe_bootstrap_to_canonical_exe(args: &[String]) -> bool {
    #[cfg(windows)]
    {
        let (Ok(current), Some(canonical)) = (env::current_exe(), canonical_exe_path()) else {
            return false;
        };
        if should_skip_canonical_bootstrap(&current, args) {
            return false;
        }
        if let Err(error) = bootstrap(&current, &canonical, args) {
            // Never fall through to load_config in a downloads directory on failure.
            let message = format!("QuickDesk 安装失败: {error:#}");
            let _ = fs::write(crate::updater::update_error_path(), &message);
            if !args.iter().any(|arg| arg == "--minimized") {
                #[link(name = "user32")]
                extern "system" {
                    fn MessageBoxW(
                        hwnd: *mut core::ffi::c_void,
                        text: *const u16,
                        caption: *const u16,
                        flags: u32,
                    ) -> i32;
                }
                let text: Vec<_> = message.encode_utf16().chain([0]).collect();
                let title: Vec<_> = "QuickDesk".encode_utf16().chain([0]).collect();
                unsafe {
                    MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), 0x10);
                }
            }
        }
        true
    }
    #[cfg(not(windows))]
    {
        let _ = args;
        false
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_ignore_windows_prefix_separators_and_case() {
        for (a, b) in [
            (r"\\?\C:\下载\QuickDesk.EXE", "c:/下载/quickdesk.exe"),
            (r"\\?\UNC\Server\Share\A.EXE", "//server/share/a.exe"),
            (r"D:\Renée's app (1)\app.exe", r"d:\RENÉE'S app (1)\APP.EXE"),
        ] {
            assert!(paths_equal_ignore_case(Path::new(a), Path::new(b)));
        }
        assert!(!paths_equal_ignore_case(
            Path::new("a.exe"),
            Path::new("a (1).exe")
        ));
    }

    #[test]
    fn version_tuple_handles_release_tags_and_four_part_versions() {
        assert_eq!(parse_version_tuple("0.2.6"), (0, 2, 6, 0));
        assert_eq!(parse_version_tuple(" V1.2.3.4-beta+5 "), (1, 2, 3, 4));
        assert_eq!(parse_version_tuple("v2.10+build"), (2, 10, 0, 0));
        assert_eq!(parse_version_tuple(""), (0, 0, 0, 0));
        assert_eq!(parse_version_tuple("65536.x.3.65535"), (0, 0, 3, 65535));
        assert!(parse_version_tuple("0.2.10") > parse_version_tuple("0.2.9.1"));
    }

    #[test]
    fn skip_bootstrap_respects_modes_and_force_install() {
        let force = ["--force-install".to_string()];
        let portable_env = env::var("QUICKDESK_PORTABLE").as_deref() == Ok("1");
        let exe = env::temp_dir()
            .join(uuid::Uuid::new_v4().to_string())
            .join("quickdesk (1).exe");
        assert_eq!(
            should_skip_canonical_bootstrap(&exe, &[]),
            cfg!(debug_assertions) || portable_env
        );
        assert_eq!(should_skip_canonical_bootstrap(&exe, &force), portable_env);
        for flag in [
            "--agent",
            "--check-online",
            "--self-test-e2e",
            "--pair",
            "--portable",
            "--no-redirect",
        ] {
            assert!(should_skip_canonical_bootstrap(
                &exe,
                &[force[0].clone(), flag.into()]
            ));
        }
        for path in [
            r"C:\repo\TaRGet\DEBUG\quickdesk.exe",
            "D:/target/Release/quickdesk.exe",
        ] {
            let build = Path::new(path);
            assert!(is_target_build(build));
            assert!(should_skip_canonical_bootstrap(build, &[]));
            assert_eq!(should_skip_canonical_bootstrap(build, &force), portable_env);
        }
        if let Some(installed) = canonical_exe_path() {
            assert!(should_skip_canonical_bootstrap(&installed, &force));
        }
        let dir = exe.parent().unwrap();
        fs::create_dir(dir).unwrap();
        let flag = dir.join("portable.flag");
        fs::write(&flag, []).unwrap();
        assert!(should_skip_canonical_bootstrap(&exe, &force));
        fs::remove_file(flag).unwrap();
        fs::remove_dir(dir).unwrap();
        assert_eq!(
            forwarded_args(&[
                "external.exe".into(),
                force[0].clone(),
                "--minimized".into(),
                "中文 参数".into()
            ]),
            ["--minimized", "中文 参数"]
        );
    }

    #[cfg(windows)]
    #[test]
    fn portable_environment_overrides_force_install() {
        const CHILD: &str = "QD_TEST_PORTABLE_CHILD";
        if env::var_os(CHILD).is_some() {
            assert!(should_skip_canonical_bootstrap(
                Path::new(r"C:\Downloads\quickdesk.exe"),
                &["--force-install".into()]
            ));
            return;
        }
        // Isolate process-wide environment changes from concurrent tests.
        let status = std::process::Command::new(env::current_exe().unwrap())
            .args([
                "--exact",
                "install::tests::portable_environment_overrides_force_install",
            ])
            .env(CHILD, "1")
            .env("QUICKDESK_PORTABLE", "1")
            .status()
            .unwrap();
        assert!(status.success());
    }

    #[cfg(windows)]
    #[test]
    fn reads_pe_file_version_from_version_resource() {
        let dll = PathBuf::from(env::var_os("SystemRoot").unwrap()).join(r"System32\kernel32.dll");
        let version = read_pe_file_version(&dll).unwrap();
        assert!(version.0 > 0 && version.2 > 0);
        assert_eq!(read_pe_file_version(&dll.with_extension("missing")), None);
    }

    #[cfg(windows)]
    #[test]
    fn migration_copies_once_without_overwriting_either_file() {
        let root = env::temp_dir().join(uuid::Uuid::new_v4().to_string());
        let target_dir = root.join("QuickDesk");
        fs::create_dir_all(&target_dir).unwrap();
        let source = root.join("quickdesk.json");
        let installed = target_dir.join("quickdesk.json");
        migrate_config(&root, &target_dir).unwrap();
        assert!(!installed.exists());
        fs::write(&source, b"{\"old\":true}").unwrap();
        migrate_config(&root, &target_dir).unwrap();
        assert_eq!(fs::read(&installed).unwrap(), fs::read(&source).unwrap());
        fs::write(&installed, b"{\"installed\":true}").unwrap();
        migrate_config(&root, &target_dir).unwrap();
        assert_eq!(fs::read(&installed).unwrap(), b"{\"installed\":true}");
        assert_eq!(fs::read(&source).unwrap(), b"{\"old\":true}");
        fs::remove_file(installed).unwrap();
        fs::remove_file(source).unwrap();
        fs::remove_dir(target_dir).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
