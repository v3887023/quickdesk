//! 从 ZIP 中选择、解压并验证可执行文件。
use super::{validate_pe_file, CREATE_NO_WINDOW};
use anyhow::{bail, Result};
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};

fn find_extracted_exe(dir: &Path, depth: u8) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut fallback = None;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        if p.is_file() {
            if let Some(name) = p.file_name().and_then(|n| n.to_str()) {
                if name.eq_ignore_ascii_case("quickdesk.exe") {
                    return Some(p);
                }
                if fallback.is_none() && name.to_ascii_lowercase().ends_with(".exe") {
                    fallback = Some(p);
                }
            }
        } else if depth == 0 && p.is_dir() {
            subdirs.push(p);
        }
    }
    if fallback.is_some() {
        return fallback;
    }
    if depth == 0 {
        for sub in subdirs {
            if let Some(found) = find_extracted_exe(&sub, 1) {
                return Some(found);
            }
        }
    }
    None
}

pub(crate) fn extract_exe_from_zip(zip_path: &Path, dest_exe_path: &Path) -> Result<()> {
    let extract_dir = dest_exe_path.with_extension("extract_tmp");
    let _ = std::fs::remove_dir_all(&extract_dir);
    std::fs::create_dir_all(&extract_dir)?;

    let run_extract = || -> Result<PathBuf> {
        let tar_ok = std::process::Command::new("tar.exe")
            .args([
                "-xf",
                &zip_path.to_string_lossy(),
                "-C",
                &extract_dir.to_string_lossy(),
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        if tar_ok {
            if let Some(found) = find_extracted_exe(&extract_dir, 0) {
                return Ok(found);
            }
        }

        let zip_esc = zip_path.to_string_lossy().replace('\'', "''");
        let dir_esc = extract_dir.to_string_lossy().replace('\'', "''");
        let ps_cmd = format!(
            "Expand-Archive -LiteralPath '{}' -DestinationPath '{}' -Force",
            zip_esc, dir_esc
        );
        let ps_ok = std::process::Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-ExecutionPolicy",
                "Bypass",
                "-WindowStyle",
                "Hidden",
                "-Command",
                &ps_cmd,
            ])
            .creation_flags(CREATE_NO_WINDOW)
            .status()
            .map(|s| s.success())
            .unwrap_or(false);

        if ps_ok {
            if let Some(found) = find_extracted_exe(&extract_dir, 0) {
                return Ok(found);
            }
        }

        bail!("解压更新包失败或压缩包中未找到 quickdesk.exe")
    };

    let res = run_extract();
    let copy_res = match res {
        Ok(extracted_exe) => {
            let _ = std::fs::remove_file(dest_exe_path);
            if std::fs::rename(&extracted_exe, dest_exe_path).is_err() {
                std::fs::copy(&extracted_exe, dest_exe_path)?;
            }
            validate_pe_file(dest_exe_path)
        }
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_dir_all(&extract_dir);
    if copy_res.is_err() {
        let _ = std::fs::remove_file(dest_exe_path);
    }
    copy_res
}
