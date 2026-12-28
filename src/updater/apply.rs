//! 安装和应用内更新共用的替换、回滚和错误反馈。
use anyhow::Result;
use std::path::{Path, PathBuf};

pub(crate) fn update_error_path() -> PathBuf {
    std::env::temp_dir().join("quickdesk_update_error.log")
}

fn consume_update_error_at(path: &Path) -> Option<String> {
    let message = std::fs::read_to_string(path).ok()?;
    let _ = std::fs::remove_file(path);
    let message = message.trim_start_matches('\u{feff}').trim();
    (!message.is_empty()).then(|| message.to_owned())
}

pub fn consume_last_update_error() -> Option<String> {
    consume_update_error_at(&update_error_path())
}

pub fn cleanup_update_backup(exe: &Path) {
    let _ = std::fs::remove_file(exe.with_file_name("quickdesk.exe.bak"));
    if let Some(dir) = exe.parent() {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if entry
                    .file_name()
                    .to_str()
                    .is_some_and(|name| name.starts_with("quickdesk.exe.old."))
                {
                    let _ = std::fs::remove_file(entry.path());
                }
            }
        }
    }
}

// ProcessStartInfo.Arguments is one Windows command line, never PowerShell source.
// Double trailing backslashes and escape embedded quotes for CommandLineToArgvW.
#[cfg(windows)]
fn windows_argument_line(args: &[String]) -> String {
    let mut line = String::new();
    for arg in args {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push('"');
        let mut slashes = 0;
        for c in arg.chars() {
            if c == '\\' {
                slashes += 1;
                continue;
            }
            let count = if c == '"' { slashes * 2 + 1 } else { slashes };
            line.extend(std::iter::repeat_n('\\', count));
            slashes = 0;
            line.push(c);
        }
        line.extend(std::iter::repeat_n('\\', slashes * 2));
        line.push('"');
    }
    line
}

#[cfg(windows)]
pub(crate) fn build_apply_update_script() -> String {
    r#"
$ErrorActionPreference = 'Stop'
$cur = $env:QD_UPDATE_CUR
$new = $env:QD_UPDATE_NEW
$bak = $env:QD_UPDATE_BAK
$backedUp = $false
$stage = '等待程序退出'

function Start-QuickDesk {
    if ($env:QD_UPDATE_ELEVATED -eq '1' -and [string]::IsNullOrWhiteSpace($env:QD_UPDATE_ARGS)) {
        [void][Diagnostics.Process]::Start('explorer.exe', "`"$cur`"")
        return
    }
    $info = New-Object System.Diagnostics.ProcessStartInfo
    $info.FileName = $cur
    $info.WorkingDirectory = [IO.Path]::GetDirectoryName($cur)
    $info.UseShellExecute = $false
    $info.CreateNoWindow = $true
    $info.Arguments = $env:QD_UPDATE_ARGS
    [void][Diagnostics.Process]::Start($info)
}

function Write-UpdateFailure([string]$message) {
    try {
        [IO.File]::WriteAllText($env:QD_UPDATE_LOG, $message, [Text.UTF8Encoding]::new($false))
    } catch {}
}

function Get-UpdateDigest([string]$path) {
    $sha = [Security.Cryptography.SHA256]::Create()
    $stream = [IO.File]::OpenRead($path)
    try {
        return [Convert]::ToBase64String($sha.ComputeHash($stream))
    } finally {
        $stream.Dispose()
        $sha.Dispose()
    }
}

function Request-AgentRestart {
    if ($env:QD_UPDATE_RESTART_AGENT -ne '1') { return $false }
    $pipe = $null
    try {
        $pipe = New-Object System.IO.Pipes.NamedPipeClientStream('.', 'QuickDeskHostControl', [System.IO.Pipes.PipeDirection]::InOut)
        $pipe.Connect(500)
        $bytes = [Text.UTF8Encoding]::new($false).GetBytes("{""cmd"":""restart""}`n")
        $pipe.Write($bytes, 0, $bytes.Length)
        $pipe.Flush()
        $buf = New-Object byte[] 256
        $ar = $pipe.BeginRead($buf, 0, $buf.Length, $null, $null)
        if ($ar.AsyncWaitHandle.WaitOne(1500)) {
            [void]$pipe.EndRead($ar)
        }
        return $true
    } catch {
        return $false
    } finally {
        if ($pipe) { $pipe.Dispose() }
    }
}

try {
    if ([int]$env:QD_UPDATE_PID -gt 0) {
        Wait-Process -Id $env:QD_UPDATE_PID -Timeout 15 -ErrorAction SilentlyContinue
    }
    $stage = '检查新文件'
    if (!(Test-Path -LiteralPath $new -PathType Leaf)) { throw "文件不存在: $new" }
    $expected = Get-UpdateDigest $new
    if ($env:QD_UPDATE_BOOTSTRAP -eq '1') {
        $stage = '关闭旧版 QuickDesk'
        $name = [IO.Path]::GetFileNameWithoutExtension($cur)
        $running = Get-Process -Name $name -ErrorAction SilentlyContinue |
            Where-Object {
                $p = try { $_.Path } catch { $null }
                $_.SessionId -ne 0 -and $p -ieq $cur
            }
        foreach ($process in $running) {
            if ($process.HasExited) { continue }
            $isHeadless = ($process.MainWindowHandle -eq [IntPtr]::Zero)
            try { [void]$process.CloseMainWindow() } catch {}
            # Older tray-only instances ignore WM_CLOSE. Only fall back for this exact image.
            if (!$process.WaitForExit(3000)) {
                $p = try { $process.Path } catch { $null }
                if ($p -ieq $cur) {
                    try {
                        $process.Kill()
                        if (!$process.WaitForExit(3000) -and !$isHeadless) {
                            throw "旧进程未退出 (PID $($process.Id))"
                        }
                    } catch {
                        if (!$isHeadless) { throw }
                    }
                }
            }
        }
    }
    $stage = '备份原程序'
    if (Test-Path -LiteralPath $bak -PathType Leaf) {
        try {
            Remove-Item -LiteralPath $bak -Force
        } catch {
            $bak = Join-Path ([IO.Path]::GetDirectoryName($cur)) ("quickdesk.exe.old." + [Guid]::NewGuid().ToString('N').Substring(0, 8))
        }
    }
    if (Test-Path -LiteralPath $cur -PathType Leaf) {
        for ($i = 0; $i -lt 30; $i++) {
            try {
                Move-Item -LiteralPath $cur -Destination $bak -Force
                $backedUp = $true
                break
            } catch {
                Start-Sleep -Milliseconds 300
                if ($i -eq 29) { throw }
            }
        }
    }
    $stage = '替换程序'
    for ($i = 0; $i -lt 30; $i++) {
        try {
            Move-Item -LiteralPath $new -Destination $cur -Force
            break
        } catch {
            Start-Sleep -Milliseconds 300
            if ($i -eq 29) { throw }
        }
    }
    $stage = '校验替换结果'
    if ((Get-UpdateDigest $cur) -cne $expected) {
        throw "文件校验失败: $cur"
    }
    $stage = '启动新版本'
    Start-QuickDesk
    $restarted = Request-AgentRestart
    if (!$restarted -and $env:QD_UPDATE_RESTART_AGENT -eq '1') {
        try {
            $t = Get-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent' -ErrorAction SilentlyContinue
            if ($t -and $t.State -ne 'Running') {
                Start-ScheduledTask -TaskPath '\QuickDesk\' -TaskName 'QuickDeskHostAgent' -ErrorAction SilentlyContinue
            }
        } catch {}
    }
    if ($restarted) {
        Start-Sleep -Milliseconds 1500
    }
    Remove-Item -LiteralPath $bak -Force -ErrorAction SilentlyContinue
} catch {
    $reason = "$stage 失败: $($_.Exception.Message)"
    if ($backedUp -or (!(Test-Path -LiteralPath $cur) -and (Test-Path -LiteralPath $bak))) {
        try {
            Remove-Item -LiteralPath $cur -Force -ErrorAction SilentlyContinue
            Move-Item -LiteralPath $bak -Destination $cur -Force
        } catch {
            $reason += " / 恢复备份失败: $($_.Exception.Message)"
        }
    }
    Write-UpdateFailure $reason
    try {
        Start-QuickDesk
    } catch {
        Write-UpdateFailure "$reason / 重启原程序失败: $($_.Exception.Message)"
    }
    exit 1
} finally {
    Remove-Item -LiteralPath $env:QD_UPDATE_SCRIPT -Force -ErrorAction SilentlyContinue
}
"#
    .to_owned()
}

#[cfg(windows)]
pub(crate) fn spawn_apply_update(
    current: &Path,
    new: &Path,
    bootstrap_args: Option<&[String]>,
) -> Result<()> {
    let script = std::env::temp_dir().join(if bootstrap_args.is_some() {
        format!("quickdesk_install_{}.ps1", uuid::Uuid::new_v4())
    } else {
        "quickdesk_apply_update.ps1".to_owned()
    });
    let restart_args: Vec<_> = std::env::args()
        .filter(|a| matches!(a.as_str(), "--portable" | "--no-redirect"))
        .collect();
    crate::install::write_utf8_bom_file(&script, &build_apply_update_script())?;
    let should_restart_agent = crate::install::canonical_exe_path()
        .is_some_and(|p| crate::install::paths_equal_ignore_case(current, &p));
    let result = crate::install::hidden_powershell(&script)
        .env("QD_UPDATE_PID", std::process::id().to_string())
        .env("QD_UPDATE_NEW", new)
        .env("QD_UPDATE_CUR", current)
        .env("QD_UPDATE_BAK", current.with_file_name("quickdesk.exe.bak"))
        .env("QD_UPDATE_LOG", update_error_path())
        .env("QD_UPDATE_SCRIPT", &script)
        .env(
            "QD_UPDATE_BOOTSTRAP",
            if bootstrap_args.is_some() { "1" } else { "0" },
        )
        .env(
            "QD_UPDATE_RESTART_AGENT",
            if should_restart_agent { "1" } else { "0" },
        )
        .env(
            "QD_UPDATE_ARGS",
            windows_argument_line(bootstrap_args.unwrap_or(&restart_args)),
        )
        .spawn();
    if let Err(err) = result {
        let _ = std::fs::remove_file(&script);
        return Err(err.into());
    }
    Ok(())
}

#[cfg(windows)]
fn ps_single_quoted(s: &str) -> String {
    format!("'{}'", s.replace('\'', "''"))
}

#[cfg(windows)]
pub(crate) fn spawn_apply_update_elevated(
    current: &Path,
    new: &Path,
    bootstrap_args: Option<&[String]>,
) -> Result<()> {
    let script = std::env::temp_dir().join(format!(
        "quickdesk_elevated_update_{}.ps1",
        uuid::Uuid::new_v4()
    ));
    let restart_args: Vec<_> = std::env::args()
        .filter(|a| matches!(a.as_str(), "--portable" | "--no-redirect"))
        .collect();
    let should_restart_agent = crate::install::canonical_exe_path()
        .is_some_and(|p| crate::install::paths_equal_ignore_case(current, &p));
    let bak = current.with_file_name("quickdesk.exe.bak");
    let log = update_error_path();
    let args_line = windows_argument_line(bootstrap_args.unwrap_or(&restart_args));

    let preamble = format!(
        "$env:QD_UPDATE_PID = {}\n$env:QD_UPDATE_NEW = {}\n$env:QD_UPDATE_CUR = {}\n$env:QD_UPDATE_BAK = {}\n$env:QD_UPDATE_LOG = {}\n$env:QD_UPDATE_SCRIPT = {}\n$env:QD_UPDATE_BOOTSTRAP = {}\n$env:QD_UPDATE_RESTART_AGENT = {}\n$env:QD_UPDATE_ARGS = {}\n$env:QD_UPDATE_ELEVATED = '1'\n",
        ps_single_quoted(&std::process::id().to_string()),
        ps_single_quoted(&new.to_string_lossy()),
        ps_single_quoted(&current.to_string_lossy()),
        ps_single_quoted(&bak.to_string_lossy()),
        ps_single_quoted(&log.to_string_lossy()),
        ps_single_quoted(&script.to_string_lossy()),
        ps_single_quoted(if bootstrap_args.is_some() { "1" } else { "0" }),
        ps_single_quoted(if should_restart_agent { "1" } else { "0" }),
        ps_single_quoted(&args_line),
    );
    let full_script = format!("{preamble}{}", build_apply_update_script());
    crate::install::write_utf8_bom_file(&script, &full_script)?;

    let status = std::process::Command::new("powershell.exe")
        .env("QD_ELEVATED_SCRIPT", &script)
        .args([
            "-NoProfile",
            "-Command",
            r#"Start-Process powershell.exe -Verb RunAs -WindowStyle Hidden -ArgumentList ('-NoProfile -ExecutionPolicy Bypass -File "' + $env:QD_ELEVATED_SCRIPT + '"')"#,
        ])
        .status();
    match status {
        Ok(s) if s.success() => Ok(()),
        Ok(_) => {
            let _ = std::fs::remove_file(&script);
            anyhow::bail!("管理员授权被取消或启动更新失败");
        }
        Err(e) => {
            let _ = std::fs::remove_file(&script);
            Err(e.into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn powershell_replaces_and_rolls_back_in_unicode_path() {
        use std::{fs, thread, time::Duration};
        let temp = std::env::temp_dir();
        let mut root = temp.join("qd_中文路径 测试");
        // Never touch an existing directory, including a parallel test's fixture.
        if let Err(e) = fs::create_dir(&root) {
            assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
            root = temp.join(format!("qd_中文路径 测试_{}", uuid::Uuid::new_v4()));
            fs::create_dir(&root).unwrap();
        }
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let cmd = fs::read(system.join("cmd.exe")).unwrap();
        for fail in [false, true] {
            let dir = if fail {
                root.join("O'Brien 的目录")
            } else {
                root.clone()
            };
            if fail {
                fs::create_dir(&dir).unwrap();
            }
            let current = dir.join("quickdesk (1).exe");
            let new = dir.join("quickdesk.exe.new");
            let backup = dir.join("quickdesk.exe.bak");
            let log = dir.join("quickdesk_update_error.log");
            let script = dir.join("quickdesk_apply_update.ps1");
            let marker = dir.join("launched.txt");
            if fail {
                fs::write(&current, &cmd).unwrap();
                fs::write(&new, b"invalid executable").unwrap();
            } else {
                fs::copy(system.join("hostname.exe"), &current).unwrap();
                fs::write(&new, &cmd).unwrap();
            }
            crate::install::write_utf8_bom_file(&script, &build_apply_update_script()).unwrap();
            assert!(fs::read(&script).unwrap().starts_with(b"\xef\xbb\xbf"));
            let output = crate::install::hidden_powershell(&script)
                .env("QD_UPDATE_PID", "0")
                .env("QD_UPDATE_CUR", &current)
                .env("QD_UPDATE_NEW", &new)
                .env("QD_UPDATE_BAK", &backup)
                .env("QD_UPDATE_LOG", &log)
                .env("QD_UPDATE_SCRIPT", &script)
                .env("QD_UPDATE_BOOTSTRAP", "0")
                .env("QD_UPDATE_RESTART_AGENT", "0")
                .env("QD_UPDATE_ARGS", "/d /c echo launched>launched.txt")
                .output()
                .unwrap();
            assert_eq!(
                output.status.success(),
                !fail,
                "{output:?} {:?}",
                fs::read_to_string(&log)
            );
            for _ in 0..50 {
                if marker.exists() {
                    break;
                }
                thread::sleep(Duration::from_millis(50));
            }
            assert!(
                marker.exists(),
                "restart failed: {:?}",
                fs::read_to_string(&log)
            );
            assert_eq!(fs::read(&current).unwrap(), cmd);
            assert!(!new.exists() && !backup.exists() && !script.exists());
            if fail {
                let reason = consume_update_error_at(&log).unwrap();
                assert!(reason.contains("启动新版本"), "{reason}");
                assert!(!log.exists() && consume_update_error_at(&log).is_none());
            } else {
                assert!(!log.exists());
            }
            fs::write(&backup, b"stale").unwrap();
            cleanup_update_backup(&current);
            assert!(!backup.exists());
            fs::remove_file(marker).unwrap();
            fs::remove_file(current).unwrap();
            if fail {
                fs::remove_dir(dir).unwrap();
            }
        }
        fs::remove_dir(root).unwrap();
    }

    #[cfg(windows)]
    #[test]
    fn powershell_replaces_running_locked_executable() {
        use std::{fs, process::Command, thread, time::Duration};
        let root = std::env::temp_dir().join(format!("qd_locked_update_{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&root).unwrap();
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32");
        let cmd = fs::read(system.join("cmd.exe")).unwrap();
        let current = root.join("quickdesk.exe");
        let new = root.join("quickdesk.exe.new");
        let backup = root.join("quickdesk.exe.bak");
        let stale_old = root.join("quickdesk.exe.old.deadbeef");
        let log = root.join("quickdesk_update_error.log");
        let script = root.join("quickdesk_apply_update.ps1");
        let marker = root.join("launched.txt");

        fs::write(&current, &cmd).unwrap();
        fs::write(&new, &cmd).unwrap();
        fs::write(&stale_old, b"stale").unwrap();

        let mut locked_child = Command::new(&current)
            .args(["/d", "/c", "ping -n 4 127.0.0.1 >nul"])
            .spawn()
            .unwrap();
        thread::sleep(Duration::from_millis(200));

        crate::install::write_utf8_bom_file(&script, &build_apply_update_script()).unwrap();
        let output = crate::install::hidden_powershell(&script)
            .env("QD_UPDATE_PID", "0")
            .env("QD_UPDATE_CUR", &current)
            .env("QD_UPDATE_NEW", &new)
            .env("QD_UPDATE_BAK", &backup)
            .env("QD_UPDATE_LOG", &log)
            .env("QD_UPDATE_SCRIPT", &script)
            .env("QD_UPDATE_BOOTSTRAP", "0")
            .env("QD_UPDATE_RESTART_AGENT", "0")
            .env("QD_UPDATE_ARGS", "/d /c echo launched>launched.txt")
            .output()
            .unwrap();

        assert!(
            output.status.success(),
            "update failed: {:?} {:?}",
            output,
            fs::read_to_string(&log)
        );
        for _ in 0..50 {
            if marker.exists() {
                break;
            }
            thread::sleep(Duration::from_millis(50));
        }
        assert!(marker.exists(), "new exe did not launch");

        let _ = locked_child.wait();
        cleanup_update_backup(&current);
        assert!(!backup.exists() && !stale_old.exists());

        let _ = fs::remove_file(marker);
        let _ = fs::remove_file(current);
        let _ = fs::remove_dir_all(root);
    }
}
