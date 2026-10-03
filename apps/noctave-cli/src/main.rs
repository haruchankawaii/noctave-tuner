use anyhow::{Context, Result, bail, ensure};
use noctave_dsp::FirDecimator;
use noctave_pitch::{PitchState, YinDetector};
use noctave_presets::built_in_presets;
use noctave_tuner_core::{NoteNaming, ReferencePitch, cents_between, frequency_to_note};
use std::{f32::consts::TAU, time::Instant};

struct Options {
    tone: Option<f32>,
    wav: Option<String>,
    reference: f32,
    sample_rate: u32,
    preset: Option<String>,
    list: bool,
    benchmark: bool,
}

fn help() {
    println!(
        "Noctave Tuner · offline pitch prototype\n\nUsage:\n  noctave-cli --tone 82.4069 [--sample-rate 48000]\n  noctave-cli --wav guitar.wav\n  noctave-cli --list-presets\n  noctave-cli --benchmark\n\nOptions:\n  --reference 432            A4 reference frequency (default 440)\n  --preset <id>              Match notes to a built-in tuning\n  --sample-rate <Hz>         Synthetic sample rate (8000–192000)\n\nWAV input: mono/stereo integer PCM or 32-bit float. Audio is processed locally."
    );
}

fn options() -> Result<Option<Options>> {
    let mut args = std::env::args().skip(1);
    let mut options = Options {
        tone: None,
        wav: None,
        reference: 440.0,
        sample_rate: 48_000,
        preset: None,
        list: false,
        benchmark: false,
    };
    let mut any = false;
    while let Some(arg) = args.next() {
        any = true;
        let mut value = || args.next().with_context(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--help" | "-h" => {
                help();
                return Ok(None);
            }
            "--tone" => options.tone = Some(value()?.parse().context("invalid tone frequency")?),
            "--wav" => options.wav = Some(value()?),
            "--reference" => {
                options.reference = value()?.parse().context("invalid A4 reference")?
            }
            "--sample-rate" => {
                options.sample_rate = value()?.parse().context("invalid sample rate")?
            }
            "--preset" => options.preset = Some(value()?),
            "--list-presets" => options.list = true,
            "--benchmark" => options.benchmark = true,
            _ => bail!("Unknown option {arg}. Use --help."),
        }
    }
    if !any {
        help();
        return Ok(None);
    }
    ReferencePitch::new(options.reference)?;
    ensure!(
        (8_000..=192_000).contains(&options.sample_rate),
        "sample rate must be 8000–192000 Hz"
    );
    let modes = usize::from(options.tone.is_some())
        + usize::from(options.wav.is_some())
        + usize::from(options.list)
        + usize::from(options.benchmark);
    ensure!(
        modes == 1,
        "Choose exactly one of --tone, --wav, --list-presets or --benchmark."
    );
    Ok(Some(options))
}

fn tone(hz: f32, rate: u32, count: usize) -> Vec<f32> {
    (0..count)
        .map(|i| 0.6 * (TAU * hz * i as f32 / rate as f32).sin())
        .collect()
}

fn print_pitch(state: PitchState, options: &Options) -> Result<()> {
    if let PitchState::Detected(pitch) = state {
        let note = frequency_to_note(pitch.frequency_hz, options.reference)?;
        if let Some(id) = &options.preset {
            let presets = built_in_presets();
            let preset = presets
                .iter()
                .find(|p| &p.id == id)
                .with_context(|| format!("Unknown preset {id}. Use --list-presets."))?;
            let reference = ReferencePitch::new(options.reference)?;
            let best = preset
                .tuning
                .targets
                .iter()
                .map(|target| {
                    let hz = target.frequency(reference)?;
                    Ok((target, cents_between(pitch.frequency_hz, hz)?))
                })
                .collect::<Result<Vec<_>, noctave_tuner_core::TunerError>>()?
                .into_iter()
                .min_by(|a, b| a.1.abs().total_cmp(&b.1.abs()))
                .context("empty preset")?;
            println!(
                "{} · string {} · {:.2} Hz · {:+.1} cents · confidence {:.3}",
                best.0.note()?.name(NoteNaming::Sharps),
                best.0.label,
                pitch.frequency_hz,
                best.1,
                pitch.confidence
            );
        } else {
            println!(
                "{} · {:.2} Hz · {:+.1} cents · confidence {:.3}",
                note.note.name(NoteNaming::Sharps),
                pitch.frequency_hz,
                note.cents,
                pitch.confidence
            );
        }
    } else {
        println!("{state:?}");
    }
    Ok(())
}

fn analyze_wav(path: &str, options: &Options) -> Result<()> {
    let mut reader =
        hound::WavReader::open(path).with_context(|| format!("Cannot open WAV {path}"))?;
    let spec = reader.spec();
    ensure!(
        spec.channels > 0 && spec.channels <= 32,
        "unsupported WAV channel count"
    );
    ensure!(
        (8_000..=192_000).contains(&spec.sample_rate),
        "unsupported WAV sample rate"
    );
    ensure!(
        spec.bits_per_sample > 0 && spec.bits_per_sample <= 32,
        "WAV must use at most 32-bit samples"
    );
    let size = (spec.sample_rate as usize * 160 / 1000).max(1024);
    let mut frame = Vec::with_capacity(size);
    let mut detector = YinDetector::new(16.0, 5000.0_f32.min(spec.sample_rate as f32 * 0.4));
    let mut channel = 0_u16;
    let mut sum = 0.0;
    let mut consume = |sample: f32| -> Result<()> {
        ensure!(sample.is_finite(), "WAV contains non-finite audio samples");
        sum += sample;
        channel += 1;
        if channel == spec.channels {
            frame.push(sum / spec.channels as f32);
            sum = 0.0;
            channel = 0;
            if frame.len() == size {
                print_pitch(detector.detect(&frame, spec.sample_rate), options)?;
                let hop = size / 2;
                frame.copy_within(hop.., 0);
                frame.truncate(size - hop);
            }
        }
        Ok(())
    };
    match spec.sample_format {
        hound::SampleFormat::Float => {
            for sample in reader.samples::<f32>() {
                consume(sample?)?;
            }
        }
        hound::SampleFormat::Int => {
            let scale = 2_f32.powi(spec.bits_per_sample as i32 - 1);
            for sample in reader.samples::<i32>() {
                consume(sample? as f32 / scale)?;
            }
        }
    }
    ensure!(channel == 0, "WAV contains an incomplete channel frame");
    if !frame.is_empty() {
        print_pitch(detector.detect(&frame, spec.sample_rate), options)?;
    }
    Ok(())
}

fn benchmark(options: &Options) -> Result<()> {
    println!(
        "YIN synthetic benchmark · {} Hz sample rate · 10 estimates per note",
        options.sample_rate
    );
    for hz in [30.8677, 41.2034, 82.4069, 110.0, 440.0, 1318.51] {
        let size = (options.sample_rate as usize * 160 / 1000).max(1024);
        let input = tone(hz, options.sample_rate, size);
        let mut filter = FirDecimator::new(options.sample_rate, 19_200);
        let rate = filter.output_sample_rate();
        let samples = input
            .iter()
            .filter_map(|s| filter.push(*s))
            .collect::<Vec<_>>();
        let mut detector = YinDetector::new(20.0, 1600.0);
        let _ = detector.detect(&samples, rate); // warm buffers
        let start = Instant::now();
        let mut errors = Vec::new();
        for _ in 0..10 {
            if let PitchState::Detected(pitch) = detector.detect(&samples, rate) {
                errors.push(cents_between(pitch.frequency_hz, hz)?.abs());
            }
        }
        let micros = start.elapsed().as_micros() / 10;
        ensure!(
            errors.len() == 10,
            "detector failed to detect {hz} Hz in benchmark"
        );
        errors.sort_by(f32::total_cmp);
        println!(
            "{hz:>8.3} Hz · median {:.3} cents · {micros} µs/estimate · {rate} Hz analysis",
            errors[5]
        );
    }
    println!(
        "Timing covers YIN after FIR preprocessing. Synthetic accuracy is not a guarantee for phone microphones or real instruments."
    );
    Ok(())
}

fn main() -> Result<()> {
    let Some(options) = options()? else {
        return Ok(());
    };
    if let Some(id) = &options.preset {
        ensure!(
            built_in_presets().iter().any(|p| &p.id == id),
            "Unknown preset {id}. Use --list-presets."
        );
    }
    if options.list {
        for preset in built_in_presets() {
            println!(
                "{} · {} · {}",
                preset.id,
                preset.instrument.name(),
                preset.name
            );
        }
    } else if options.benchmark {
        benchmark(&options)?;
    } else if let Some(hz) = options.tone {
        ensure!(
            hz.is_finite()
                && (16.0..=5000.0).contains(&hz)
                && hz < options.sample_rate as f32 * 0.4,
            "tone must be within 16–5000 Hz and below the sample-rate limit"
        );
        let size = (options.sample_rate as usize * 180 / 1000).max(1024);
        let mut detector = YinDetector::new(16.0, 5000.0_f32.min(options.sample_rate as f32 * 0.4));
        print_pitch(
            detector.detect(&tone(hz, options.sample_rate, size), options.sample_rate),
            &options,
        )?;
    } else if let Some(path) = &options.wav {
        analyze_wav(path, &options)?;
    }
    Ok(())
}
