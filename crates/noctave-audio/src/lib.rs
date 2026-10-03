//! Bounded, lock-free microphone capture. No DSP or allocation in the callback.
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use rtrb::{Consumer, Producer, RingBuffer};
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicU64, Ordering},
};
use std::time::Duration;

#[derive(Debug, thiserror::Error)]
pub enum AudioError {
    #[error("No microphone is available. Connect a microphone and try again.")]
    NoDevice,
    #[error("Microphone error: {0}")]
    Backend(#[from] cpal::Error),
    #[error("This microphone uses an unsupported sample format: {0}")]
    UnsupportedFormat(SampleFormat),
    #[error("The microphone reported an invalid sample rate or channel count.")]
    InvalidConfig,
}

pub struct Capture {
    _stream: cpal::Stream,
    pub samples: Consumer<f32>,
    pub sample_rate: u32,
    pub device_name: String,
    pub failed: Arc<AtomicBool>,
    pub dropped_samples: Arc<AtomicU64>,
}

impl Capture {
    pub fn open() -> Result<Self, AudioError> {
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
            _stream: stream,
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
