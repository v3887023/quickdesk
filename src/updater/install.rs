//! 调度下载批次、备用通道和已校验程序的替换。
use super::{
    build_download_candidates, extract_exe_from_zip,
    transfer::{race_for_fastest_stream, stream_from_raced},
    DownloadCandidate, UpdateProgress, CREATE_NO_WINDOW,
};
use anyhow::{anyhow, Result};
use std::collections::HashSet;
use std::os::windows::process::CommandExt;
use std::path::PathBuf;

const RACE_WAVE_SIZE: usize = 5;

pub fn download_and_prepare_update(
    download_url: &str,
    expected_size: u64,
    expected_sha256: &str,
    mirror_mode: &str,
    custom_mirror: &str,
    on_progress: impl Fn(UpdateProgress),
) -> Result<PathBuf> {
    let current_exe = std::env::current_exe()?;
    let exe_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("无法定位程序目录"))?;
    let new_path = exe_dir.join("quickdesk.exe.new");
    let is_zip = download_url.to_ascii_lowercase().ends_with(".zip");
    let download_path = if is_zip {
        exe_dir.join("quickdesk.update.zip")
    } else {
        new_path.clone()
    };

    let all_candidates = build_download_candidates(download_url, mirror_mode, custom_mirror);
    let mut failed: HashSet<usize> = HashSet::new();
    let mut downloaded_len = None;
    let mut last_err = anyhow!("下载更新包失败");
    let mut wave_attempt = 0usize;

    while failed.len() < all_candidates.len() {
        let wave: Vec<(usize, DownloadCandidate)> = all_candidates
            .iter()
            .enumerate()
            .filter(|(idx, _)| !failed.contains(idx))
            .take(RACE_WAVE_SIZE)
            .map(|(idx, c)| (idx, c.clone()))
            .collect();
        if wave.is_empty() {
            break;
        }

        on_progress(UpdateProgress {
            downloaded: 0,
            total: expected_size,
            percent: 0,
            speed_bps: 0,
            stage: if wave_attempt == 0 {
                "正在优选最快下载通道...".to_string()
            } else {
                "正在切换备用高速通道...".to_string()
            },
        });

        let raced = match race_for_fastest_stream(&wave, expected_size, is_zip) {
            Ok(r) => r,
            Err(e) => {
                for (idx, _) in &wave {
                    failed.insert(*idx);
                }
                last_err = e;
                wave_attempt += 1;
                continue;
            }
        };

        let raced_idx = raced.idx;
        let raced_label = raced.label.clone();
        let has_backup = all_candidates.len() > failed.len() + 1;
        match stream_from_raced(
            raced,
            expected_size,
            expected_sha256,
            is_zip,
            has_backup,
            &download_path,
            &on_progress,
        ) {
            Ok(len) => {
                if is_zip {
                    on_progress(UpdateProgress {
                        downloaded: len,
                        total: len,
                        percent: 100,
                        speed_bps: 0,
                        stage: "正在解压更新包...".to_string(),
                    });
                    if let Err(e) = extract_exe_from_zip(&download_path, &new_path) {
                        let _ = std::fs::remove_file(&download_path);
                        let _ = std::fs::remove_file(&new_path);
                        failed.insert(raced_idx);
                        last_err = anyhow!("{} 解压失败: {}", raced_label, e);
                        wave_attempt += 1;
                        continue;
                    }
                    let _ = std::fs::remove_file(&download_path);
                }
                downloaded_len = Some(len);
                break;
            }
            Err(e) => {
                let _ = std::fs::remove_file(&download_path);
                let _ = std::fs::remove_file(&new_path);
                failed.insert(raced_idx);
                last_err = anyhow!("{} 失败: {}", raced_label, e);
                wave_attempt += 1;
            }
        }
    }

    let meta_len = match downloaded_len {
        Some(l) => l,
        None => return Err(last_err),
    };

    on_progress(UpdateProgress {
        downloaded: meta_len,
        total: meta_len,
        percent: 100,
        speed_bps: 0,
        stage: "校验通过，正在准备替换并重启...".to_string(),
    });

    let pid = std::process::id();
    let script_path = std::env::temp_dir().join("quickdesk_apply_update.ps1");
    let bak_path = exe_dir.join("quickdesk.exe.bak");
    let new_esc = new_path.to_string_lossy().replace('\'', "''");
    let cur_esc = current_exe.to_string_lossy().replace('\'', "''");
    let bak_esc = bak_path.to_string_lossy().replace('\'', "''");
    let self_esc = script_path.to_string_lossy().replace('\'', "''");

    let script = format!(
        r#"
$ErrorActionPreference = 'SilentlyContinue'
Wait-Process -Id {pid} -Timeout 15 -ErrorAction SilentlyContinue
Start-Sleep -Milliseconds 300
if (Test-Path -LiteralPath '{cur_esc}') {{
    Copy-Item -LiteralPath '{cur_esc}' -Destination '{bak_esc}' -Force -ErrorAction SilentlyContinue
}}
$moved = $false
for ($i = 0; $i -lt 15; $i++) {{
    try {{
        Move-Item -LiteralPath '{new_esc}' -Destination '{cur_esc}' -Force -ErrorAction Stop
        $moved = $true
        break
    }} catch {{
        Start-Sleep -Milliseconds 300
    }}
}}
if ($moved -and (Test-Path -LiteralPath '{cur_esc}')) {{
    try {{
        Start-Process -FilePath '{cur_esc}' -ErrorAction Stop
        Remove-Item -LiteralPath '{bak_esc}' -Force -ErrorAction SilentlyContinue
    }} catch {{
        if (Test-Path -LiteralPath '{bak_esc}') {{
            Move-Item -LiteralPath '{bak_esc}' -Destination '{cur_esc}' -Force -ErrorAction SilentlyContinue
            Start-Process -FilePath '{cur_esc}' -ErrorAction SilentlyContinue
        }}
    }}
}}
Remove-Item -LiteralPath '{self_esc}' -Force -ErrorAction SilentlyContinue
"#
    );
    std::fs::write(&script_path, script)?;

    std::process::Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-ExecutionPolicy",
            "Bypass",
            "-WindowStyle",
            "Hidden",
            "-File",
            &script_path.to_string_lossy(),
        ])
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;

    Ok(new_path)
}
