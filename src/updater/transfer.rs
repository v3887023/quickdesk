//! 并行探测下载通道，复用胜出连接，按进度和完整性校验写入文件。
use super::{
    compute_window_speed_bps,
    http::{open_https_url, set_timeout_option, InternetHandle},
    is_valid_asset_prologue, validate_pe_file, DownloadCandidate, UpdateProgress,
};
use anyhow::{anyhow, bail, Result};
use sha2::{Digest, Sha256};
use std::collections::VecDeque;
use std::io::Write;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows_sys::Win32::Networking::WinInet::{InternetReadFile, INTERNET_OPTION_RECEIVE_TIMEOUT};

const RACE_PROLOGUE_BYTES: usize = 128 * 1024;
const RACE_TIMEOUT_SECS: u64 = 10;
const RACE_CONNECT_TIMEOUT_MS: u32 = 4000;
const RACE_RECEIVE_TIMEOUT_MS: u32 = 8000;
const MIN_ACCEPTABLE_SPEED_BPS: u64 = 150 * 1024;
const LOW_SPEED_GRACE_SECS: u64 = 4;
const LOW_SPEED_WINDOW_MS: u64 = 4000;
const LOW_SPEED_MIN_REMAINING_BYTES: u64 = 512 * 1024;

pub(super) struct RacedStream {
    pub(super) idx: usize,
    pub(super) label: String,
    session: InternetHandle,
    req: InternetHandle,
    header_total: u64,
    prologue: Vec<u8>,
    prologue_elapsed_ms: u64,
}

fn open_and_read_prologue(
    idx: usize,
    cand: &DownloadCandidate,
    expected_size: u64,
    is_zip: bool,
    race_won: Option<&AtomicBool>,
) -> Result<RacedStream> {
    let start = Instant::now();
    let (session, req, header_total) = open_https_url(
        &cand.url,
        None,
        cand.use_system_proxy,
        RACE_CONNECT_TIMEOUT_MS,
        RACE_RECEIVE_TIMEOUT_MS,
    )?;
    if expected_size > 0 && header_total > 0 && header_total != expected_size {
        bail!(
            "文件大小不匹配（期望 {} 字节，响应 {} 字节）",
            expected_size,
            header_total
        );
    }

    let min_magic_len = if is_zip { 4 } else { 2 };
    let mut prologue = Vec::with_capacity(RACE_PROLOGUE_BYTES);
    let mut chunk = [0u8; 16 * 1024];
    while prologue.len() < RACE_PROLOGUE_BYTES {
        if let Some(won) = race_won {
            if won.load(Ordering::Acquire) {
                bail!("竞速已结束");
            }
        }
        let remaining = RACE_PROLOGUE_BYTES - prologue.len();
        let to_read = remaining.min(chunk.len()) as u32;
        let mut read: u32 = 0;
        let ok = unsafe {
            InternetReadFile(
                req.0,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                to_read,
                &mut read,
            )
        };
        if ok == 0 {
            bail!("读取探测数据失败");
        }
        if read == 0 {
            break;
        }
        prologue.extend_from_slice(&chunk[..read as usize]);
        if prologue.len() >= min_magic_len && !is_valid_asset_prologue(&prologue, is_zip) {
            bail!(if is_zip {
                "非有效 ZIP 更新包文件头"
            } else {
                "非有效 Windows 可执行文件头"
            });
        }
    }
    if !is_valid_asset_prologue(&prologue, is_zip) {
        bail!("安装包头部数据不完整");
    }

    Ok(RacedStream {
        idx,
        label: cand.label.clone(),
        session,
        req,
        header_total,
        prologue,
        prologue_elapsed_ms: start.elapsed().as_millis().max(1) as u64,
    })
}

pub(super) fn race_for_fastest_stream(
    wave: &[(usize, DownloadCandidate)],
    expected_size: u64,
    is_zip: bool,
) -> Result<RacedStream> {
    if wave.is_empty() {
        bail!("无可用下载通道");
    }
    if wave.len() == 1 {
        let (idx, ref cand) = wave[0];
        return open_and_read_prologue(idx, cand, expected_size, is_zip, None)
            .map_err(|e| anyhow!("{} 失败: {}", cand.label, e));
    }

    let race_won = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel::<Result<RacedStream, (String, String)>>();

    for (idx, cand) in wave.iter().cloned() {
        let won = Arc::clone(&race_won);
        let tx_c = tx.clone();
        std::thread::spawn(move || {
            if won.load(Ordering::Acquire) {
                return;
            }
            match open_and_read_prologue(idx, &cand, expected_size, is_zip, Some(&won)) {
                Ok(stream) => {
                    if won
                        .compare_exchange(false, true, Ordering::SeqCst, Ordering::SeqCst)
                        .is_ok()
                    {
                        let _ = tx_c.send(Ok(stream));
                    }
                }
                Err(e) => {
                    if !won.load(Ordering::Acquire) {
                        let _ = tx_c.send(Err((cand.label, e.to_string())));
                    }
                }
            }
        });
    }
    drop(tx);

    let deadline = Instant::now() + Duration::from_secs(RACE_TIMEOUT_SECS);
    let mut errors = Vec::new();
    while errors.len() < wave.len() {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        match rx.recv_timeout(deadline - now) {
            Ok(Ok(stream)) => return Ok(stream),
            Ok(Err((label, msg))) => errors.push(format!("{}: {}", label, msg)),
            Err(mpsc::RecvTimeoutError::Timeout) => break,
            Err(mpsc::RecvTimeoutError::Disconnected) => break,
        }
    }
    race_won.store(true, Ordering::SeqCst);
    if errors.is_empty() {
        bail!("所有候选通道连接超时");
    }
    bail!("候选通道均失败（{}）", errors.join("; "))
}

pub(super) fn stream_from_raced(
    raced: RacedStream,
    expected_size: u64,
    expected_sha256: &str,
    is_zip: bool,
    has_backup_candidates: bool,
    download_path: &Path,
    on_progress: &impl Fn(UpdateProgress),
) -> Result<u64> {
    let _ = std::fs::remove_file(download_path);
    let stream_recv_timeout = if has_backup_candidates { 12000 } else { 25000 };
    set_timeout_option(
        raced.session.0,
        INTERNET_OPTION_RECEIVE_TIMEOUT,
        stream_recv_timeout,
    );

    let total = if raced.header_total > 0 {
        raced.header_total
    } else {
        expected_size
    };

    let mut file = std::fs::File::create(download_path)?;
    let mut hasher = Sha256::new();
    file.write_all(&raced.prologue)?;
    hasher.update(&raced.prologue);

    let mut downloaded = raced.prologue.len() as u64;
    let initial_speed = compute_window_speed_bps(0, downloaded, raced.prologue_elapsed_ms);
    let mut smoothed_speed = initial_speed;

    let start = Instant::now();
    let mut speed_win_start = Instant::now();
    let mut speed_win_bytes = downloaded;
    let mut last_emit = Instant::now();
    let mut last_pct = if total > 0 {
        ((downloaded.saturating_mul(100)) / total).min(100) as u8
    } else {
        0
    };

    let mut samples: VecDeque<(Instant, u64)> = VecDeque::with_capacity(16);
    samples.push_back((start, downloaded));

    on_progress(UpdateProgress {
        downloaded,
        total,
        percent: last_pct,
        speed_bps: smoothed_speed,
        stage: format!("正在通过 {} 下载...", raced.label),
    });

    let mut chunk = [0u8; 64 * 1024];
    loop {
        let mut read: u32 = 0;
        let ok = unsafe {
            InternetReadFile(
                raced.req.0,
                chunk.as_mut_ptr() as *mut core::ffi::c_void,
                chunk.len() as u32,
                &mut read,
            )
        };
        if ok == 0 {
            drop(file);
            let _ = std::fs::remove_file(download_path);
            bail!("下载中断");
        }
        if read == 0 {
            break;
        }
        let slice = &chunk[..read as usize];
        file.write_all(slice)?;
        hasher.update(slice);
        downloaded += read as u64;

        let now = Instant::now();
        let win_elapsed = now.duration_since(speed_win_start);
        if win_elapsed >= Duration::from_secs(1) {
            let instant_speed = compute_window_speed_bps(
                speed_win_bytes,
                downloaded,
                win_elapsed.as_millis() as u64,
            );
            smoothed_speed = if smoothed_speed == 0 {
                instant_speed
            } else {
                (smoothed_speed * 4 + instant_speed * 6) / 10
            };
            speed_win_start = now;
            speed_win_bytes = downloaded;
            samples.push_back((now, downloaded));
            while samples.len() > 8 {
                samples.pop_front();
            }
        }

        if has_backup_candidates && start.elapsed() >= Duration::from_secs(LOW_SPEED_GRACE_SECS) {
            if let Some(&(oldest_at, oldest_bytes)) = samples.front() {
                let window_ms = now.duration_since(oldest_at).as_millis() as u64;
                if window_ms >= LOW_SPEED_WINDOW_MS {
                    let window_speed =
                        compute_window_speed_bps(oldest_bytes, downloaded, window_ms);
                    let remaining = if total > downloaded {
                        total - downloaded
                    } else {
                        u64::MAX
                    };
                    if window_speed < MIN_ACCEPTABLE_SPEED_BPS
                        && remaining > LOW_SPEED_MIN_REMAINING_BYTES
                    {
                        drop(file);
                        let _ = std::fs::remove_file(download_path);
                        bail!("当前通道速度过慢，切换备用高速通道");
                    }
                }
            }
        }

        let pct = if total > 0 {
            ((downloaded.saturating_mul(100)) / total).min(100) as u8
        } else {
            0
        };
        if pct != last_pct || last_emit.elapsed() >= Duration::from_millis(250) {
            last_pct = pct;
            last_emit = now;
            on_progress(UpdateProgress {
                downloaded,
                total,
                percent: pct,
                speed_bps: smoothed_speed,
                stage: format!("正在通过 {} 下载...", raced.label),
            });
        }
    }
    file.flush()?;
    drop(file);

    let meta_len = std::fs::metadata(download_path)?.len();
    if raced.header_total > 0 && meta_len != raced.header_total {
        let _ = std::fs::remove_file(download_path);
        bail!(
            "下载不完整（期望 {} 字节，实际 {} 字节）",
            raced.header_total,
            meta_len
        );
    }
    if expected_size > 0 && meta_len != expected_size {
        let _ = std::fs::remove_file(download_path);
        bail!(
            "文件大小与发布清单不一致（期望 {} 字节，实际 {} 字节）",
            expected_size,
            meta_len
        );
    }
    let expected_hex = expected_sha256.trim().to_ascii_lowercase();
    if !expected_hex.is_empty() {
        let actual_hex: String = hasher
            .finalize()
            .iter()
            .map(|b| format!("{:02x}", b))
            .collect();
        if actual_hex != expected_hex {
            let _ = std::fs::remove_file(download_path);
            bail!("SHA-256 校验失败");
        }
    }
    if !is_zip {
        if let Err(e) = validate_pe_file(download_path) {
            let _ = std::fs::remove_file(download_path);
            return Err(e);
        }
    }
    Ok(meta_len)
}
