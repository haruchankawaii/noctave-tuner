use std::process::Command;

#[test]
fn real_cli_maps_low_e_and_reference_calibration() {
    let output = Command::new(env!("CARGO_BIN_EXE_noctave-cli"))
        .args(["--tone", "82.4069"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("E2") && text.contains("82.41 Hz"), "{text}");
    let output = Command::new(env!("CARGO_BIN_EXE_noctave-cli"))
        .args(["--tone", "432", "--reference", "432"])
        .output()
        .unwrap();
    assert!(output.status.success());
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("A4") && text.contains("0.0 cents"), "{text}");
}

#[test]
fn invalid_input_is_rejected_without_panicking() {
    for args in [
        vec!["--tone", "NaN"],
        vec!["--reference", "no"],
        vec!["--wav", "missing.wav"],
        vec!["--tone", "82", "--preset", "no-such-preset"],
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_noctave-cli"))
            .args(args)
            .output()
            .unwrap();
        assert!(!output.status.success());
        assert!(!String::from_utf8_lossy(&output.stderr).contains("panicked"));
    }
}

#[test]
fn stereo_pcm_wav_is_downmixed_and_analyzed_locally() {
    let path = std::env::temp_dir().join(format!("noctave-cli-fixture-{}.wav", std::process::id()));
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 48_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for index in 0..16_000 {
        let sample =
            (12_000.0 * (std::f32::consts::TAU * 82.4069 * index as f32 / 48_000.0).sin()) as i16;
        writer.write_sample(sample).unwrap();
        writer.write_sample(sample).unwrap();
    }
    writer.finalize().unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_noctave-cli"))
        .arg("--wav")
        .arg(&path)
        .output()
        .unwrap();
    std::fs::remove_file(&path).unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let text = String::from_utf8(output.stdout).unwrap();
    assert!(text.contains("E2") && text.contains("82.41 Hz"), "{text}");
}
