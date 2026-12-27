//! Bounded, lock-free microphone capture and lightweight offline reference tone playback.
//!
//! No DSP or heap allocation runs inside the audio input callback. On Android
//! API 28+, capture prefers AAudio `InputPreset::VoiceRecognition` with
//! `LowLatency` (flat +/-3 dB response with usable hardware mic preamp gain),
//! falling back to `Generic`, `Unprocessed`, and `cpal`.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use rtrb::{Consumer, Producer, RingBuffer};
use std::f32::consts::TAU;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("No microphone is available. Connect a microphone and try again.")]
    NoDevice,
    #[error("No audio output device is available for reference tone playback.")]
    NoOutputDevice,
    #[error("Microphone error: {0}")]
    Backend(#[from] cpal::Error),
    #[error("This microphone uses an unsupported sample format: {0}")]
    UnsupportedFormat(SampleFormat),
    #[error("The microphone reported an invalid sample rate or channel count.")]
    InvalidConfig,
    #[error("Reference tone frequency must be finite and between 20 and 4000 Hz.")]
    InvalidToneFrequency,
}

#[allow(dead_code)]
enum InputStreamHandle {
    Cpal(cpal::Stream),
    #[cfg(target_os = "android")]
    AndroidAAudio(android_aaudio::AndroidStream),
}

pub struct Capture {
    _stream: InputStreamHandle,
    pub samples: Consumer<f32>,
    pub sample_rate: u32,
    pub device_name: String,
    pub failed: Arc<AtomicBool>,
    pub dropped_samples: Arc<AtomicU64>,
}

impl Capture {
    pub fn open() -> Result<Self, AudioError> {
        #[cfg(target_os = "android")]
        if let Ok(native) = android_aaudio::open_preferred() {
            return Ok(native);
        }
        Self::open_cpal()
    }

    /// Secondary capture path used automatically if the primary Android AAudio
    /// preset streams pure digital silence on an OEM Audio HAL.
    pub fn open_fallback() -> Result<Self, AudioError> {
        #[cfg(target_os = "android")]
        if let Ok(native) = android_aaudio::open_fallback_i16() {
            return Ok(native);
        }
        Self::open_cpal()
    }

    fn open_cpal() -> Result<Self, AudioError> {
        let host = cpal::default_host();
        let device = host.default_input_device().ok_or(AudioError::NoDevice)?;
        let supported = device.default_input_config()?;
        let config = supported.config();
        if config.channels == 0 || !(8_000..=192_000).contains(&config.sample_rate) {
            return Err(AudioError::InvalidConfig);
        }
        let (producer, consumer) = RingBuffer::new(config.sample_rate as usize / 2);
        let failed = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let stream = match supported.sample_format() {
            SampleFormat::F32 => {
                build::<f32>(&device, config, producer, failed.clone(), dropped.clone())?
            }
            SampleFormat::F64 => {
                build::<f64>(&device, config, producer, failed.clone(), dropped.clone())?
            }
            SampleFormat::I16 => {
                build::<i16>(&device, config, producer, failed.clone(), dropped.clone())?
            }
            SampleFormat::I32 => {
                build::<i32>(&device, config, producer, failed.clone(), dropped.clone())?
            }
            SampleFormat::U16 => {
                build::<u16>(&device, config, producer, failed.clone(), dropped.clone())?
            }
            format => return Err(AudioError::UnsupportedFormat(format)),
        };
        stream.play()?;
        Ok(Self {
            _stream: InputStreamHandle::Cpal(stream),
            samples: consumer,
            sample_rate: config.sample_rate,
            device_name: device.to_string(),
            failed,
            dropped_samples: dropped,
        })
    }
}

fn build<T>(
    device: &cpal::Device,
    config: StreamConfig,
    mut producer: Producer<f32>,
    failed: Arc<AtomicBool>,
    dropped: Arc<AtomicU64>,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            let mut lost = 0;
            for frame in data.chunks_exact(channels) {
                let sample =
                    frame.iter().map(|s| s.to_sample::<f32>()).sum::<f32>() / channels as f32;
                if producer
                    .push(if sample.is_finite() { sample } else { 0.0 })
                    .is_err()
                {
                    lost += 1;
                }
            }
            if lost > 0 {
                dropped.fetch_add(lost, Ordering::Relaxed);
            }
        },
        move |_| {
            failed.store(true, Ordering::Release);
        },
        Some(Duration::from_secs(3)),
    )
}

#[cfg(target_os = "android")]
mod android_aaudio {
    use super::*;
    use ndk::audio::{
        AudioCallbackResult, AudioContentType, AudioDirection, AudioFormat, AudioInputPreset,
        AudioPerformanceMode, AudioSharingMode, AudioStream, AudioStreamBuilder, AudioUsage,
    };

    pub(super) struct AndroidStream(AudioStream);

    impl Drop for AndroidStream {
        fn drop(&mut self) {
            let _ = self.0.request_stop();
        }
    }

    pub(super) fn open_preferred() -> Result<Capture, AudioError> {
        // Android CDD mandates VoiceRecognition has a flat +/-3 dB response
        // (100 Hz - 4 kHz) without destructive echo cancellation while keeping
        // usable hardware preamp gain. Many OEM HALs (vivo/iQOO/Samsung) return
        // -24 dB or near-silence on Unprocessed, so prefer VoiceRecognition
        // first, then Generic, then Unprocessed.
        for (preset, label) in [
            (
                AudioInputPreset::VoiceRecognition,
                "AAudio VoiceRecognition",
            ),
            (AudioInputPreset::Generic, "AAudio Generic"),
            (AudioInputPreset::Unprocessed, "AAudio Unprocessed"),
        ] {
            for (format, suffix) in [
                (AudioFormat::PCM_Float, "f32"),
                (AudioFormat::PCM_I16, "i16"),
            ] {
                if let Ok(capture) = try_open(preset, &format!("{label} ({suffix})"), format) {
                    return Ok(capture);
                }
            }
        }
        Err(AudioError::NoDevice)
    }

    pub(super) fn open_fallback_i16() -> Result<Capture, AudioError> {
        for (preset, label) in [
            (AudioInputPreset::Generic, "AAudio Generic (i16 fallback)"),
            (
                AudioInputPreset::VoiceRecognition,
                "AAudio VoiceRecognition (i16 fallback)",
            ),
        ] {
            if let Ok(capture) = try_open(preset, label, AudioFormat::PCM_I16) {
                return Ok(capture);
            }
        }
        Err(AudioError::NoDevice)
    }

    fn try_open(
        preset: AudioInputPreset,
        label: &str,
        format: AudioFormat,
    ) -> Result<Capture, AudioError> {
        let (mut producer, consumer) = RingBuffer::new(48_000);
        let failed = Arc::new(AtomicBool::new(false));
        let dropped = Arc::new(AtomicU64::new(0));
        let err_flag = failed.clone();
        let drop_counter = dropped.clone();

        let builder = AudioStreamBuilder::new()
            .map_err(|_| AudioError::NoDevice)?
            .direction(AudioDirection::Input)
            .sharing_mode(AudioSharingMode::Shared)
            .performance_mode(AudioPerformanceMode::LowLatency)
            .input_preset(preset)
            .channel_count(1)
            .format(format);

        let stream = builder
            .data_callback(Box::new(move |stream, data, num_frames| {
                let channels = stream.channel_count().max(1) as usize;
                let frames = num_frames.max(0) as usize;
                let total = frames.saturating_mul(channels);
                let mut lost = 0_u64;
                match stream.format() {
                    AudioFormat::PCM_Float => {
                        let slice =
                            unsafe { std::slice::from_raw_parts(data.cast::<f32>(), total) };
                        for frame in slice.chunks_exact(channels) {
                            let sample = frame.iter().copied().sum::<f32>() / channels as f32;
                            if producer
                                .push(if sample.is_finite() { sample } else { 0.0 })
                                .is_err()
                            {
                                lost += 1;
                            }
                        }
                    }
                    AudioFormat::PCM_I16 => {
                        let slice =
                            unsafe { std::slice::from_raw_parts(data.cast::<i16>(), total) };
                        for frame in slice.chunks_exact(channels) {
                            let sample = frame.iter().map(|&s| f32::from(s) / 32768.0).sum::<f32>()
                                / channels as f32;
                            if producer
                                .push(if sample.is_finite() { sample } else { 0.0 })
                                .is_err()
                            {
                                lost += 1;
                            }
                        }
                    }
                    _ => return AudioCallbackResult::Stop,
                }
                if lost > 0 {
                    drop_counter.fetch_add(lost, Ordering::Relaxed);
                }
                AudioCallbackResult::Continue
            }))
            .error_callback(Box::new(move |_stream, _error| {
                err_flag.store(true, Ordering::Release);
            }))
            .open_stream()
            .map_err(|_| AudioError::NoDevice)?;

        let sample_rate = stream.sample_rate();
        if !(8_000..=192_000).contains(&sample_rate) {
            return Err(AudioError::InvalidConfig);
        }
        stream.request_start().map_err(|_| AudioError::NoDevice)?;
        Ok(Capture {
            _stream: InputStreamHandle::AndroidAAudio(AndroidStream(stream)),
            samples: consumer,
            sample_rate: sample_rate as u32,
            device_name: label.into(),
            failed,
            dropped_samples: dropped,
        })
    }

    pub(super) fn play_samples_async(
        samples_fn: impl FnOnce(u32) -> Vec<f32> + Send + 'static,
        token: u64,
    ) -> Result<Duration, AudioError> {
        let preview = samples_fn(48_000);
        if preview.is_empty() {
            return Err(AudioError::InvalidToneFrequency);
        }
        let duration = Duration::from_secs_f32(preview.len() as f32 / 48_000.0);
        std::thread::spawn(move || {
            let _ = play_aaudio_blocking(preview, 48_000, token);
        });
        Ok(duration)
    }

    fn play_aaudio_blocking(
        samples_48k: Vec<f32>,
        src_rate: u32,
        token: u64,
    ) -> Result<(), AudioError> {
        for format in [AudioFormat::PCM_Float, AudioFormat::PCM_I16] {
            if try_play_aaudio(&samples_48k, src_rate, format, token).is_ok() {
                return Ok(());
            }
        }
        Err(AudioError::NoOutputDevice)
    }

    fn try_play_aaudio(
        samples_src: &[f32],
        src_rate: u32,
        format: AudioFormat,
        token: u64,
    ) -> Result<(), AudioError> {
        let finished = Arc::new(AtomicBool::new(false));
        let done_flag = finished.clone();
        let samples = Arc::new(samples_src.to_vec());
        let cursor = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let cancel_fade = Arc::new(std::sync::atomic::AtomicUsize::new(0));

        let cb_samples = samples.clone();
        let cb_cursor = cursor.clone();
        let cb_fade = cancel_fade.clone();

        // Use standard media buffer (PerformanceMode::None) + native stereo (2ch)
        // so playback never underruns or buzzes while AAudio input & Skia run concurrently.
        let stream = AudioStreamBuilder::new()
            .map_err(|_| AudioError::NoOutputDevice)?
            .direction(AudioDirection::Output)
            .sharing_mode(AudioSharingMode::Shared)
            .performance_mode(AudioPerformanceMode::None)
            .usage(AudioUsage::Media)
            .content_type(AudioContentType::Music)
            .channel_count(2)
            .format(format)
            .data_callback(Box::new(move |stream, data, num_frames| {
                let channels = stream.channel_count().max(1) as usize;
                let frames = num_frames.max(0) as usize;
                let total = frames.saturating_mul(channels);
                let out_sr = stream.sample_rate().max(8_000) as u32;
                let cancelled = PLAYBACK_TOKEN.load(Ordering::Acquire) != token;
                let fade_len = (out_sr as usize / 125).max(64); // 8 ms soft cancel ramp
                let mut fade_pos = cb_fade.load(Ordering::Relaxed);
                let mut pos = cb_cursor.load(Ordering::Relaxed);
                let len = cb_samples.len();
                let same_rate = out_sr == src_rate;
                let ratio = src_rate as f64 / out_sr as f64;
                let mut ended = false;

                let mut next_sample = || -> f32 {
                    let raw = if same_rate {
                        if pos < len {
                            cb_samples[pos]
                        } else {
                            ended = true;
                            0.0
                        }
                    } else {
                        let src_pos = pos as f64 * ratio;
                        let idx = src_pos as usize;
                        if idx + 1 < len {
                            let frac = (src_pos - idx as f64) as f32;
                            cb_samples[idx] + frac * (cb_samples[idx + 1] - cb_samples[idx])
                        } else {
                            ended = true;
                            0.0
                        }
                    };
                    pos = pos.saturating_add(1);
                    if cancelled {
                        if fade_pos < fade_len {
                            let gain = 1.0 - (fade_pos as f32 / fade_len as f32);
                            fade_pos += 1;
                            raw * gain
                        } else {
                            ended = true;
                            0.0
                        }
                    } else {
                        raw
                    }
                };

                match stream.format() {
                    AudioFormat::PCM_Float => {
                        let out =
                            unsafe { std::slice::from_raw_parts_mut(data.cast::<f32>(), total) };
                        for frame in out.chunks_exact_mut(channels) {
                            let sample = next_sample();
                            for slot in frame.iter_mut() {
                                *slot = sample;
                            }
                        }
                    }
                    AudioFormat::PCM_I16 => {
                        let out =
                            unsafe { std::slice::from_raw_parts_mut(data.cast::<i16>(), total) };
                        for frame in out.chunks_exact_mut(channels) {
                            let converted = (next_sample().clamp(-1.0, 1.0) * 32767.0) as i16;
                            for slot in frame.iter_mut() {
                                *slot = converted;
                            }
                        }
                    }
                    _ => {
                        done_flag.store(true, Ordering::Release);
                        return AudioCallbackResult::Stop;
                    }
                }
                cb_cursor.store(pos, Ordering::Relaxed);
                cb_fade.store(fade_pos, Ordering::Relaxed);
                if ended {
                    done_flag.store(true, Ordering::Release);
                    AudioCallbackResult::Stop
                } else {
                    AudioCallbackResult::Continue
                }
            }))
            .open_stream()
            .map_err(|_| AudioError::NoOutputDevice)?;

        stream
            .request_start()
            .map_err(|_| AudioError::NoOutputDevice)?;
        let deadline = std::time::Instant::now()
            + Duration::from_secs_f32(samples.len() as f32 / src_rate as f32)
            + Duration::from_millis(160);
        while !finished.load(Ordering::Acquire) && std::time::Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(12));
        }
        let _ = stream.request_stop();
        Ok(())
    }
}

static PLAYBACK_TOKEN: AtomicU64 = AtomicU64::new(0);

// Pitch-calibrated CC0 1.0 studio acoustic steel guitar open-string bank (22,050 Hz mono 16-bit LE PCM).
// Source: Meta Open Sound "Meta Steel Guitar" (facebookincubator/Meta-open-sound, CC0-1.0).
const GUITAR_BANK_RATE: f64 = 22_050.0;
const GUITAR_BANK: &[(f32, &[u8])] = &[
    (82.406_89, include_bytes!("../assets/guitar_e2.pcm")),
    (110.000_00, include_bytes!("../assets/guitar_a2.pcm")),
    (146.832_38, include_bytes!("../assets/guitar_d3.pcm")),
    (195.997_72, include_bytes!("../assets/guitar_g3.pcm")),
    (246.941_65, include_bytes!("../assets/guitar_b3.pcm")),
    (329.627_56, include_bytes!("../assets/guitar_e4.pcm")),
];

fn decode_pcm_i16_le(bytes: &[u8]) -> Vec<f32> {
    let (chunks, _) = bytes.as_chunks::<2>();
    let mut out = Vec::with_capacity(chunks.len());
    for &chunk in chunks {
        let sample = i16::from_le_bytes(chunk);
        out.push(f32::from(sample) / 32_768.0);
    }
    out
}

fn catmull_rom(samples: &[f32], pos: f64) -> f32 {
    let n = samples.len();
    if n == 0 {
        return 0.0;
    }
    let i = pos.floor() as isize;
    let t = (pos - i as f64) as f32;
    let at = |idx: isize| samples[idx.clamp(0, (n - 1) as isize) as usize];
    let (p0, p1, p2, p3) = (at(i - 1), at(i), at(i + 1), at(i + 2));
    let t2 = t * t;
    let t3 = t2 * t;
    0.5 * ((2.0 * p1)
        + (-p0 + p2) * t
        + (2.0 * p0 - 5.0 * p1 + 4.0 * p2 - p3) * t2
        + (-p0 + 3.0 * p1 - 3.0 * p2 + p3) * t3)
}

/// Render a clean, pitch-calibrated CC0 studio acoustic guitar pluck at `frequency_hz`.
/// Picks the nearest open-string 16-bit PCM recording and applies cubic Hermite
/// resampling so any tuning preset or A4 reference (432/440/442/444 Hz) is exact.
pub fn synthesize_reference_tone(
    frequency_hz: f32,
    sample_rate: u32,
    duration_secs: f32,
) -> Vec<f32> {
    if !frequency_hz.is_finite()
        || !(20.0..=4_000.0).contains(&frequency_hz)
        || !(8_000..=192_000).contains(&sample_rate)
        || !duration_secs.is_finite()
        || duration_secs <= 0.0
    {
        return Vec::new();
    }
    let target_log = frequency_hz.log2();
    let &(base_hz, raw_pcm) = GUITAR_BANK
        .iter()
        .min_by(|a, b| {
            (a.0.log2() - target_log)
                .abs()
                .total_cmp(&(b.0.log2() - target_log).abs())
        })
        .unwrap_or(&GUITAR_BANK[0]);
    let decoded = decode_pcm_i16_le(raw_pcm);
    let count = ((sample_rate as f32 * duration_secs.min(3.0)) as usize).max(1);
    let step = (GUITAR_BANK_RATE / f64::from(sample_rate))
        * (f64::from(frequency_hz) / f64::from(base_hz));
    let fade_in = ((sample_rate as f32 * 0.003) as usize).max(1);
    let fade_out = ((sample_rate as f32 * 0.06) as usize).max(1);
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let pos = index as f64 * step;
        let raw = if pos < (decoded.len().saturating_sub(2)) as f64 {
            catmull_rom(&decoded, pos)
        } else {
            0.0
        };
        let attack = if index < fade_in {
            index as f32 / fade_in as f32
        } else {
            1.0
        };
        let tail_idx = count - 1 - index;
        let release = if tail_idx < fade_out {
            tail_idx as f32 / fade_out as f32
        } else {
            1.0
        };
        out.push((raw * attack * release * 0.85).clamp(-0.95, 0.95));
    }
    out
}

/// Synthesize a subtle, non-fatiguing harmonic confirmation chime for in-tune locks.
pub fn synthesize_in_tune_chime(sample_rate: u32) -> Vec<f32> {
    if !(8_000..=192_000).contains(&sample_rate) {
        return Vec::new();
    }
    let duration = 0.22_f32;
    let count = (sample_rate as f32 * duration) as usize;
    let mut out = Vec::with_capacity(count);
    for index in 0..count {
        let t = index as f32 / sample_rate as f32;
        let attack = (t / 0.008).min(1.0);
        let env = attack * (-t * 15.0).exp();
        // Gentle A5 + E6 fifth interval chime.
        let s = 0.65 * (TAU * 880.0 * t).sin() + 0.35 * (TAU * 1318.51 * t).sin();
        out.push((s * env * 0.25).clamp(-0.95, 0.95));
    }
    out
}

/// Play a short pre-synthesized mono buffer asynchronously on the default output device.
/// Any previous reference pluck is cleanly interrupted so rapid string taps never clip.
pub fn play_samples_async(
    samples_fn: impl FnOnce(u32) -> Vec<f32> + Send + 'static,
) -> Result<Duration, AudioError> {
    let token = PLAYBACK_TOKEN
        .fetch_add(1, Ordering::AcqRel)
        .wrapping_add(1);
    #[cfg(target_os = "android")]
    {
        return android_aaudio::play_samples_async(samples_fn, token);
    }
    #[cfg(not(target_os = "android"))]
    {
        let host = cpal::default_host();
        let device = host
            .default_output_device()
            .ok_or(AudioError::NoOutputDevice)?;
        let supported = device.default_output_config()?;
        let config = supported.config();
        let sample_rate = config.sample_rate;
        let samples = samples_fn(sample_rate);
        if samples.is_empty() {
            return Err(AudioError::InvalidToneFrequency);
        }
        let duration = Duration::from_secs_f32(samples.len() as f32 / sample_rate as f32);
        let format = supported.sample_format();
        std::thread::spawn(move || {
            let _ = play_blocking(device, config, format, samples, token);
        });
        Ok(duration)
    }
}

pub fn play_reference_tone_async(frequency_hz: f32) -> Result<Duration, AudioError> {
    if !frequency_hz.is_finite() || !(20.0..=4_000.0).contains(&frequency_hz) {
        return Err(AudioError::InvalidToneFrequency);
    }
    play_samples_async(move |rate| synthesize_reference_tone(frequency_hz, rate, 1.10))
}

pub fn play_in_tune_chime_async() -> Result<Duration, AudioError> {
    play_samples_async(synthesize_in_tune_chime)
}

#[cfg(not(target_os = "android"))]
fn play_blocking(
    device: cpal::Device,
    config: StreamConfig,
    format: SampleFormat,
    samples: Vec<f32>,
    token: u64,
) -> Result<(), AudioError> {
    let duration = Duration::from_secs_f32(samples.len() as f32 / config.sample_rate as f32);
    let stream = match format {
        SampleFormat::F32 => build_output::<f32>(&device, config, samples, token)?,
        SampleFormat::F64 => build_output::<f64>(&device, config, samples, token)?,
        SampleFormat::I16 => build_output::<i16>(&device, config, samples, token)?,
        SampleFormat::I32 => build_output::<i32>(&device, config, samples, token)?,
        SampleFormat::U16 => build_output::<u16>(&device, config, samples, token)?,
        other => return Err(AudioError::UnsupportedFormat(other)),
    };
    stream.play()?;
    let deadline = std::time::Instant::now() + duration + Duration::from_millis(60);
    while PLAYBACK_TOKEN.load(Ordering::Acquire) == token && std::time::Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(12));
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn build_output<T>(
    device: &cpal::Device,
    config: StreamConfig,
    samples: Vec<f32>,
    token: u64,
) -> Result<cpal::Stream, cpal::Error>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels.max(1) as usize;
    let mut cursor = 0usize;
    device.build_output_stream(
        config,
        move |data: &mut [T], _| {
            let cancelled = PLAYBACK_TOKEN.load(Ordering::Acquire) != token;
            for frame in data.chunks_exact_mut(channels) {
                let sample = if cancelled {
                    0.0
                } else {
                    samples.get(cursor).copied().unwrap_or(0.0)
                };
                cursor = cursor.saturating_add(1);
                let converted = T::from_sample(sample);
                for slot in frame.iter_mut() {
                    *slot = converted;
                }
            }
        },
        |_| {},
        Some(Duration::from_secs(2)),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_tone_is_finite_bounded_and_decays_smoothly() {
        let samples = synthesize_reference_tone(82.4069, 48_000, 1.0);
        assert_eq!(samples.len(), 48_000);
        assert!(samples.iter().all(|s| s.is_finite() && s.abs() <= 0.95));
        let early_rms = (samples[2_000..6_000].iter().map(|s| s * s).sum::<f32>() / 4_000.0).sqrt();
        let tail_rms =
            (samples[46_000..48_000].iter().map(|s| s * s).sum::<f32>() / 2_000.0).sqrt();
        assert!(early_rms > 0.1, "early_rms={early_rms}");
        assert!(tail_rms < early_rms * 0.25, "tail_rms={tail_rms}");
        assert!(samples[0].abs() < 1e-4);
        assert!(samples.last().unwrap().abs() < 1e-2);
    }

    #[test]
    fn reference_tone_rejects_invalid_inputs_and_chime_is_valid() {
        assert!(synthesize_reference_tone(0.0, 48_000, 1.0).is_empty());
        assert!(synthesize_reference_tone(f32::NAN, 48_000, 1.0).is_empty());
        assert!(synthesize_reference_tone(440.0, 0, 1.0).is_empty());
        let chime = synthesize_in_tune_chime(48_000);
        assert!(!chime.is_empty());
        assert!(chime.iter().all(|s| s.is_finite() && s.abs() <= 0.95));
    }
}
