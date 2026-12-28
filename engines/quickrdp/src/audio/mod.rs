//! 远程音频播放（MS-RDPEA）：静态 `RDPSND` 通道与 `AUDIO_PLAYBACK_DVC` / `AUDIO_PLAYBACK_LOSSY_DVC`
//! 动态通道共用同一个本地播放后端（Windows 用 cpal，Android 用 NDK AAudio）。

#[cfg(any(target_os = "android", test))]
mod android_aaudio;

use std::borrow::Cow;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
#[cfg(any(windows, target_os = "android"))]
use std::sync::{Mutex, PoisonError};
use std::time::{Duration, Instant};

use ironrdp::dvc::DrdynvcClient;
use ironrdp::rdpsnd::client::{
    Clock, DVC_CHANNEL_NAME, LOSSY_DVC_CHANNEL_NAME, Rdpsnd, RdpsndClientHandler, RdpsndDvcState,
};
use ironrdp::rdpsnd::pdu::{AudioFormat, AudioFormatFlags, PitchPdu, QualityMode, VolumePdu};
use tracing::info;

#[cfg(windows)]
use ironrdp_rdpsnd_native::cpal::{PlaybackConfig, RdpsndBackend};

/// 音频播放统计（供日志与测试观察是否真的收到了远程音频数据）。
#[derive(Debug, Default)]
pub struct AudioStats {
    wave_packets: AtomicU64,
    wave_bytes: AtomicU64,
}

impl AudioStats {
    /// 已收到的 Wave 数据包数量。
    pub fn wave_packets(&self) -> u64 {
        self.wave_packets.load(Ordering::Relaxed)
    }

    /// 已收到的音频字节数。
    pub fn wave_bytes(&self) -> u64 {
        self.wave_bytes.load(Ordering::Relaxed)
    }
}

/// Wave Confirm 计时用的单调时钟。
pub fn clock() -> Clock {
    let origin = Instant::now();
    Box::new(move || origin.elapsed())
}

/// 音频播放后端：静态通道与动态通道的处理器都共享它。
#[derive(Debug, Clone)]
pub struct AudioPlayback {
    #[cfg(windows)]
    backend: Arc<Mutex<RdpsndBackend>>,
    #[cfg(target_os = "android")]
    backend: Arc<Mutex<android_aaudio::AndroidAAudioBackend>>,
    formats: Arc<[AudioFormat]>,
    stats: Arc<AudioStats>,
}

impl AudioPlayback {
    /// 使用系统默认输出设备创建播放后端（不会在创建时立即打开设备）。
    pub fn new() -> Self {
        #[cfg(windows)]
        {
            let backend = RdpsndBackend::with_config(PlaybackConfig::default());
            let formats: Arc<[AudioFormat]> = backend.get_formats().into();
            Self {
                backend: Arc::new(Mutex::new(backend)),
                formats,
                stats: Arc::new(AudioStats::default()),
            }
        }
        #[cfg(target_os = "android")]
        {
            let backend = android_aaudio::AndroidAAudioBackend::new();
            let formats: Arc<[AudioFormat]> = android_aaudio::default_android_pcm_formats().into();
            Self {
                backend: Arc::new(Mutex::new(backend)),
                formats,
                stats: Arc::new(AudioStats::default()),
            }
        }
        #[cfg(not(any(windows, target_os = "android")))]
        {
            // 其他平台暂无本地播放后端：不宣告任何格式，服务端不会发送音频。
            Self {
                formats: Arc::from([]),
                stats: Arc::new(AudioStats::default()),
            }
        }
    }

    /// 统计句柄，可在会话结束后读取。
    pub fn stats(&self) -> Arc<AudioStats> {
        Arc::clone(&self.stats)
    }

    #[cfg(target_os = "android")]
    pub fn set_muted(&self, muted: bool) {
        self.with_backend(|backend| backend.set_muted(muted));
    }

    #[cfg(target_os = "android")]
    pub fn push_pcm_i16(&self, sample_rate: u32, channels: u16, data: &[u8]) {
        let block_align = channels * 2;
        let fmt = AudioFormat {
            format: ironrdp::rdpsnd::pdu::WaveFormat::PCM,
            n_channels: channels,
            n_samples_per_sec: sample_rate,
            n_avg_bytes_per_sec: sample_rate * u32::from(block_align),
            n_block_align: block_align,
            bits_per_sample: 16,
            data: None,
        };
        self.with_backend(|backend| backend.wave(&fmt, data));
    }

    #[cfg(windows)]
    fn with_backend<T>(&self, f: impl FnOnce(&mut RdpsndBackend) -> T) -> T {
        f(&mut self.backend.lock().unwrap_or_else(PoisonError::into_inner))
    }

    #[cfg(target_os = "android")]
    fn with_backend<T>(&self, f: impl FnOnce(&mut android_aaudio::AndroidAAudioBackend) -> T) -> T {
        f(&mut self.backend.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

impl Default for AudioPlayback {
    fn default() -> Self {
        Self::new()
    }
}

impl RdpsndClientHandler for AudioPlayback {
    fn get_flags(&self) -> AudioFormatFlags {
        #[cfg(windows)]
        {
            let flags = self.with_backend(|backend| backend.get_flags());
            info!(?flags, "RDPSND: 上报客户端音频能力标志");
            flags
        }
        #[cfg(target_os = "android")]
        {
            AudioFormatFlags::VOLUME
        }
        #[cfg(not(any(windows, target_os = "android")))]
        {
            AudioFormatFlags::empty()
        }
    }

    fn get_formats(&self) -> &[AudioFormat] {
        info!(
            count = self.formats.len(),
            "RDPSND: 上报客户端支持的音频格式"
        );
        &self.formats
    }

    fn choose_formats(&self, server_formats: &[AudioFormat]) -> Vec<AudioFormat> {
        #[cfg(windows)]
        {
            let chosen = self.with_backend(|backend| backend.choose_formats(server_formats));
            info!(
                offered = server_formats.len(),
                chosen = chosen.len(),
                "RDPSND: 服务端发来音频格式列表，已选择可播放格式"
            );
            chosen
        }
        #[cfg(target_os = "android")]
        {
            let chosen = android_aaudio::select_android_pcm_formats(server_formats);
            crate::android::log_info(&format!(
                "RDPSND: 服务端提供 {} 种格式，已选 {} 种 PCM 格式",
                server_formats.len(),
                chosen.len()
            ));
            chosen
        }
        #[cfg(not(any(windows, target_os = "android")))]
        {
            let _ = server_formats;
            Vec::new()
        }
    }

    fn wave(&mut self, format: &AudioFormat, ts: u32, data: Cow<'_, [u8]>) {
        let packets = self.stats.wave_packets.fetch_add(1, Ordering::Relaxed) + 1;
        self.stats
            .wave_bytes
            .fetch_add(data.len() as u64, Ordering::Relaxed);
        if packets == 1 {
            info!(?format, bytes = data.len(), "收到远程音频数据，开始播放");
            #[cfg(target_os = "android")]
            crate::android::log_info(&format!(
                "RDPSND: 收到首包音频 {}Hz {}ch {}bit ({} bytes)",
                format.n_samples_per_sec,
                format.n_channels,
                format.bits_per_sample,
                data.len()
            ));
        }
        #[cfg(windows)]
        self.with_backend(|backend| backend.wave(format, ts, data));
        #[cfg(target_os = "android")]
        {
            let _ = ts;
            self.with_backend(|backend| backend.wave(format, &data));
        }
        #[cfg(not(any(windows, target_os = "android")))]
        {
            let _ = (format, ts, data);
        }
    }

    fn playback_latency(&self) -> Duration {
        #[cfg(windows)]
        {
            self.with_backend(|backend| backend.playback_latency())
        }
        #[cfg(target_os = "android")]
        {
            self.with_backend(|backend| backend.playback_latency())
        }
        #[cfg(not(any(windows, target_os = "android")))]
        {
            Duration::ZERO
        }
    }

    fn set_volume(&mut self, volume: VolumePdu) {
        info!(?volume, "RDPSND: 服务端设置音量");
        #[cfg(windows)]
        self.with_backend(|backend| backend.set_volume(volume));
        #[cfg(target_os = "android")]
        self.with_backend(|backend| backend.set_volume(volume));
        #[cfg(not(any(windows, target_os = "android")))]
        {
            let _ = volume;
        }
    }

    fn set_pitch(&mut self, pitch: PitchPdu) {
        #[cfg(windows)]
        self.with_backend(|backend| backend.set_pitch(pitch));
        #[cfg(not(windows))]
        {
            let _ = pitch;
        }
    }

    fn close(&mut self) {
        #[cfg(windows)]
        self.with_backend(RdpsndBackend::close);
        #[cfg(target_os = "android")]
        self.with_backend(android_aaudio::AndroidAAudioBackend::close);
    }
}

/// 构建静态 `RDPSND` 通道处理器。
pub fn build_static(playback: &AudioPlayback) -> Rdpsnd {
    Rdpsnd::new(Box::new(playback.clone()))
        .with_quality_mode(QualityMode::High)
        .with_clock(clock())
}

/// 在 DRDYNVC 上注册 `AUDIO_PLAYBACK_DVC` 与 `AUDIO_PLAYBACK_LOSSY_DVC` 两个动态通道工厂。
///
/// 两者共享同一份协商状态（[`RdpsndDvcState`]），并与静态通道共用同一播放后端。
pub fn attach_dvc(drdynvc: DrdynvcClient, playback: &AudioPlayback) -> DrdynvcClient {
    let state = RdpsndDvcState::new(Box::new(playback.clone()))
        .with_quality_mode(QualityMode::High)
        .with_clock(clock());
    let lossy_state = state.clone();
    drdynvc
        .with_dynamic_channel_factory(DVC_CHANNEL_NAME, move || state.channel())
        .with_dynamic_channel_factory(LOSSY_DVC_CHANNEL_NAME, move || lossy_state.lossy_channel())
}
