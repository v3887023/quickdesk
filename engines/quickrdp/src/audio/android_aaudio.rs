//! Android NDK `AAudio` 低延迟 PCM 音频播放后端与格式/音量辅助函数。

use ironrdp::rdpsnd::pdu::{AudioFormat, WaveFormat};

fn pcm_format(channels: u16, sample_rate: u32) -> AudioFormat {
    let block_align = channels * 2;
    AudioFormat {
        format: WaveFormat::PCM,
        n_channels: channels,
        n_samples_per_sec: sample_rate,
        n_avg_bytes_per_sec: sample_rate * u32::from(block_align),
        n_block_align: block_align,
        bits_per_sample: 16,
        data: None,
    }
}

/// Android `AAudio` 宣告支持的 16-bit PCM 格式列表。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn default_android_pcm_formats() -> Vec<AudioFormat> {
    vec![
        pcm_format(2, 48_000),
        pcm_format(2, 44_100),
        pcm_format(1, 48_000),
        pcm_format(1, 44_100),
    ]
}

/// 从服务端提供的格式列表中筛选 `AAudio` 支持的 16-bit PCM 格式，优先 48kHz 立体声。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn select_android_pcm_formats(server_formats: &[AudioFormat]) -> Vec<AudioFormat> {
    let mut chosen: Vec<AudioFormat> = server_formats
        .iter()
        .filter(|fmt| {
            fmt.format == WaveFormat::PCM
                && fmt.bits_per_sample == 16
                && (1..=2).contains(&fmt.n_channels)
                && (8_000..=96_000).contains(&fmt.n_samples_per_sec)
        })
        .cloned()
        .collect();
    chosen.sort_by_key(|fmt| {
        let rate_prio = match fmt.n_samples_per_sec {
            48_000 => 0u8,
            44_100 => 1,
            _ => 2,
        };
        let ch_prio = if fmt.n_channels == 2 { 0u8 } else { 1 };
        (rate_prio, ch_prio)
    });
    chosen
}

/// 把小端 16-bit PCM 字节按左右声道增益缩放写入 `dst`（带饱和夹取）。
#[cfg_attr(not(target_os = "android"), allow(dead_code))]
pub fn scale_pcm_i16_into(
    src: &[u8],
    channels: u16,
    gain_left: f32,
    gain_right: f32,
    dst: &mut Vec<i16>,
) {
    dst.clear();
    let gain_l = gain_left.clamp(0.0, 1.0);
    let gain_r = gain_right.clamp(0.0, 1.0);
    let samples = src.len() / 2;
    dst.reserve(samples);
    if channels == 2 {
        for (idx, pair) in src.chunks_exact(2).enumerate() {
            let sample = f32::from(i16::from_le_bytes([pair[0], pair[1]]));
            let gain = if idx % 2 == 0 { gain_l } else { gain_r };
            let scaled = (sample * gain).round().clamp(-32768.0, 32767.0) as i16;
            dst.push(scaled);
        }
    } else {
        let mono_gain = (gain_l + gain_r) * 0.5;
        for pair in src.chunks_exact(2) {
            let sample = f32::from(i16::from_le_bytes([pair[0], pair[1]]));
            let scaled = (sample * mono_gain).round().clamp(-32768.0, 32767.0) as i16;
            dst.push(scaled);
        }
    }
}

#[cfg(target_os = "android")]
mod ndk_impl {
    use core::ffi::c_void;
    use core::ptr;
    use std::time::Duration;

    use ironrdp::rdpsnd::pdu::{AudioFormat, VolumePdu, WaveFormat};

    use super::scale_pcm_i16_into;

    const AAUDIO_OK: i32 = 0;
    const AAUDIO_ERROR_DISCONNECTED: i32 = -899;

    const AAUDIO_DIRECTION_OUTPUT: i32 = 0;
    const AAUDIO_FORMAT_PCM_I16: i32 = 1;
    const AAUDIO_SHARING_MODE_SHARED: i32 = 1;
    const AAUDIO_PERFORMANCE_MODE_LOW_LATENCY: i32 = 12;

    #[repr(C)]
    struct AAudioStreamBuilder {
        _private: [u8; 0],
    }

    #[repr(C)]
    struct AAudioStream {
        _private: [u8; 0],
    }

    #[link(name = "aaudio")]
    unsafe extern "C" {
        fn AAudio_createStreamBuilder(builder: *mut *mut AAudioStreamBuilder) -> i32;
        fn AAudioStreamBuilder_setDirection(builder: *mut AAudioStreamBuilder, direction: i32);
        fn AAudioStreamBuilder_setSampleRate(builder: *mut AAudioStreamBuilder, sample_rate: i32);
        fn AAudioStreamBuilder_setChannelCount(builder: *mut AAudioStreamBuilder, channel_count: i32);
        fn AAudioStreamBuilder_setFormat(builder: *mut AAudioStreamBuilder, format: i32);
        fn AAudioStreamBuilder_setSharingMode(builder: *mut AAudioStreamBuilder, sharing_mode: i32);
        fn AAudioStreamBuilder_setPerformanceMode(builder: *mut AAudioStreamBuilder, mode: i32);
        fn AAudioStreamBuilder_setBufferCapacityInFrames(
            builder: *mut AAudioStreamBuilder,
            num_frames: i32,
        );
        fn AAudioStreamBuilder_openStream(
            builder: *mut AAudioStreamBuilder,
            stream: *mut *mut AAudioStream,
        ) -> i32;
        fn AAudioStreamBuilder_delete(builder: *mut AAudioStreamBuilder) -> i32;

        fn AAudioStream_requestStart(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_requestStop(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_close(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_write(
            stream: *mut AAudioStream,
            buffer: *const c_void,
            num_frames: i32,
            timeout_nanoseconds: i64,
        ) -> i32;
        fn AAudioStream_getFramesPerBurst(stream: *mut AAudioStream) -> i32;
        fn AAudioStream_setBufferSizeInFrames(
            stream: *mut AAudioStream,
            num_frames: i32,
        ) -> i32;
    }

    #[derive(Debug)]
    pub struct AndroidAAudioBackend {
        stream: *mut AAudioStream,
        sample_rate: u32,
        channels: u16,
        muted: bool,
        gain_left: f32,
        gain_right: f32,
        scratch: Vec<i16>,
    }

    // SAFETY: `AAudioStream` 由本结构在 `Mutex` 保护下独占访问与关闭。
    unsafe impl Send for AndroidAAudioBackend {}

    impl AndroidAAudioBackend {
        pub fn new() -> Self {
            Self {
                stream: ptr::null_mut(),
                sample_rate: 0,
                channels: 0,
                muted: false,
                gain_left: 1.0,
                gain_right: 1.0,
                scratch: Vec::new(),
            }
        }

        pub fn set_muted(&mut self, muted: bool) {
            self.muted = muted;
        }

        pub fn set_volume(&mut self, volume: VolumePdu) {
            self.gain_left = f32::from(volume.volume_left) / 65535.0;
            self.gain_right = f32::from(volume.volume_right) / 65535.0;
        }

        pub fn playback_latency(&self) -> Duration {
            Duration::from_millis(25)
        }

        pub fn wave(&mut self, format: &AudioFormat, data: &[u8]) {
            if self.muted
                || format.format != WaveFormat::PCM
                || format.bits_per_sample != 16
                || !(1..=2).contains(&format.n_channels)
                || data.is_empty()
            {
                return;
            }

            if !self.ensure_stream(format.n_samples_per_sec, format.n_channels) {
                return;
            }

            let frames = i32::try_from(data.len() / usize::from(format.n_channels * 2)).unwrap_or(0);
            if frames <= 0 {
                return;
            }

            let ptr_to_write = if (self.gain_left - 1.0).abs() < 0.001
                && (self.gain_right - 1.0).abs() < 0.001
            {
                data.as_ptr().cast::<c_void>()
            } else {
                scale_pcm_i16_into(
                    data,
                    format.n_channels,
                    self.gain_left,
                    self.gain_right,
                    &mut self.scratch,
                );
                self.scratch.as_ptr().cast::<c_void>()
            };

            // SAFETY: `self.stream` 有效，非阻塞写入（timeout=0）绝不阻塞渲染线程。
            let written = unsafe { AAudioStream_write(self.stream, ptr_to_write, frames, 0) };
            if written == AAUDIO_ERROR_DISCONNECTED {
                crate::android::log_info("AAudio 输出设备断开，将在下一包重开流");
                self.close();
            }
        }

        pub fn close(&mut self) {
            if !self.stream.is_null() {
                // SAFETY: `self.stream` 来自 `AAudioStreamBuilder_openStream`。
                unsafe {
                    AAudioStream_requestStop(self.stream);
                    AAudioStream_close(self.stream);
                }
                self.stream = ptr::null_mut();
                self.sample_rate = 0;
                self.channels = 0;
            }
        }

        fn ensure_stream(&mut self, sample_rate: u32, channels: u16) -> bool {
            if !self.stream.is_null()
                && self.sample_rate == sample_rate
                && self.channels == channels
            {
                return true;
            }
            self.close();

            let mut builder: *mut AAudioStreamBuilder = ptr::null_mut();
            // SAFETY: `builder` 为有效栈指针。
            let create_res = unsafe { AAudio_createStreamBuilder(&mut builder) };
            if create_res != AAUDIO_OK || builder.is_null() {
                crate::android::log_info(&format!("AAudio_createStreamBuilder 失败: {create_res}"));
                return false;
            }

            let rate_i32 = i32::try_from(sample_rate).unwrap_or(48_000);
            let ch_i32 = i32::from(channels);
            // SAFETY: `builder` 有效。
            unsafe {
                AAudioStreamBuilder_setDirection(builder, AAUDIO_DIRECTION_OUTPUT);
                AAudioStreamBuilder_setSampleRate(builder, rate_i32);
                AAudioStreamBuilder_setChannelCount(builder, ch_i32);
                AAudioStreamBuilder_setFormat(builder, AAUDIO_FORMAT_PCM_I16);
                AAudioStreamBuilder_setSharingMode(builder, AAUDIO_SHARING_MODE_SHARED);
                AAudioStreamBuilder_setPerformanceMode(builder, AAUDIO_PERFORMANCE_MODE_LOW_LATENCY);
                AAudioStreamBuilder_setBufferCapacityInFrames(builder, rate_i32 / 2);
            }

            let mut stream: *mut AAudioStream = ptr::null_mut();
            // SAFETY: `builder` 与 `stream` 均有效。
            let open_res = unsafe { AAudioStreamBuilder_openStream(builder, &mut stream) };
            unsafe {
                AAudioStreamBuilder_delete(builder);
            }
            if open_res != AAUDIO_OK || stream.is_null() {
                crate::android::log_info(&format!("AAudioStreamBuilder_openStream 失败: {open_res}"));
                return false;
            }

            // SAFETY: `stream` 有效。
            unsafe {
                let burst = AAudioStream_getFramesPerBurst(stream).max(64);
                let target_buf = (burst * 4).clamp(burst, (rate_i32 / 4).max(burst));
                AAudioStream_setBufferSizeInFrames(stream, target_buf);
                let start_res = AAudioStream_requestStart(stream);
                if start_res != AAUDIO_OK {
                    crate::android::log_info(&format!("AAudioStream_requestStart 失败: {start_res}"));
                    AAudioStream_close(stream);
                    return false;
                }
            }

            self.stream = stream;
            self.sample_rate = sample_rate;
            self.channels = channels;
            crate::android::log_info(&format!(
                "AAudio 音频流已启动: {}Hz {}ch PCM16",
                sample_rate, channels
            ));
            true
        }
    }

    impl Drop for AndroidAAudioBackend {
        fn drop(&mut self) {
            self.close();
        }
    }
}

#[cfg(target_os = "android")]
pub use ndk_impl::AndroidAAudioBackend;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn selects_and_prioritizes_pcm16_formats() {
        let server = vec![
            AudioFormat {
                format: WaveFormat::OPUS,
                ..pcm_format(2, 48_000)
            },
            pcm_format(1, 44_100),
            pcm_format(2, 48_000),
            AudioFormat {
                bits_per_sample: 8,
                ..pcm_format(1, 22_050)
            },
        ];
        let chosen = select_android_pcm_formats(&server);
        assert_eq!(chosen.len(), 2);
        assert_eq!(chosen[0].n_samples_per_sec, 48_000);
        assert_eq!(chosen[0].n_channels, 2);
        assert_eq!(chosen[1].n_samples_per_sec, 44_100);
    }

    #[test]
    fn scales_stereo_pcm16_per_channel_with_clamping() {
        let samples = [10_000i16.to_le_bytes(), (-10_000i16).to_le_bytes()].concat();
        let mut out = Vec::new();
        scale_pcm_i16_into(&samples, 2, 0.5, 0.25, &mut out);
        assert_eq!(out, vec![5_000, -2_500]);
    }

    #[test]
    fn scales_mono_pcm16_to_zero_when_muted() {
        let samples = [12_345i16.to_le_bytes(), (-6_789i16).to_le_bytes()].concat();
        let mut out = Vec::new();
        scale_pcm_i16_into(&samples, 1, 0.0, 0.0, &mut out);
        assert_eq!(out, vec![0, 0]);
    }
}
