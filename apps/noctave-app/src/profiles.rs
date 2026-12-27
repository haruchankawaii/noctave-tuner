//! Instrument profile editing and restoration. Persist staged changes before
//! committing them to the active application state, so a failed write cannot
//! leave the editor and saved profile referring to different instruments.

use super::*;

pub(super) fn refresh(ui: &MainWindow, state: &AppState) {
    let rows = state
        .data
        .profiles
        .iter()
        .enumerate()
        .map(|(index, profile)| {
            let editing = state.active_profile.as_deref() == Some(profile.id.as_str());
            let mut details = format!("{} · A4 {} Hz", profile.tuning_id, profile.reference_hz);
            if let Some(scale) = profile.scale_length_m {
                details.push_str(&format!(" · {:.3} in", scale / 0.0254));
            }
            details.push_str(&format!(
                "\n{} setup notes · {} stability scans",
                profile.setup_history.len(),
                profile.stability_history.len()
            ));
            if let Some(entry) = profile.setup_history.last() {
                details.push_str(&format!("\nLatest setup: {}", entry.description));
            }
            if let Some(entry) = profile.stability_history.last() {
                if let Some(drift) = entry.report.largest_absolute_drift_cents {
                    details.push_str(&format!("\nLatest drift: {:.1} ¢ maximum", drift));
                } else {
                    details.push_str("\nLatest scan: uncertain readings");
                }
            }
            ProfileRow {
                title: format!(
                    "{}{}",
                    profile.name,
                    if editing { " · editing" } else { "" }
                )
                .into(),
                details: details.into(),
                index: index as i32,
            }
        })
        .collect::<Vec<_>>();
    ui.set_profile_rows(Rc::new(VecModel::from(rows)).into());
}

fn fill_editor(ui: &MainWindow, profile: &InstrumentProfile) {
    ui.set_profile_name(profile.name.clone().into());
    ui.set_profile_notes(profile.notes.clone().into());
    ui.set_profile_gauges(
        profile
            .string_gauges_inches
            .iter()
            .map(|gauge| gauge.to_string())
            .collect::<Vec<_>>()
            .join(" ")
            .into(),
    );
    ui.set_scale_input(
        profile
            .scale_length_m
            .map_or(String::new(), |m| (m / 0.0254).to_string())
            .into(),
    );
}

fn clear_editor(ui: &MainWindow) {
    ui.set_profile_name("".into());
    ui.set_profile_notes("".into());
    ui.set_profile_gauges("".into());
    ui.set_scale_input("".into());
}

fn build_profile(
    data: &AppData,
    choice: &Choice,
    active_id: Option<&str>,
    name: &str,
    scale_inches: &str,
    gauges: &str,
    notes: &str,
) -> anyhow::Result<InstrumentProfile> {
    let tuning = choice
        .tuning
        .as_ref()
        .ok_or_else(|| anyhow::anyhow!("Choose an instrument preset before saving a profile."))?;
    let existing = active_id.and_then(|id| data.profiles.iter().find(|profile| profile.id == id));
    anyhow::ensure!(
        active_id.is_none() || existing.is_some(),
        "The profile being edited no longer exists. Start a new profile."
    );
    let id = if let Some(existing) = existing {
        existing.id.clone()
    } else {
        let time = timestamp();
        let mut suffix = data.profiles.len();
        loop {
            let candidate = format!("profile-{time}-{suffix}");
            if !data.profiles.iter().any(|profile| profile.id == candidate) {
                break candidate;
            }
            suffix += 1;
        }
    };
    let scale_length_m = if scale_inches.trim().is_empty() {
        None
    } else {
        let inches = scale_inches.trim().parse::<f64>().map_err(|_| {
            anyhow::anyhow!("Scale length must be a number in inches, or left blank.")
        })?;
        Some(scale_inches_to_metres(inches)?)
    };
    let string_gauges_inches = gauges.split_whitespace().map(|value| {
        value.parse::<f64>().map_err(|_| anyhow::anyhow!("Enter string gauges in inches separated by spaces, for example 0.046 0.036 0.026 0.017 0.013 0.010."))
    }).collect::<anyhow::Result<Vec<_>>>()?;
    anyhow::ensure!(
        string_gauges_inches.is_empty() || string_gauges_inches.len() == tuning.targets.len(),
        "Provide one gauge per physical string ({}), or leave all gauges blank.",
        tuning.targets.len()
    );
    let mut profile = existing.cloned().unwrap_or_else(|| InstrumentProfile {
        id,
        name: String::new(),
        instrument_id: String::new(),
        variant_id: String::new(),
        tuning_id: String::new(),
        reference_hz: data.settings.reference_hz,
        scale_length_m: None,
        string_gauges_inches: Vec::new(),
        notes: String::new(),
        setup_history: Vec::new(),
        stability_history: Vec::new(),
    });
    profile.name = name.trim().to_owned();
    profile.instrument_id = choice.kind.id().into();
    profile.variant_id = choice.kind.id().into();
    profile.tuning_id = choice.id.clone();
    profile.reference_hz = data.settings.reference_hz;
    profile.scale_length_m = scale_length_m;
    profile.string_gauges_inches = string_gauges_inches;
    profile.notes = notes.trim().to_owned();
    profile.validate()?;
    Ok(profile)
}

fn upsert_profile(data: &AppData, profile: InstrumentProfile) -> anyhow::Result<AppData> {
    profile.validate()?;
    let mut next = data.clone();
    if let Some(existing) = next
        .profiles
        .iter_mut()
        .find(|existing| existing.id == profile.id)
    {
        *existing = profile;
    } else {
        next.profiles.push(profile);
    }
    next.validate()?;
    Ok(next)
}

fn profile_at(data: &AppData, index: i32) -> anyhow::Result<&InstrumentProfile> {
    usize::try_from(index)
        .ok()
        .and_then(|index| data.profiles.get(index))
        .ok_or_else(|| anyhow::anyhow!("This instrument profile is no longer available."))
}

fn resolve_choice(profile: &InstrumentProfile, choices: &[Choice]) -> anyhow::Result<usize> {
    profile.validate()?;
    let index = choices.iter().position(|choice| choice.id == profile.tuning_id)
        .ok_or_else(|| anyhow::anyhow!("The tuning '{}' saved in this profile is unavailable. Its custom preset may have been deleted. Recreate that preset or save a new profile using an available tuning.", profile.tuning_id))?;
    let tuning = choices[index].tuning.as_ref().ok_or_else(|| {
        anyhow::anyhow!("Instrument profiles need a target tuning rather than chromatic mode.")
    })?;
    let tuning = tuning.recalibrated(ReferencePitch::new(profile.reference_hz as f32)?)?;
    anyhow::ensure!(
        tuning
            .targets
            .iter()
            .all(|target| (16.0..=5000.0).contains(&target.frequency_hz)),
        "The profile's calibration places a string outside the supported 16–5000 Hz range."
    );
    Ok(index)
}

fn commit_data(state: &mut AppState, next: AppData) -> anyhow::Result<()> {
    state
        .store
        .as_ref()
        .ok_or_else(|| {
            anyhow::anyhow!("Local storage is unavailable. The instrument profile was not changed.")
        })?
        .save(&next)?;
    state.data = next;
    Ok(())
}

pub(super) fn bind(ui: &MainWindow, state: Rc<RefCell<AppState>>) {
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_save_profile(move |name| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let profile = build_profile(&state.data, state.choice(), state.active_profile.as_deref(), &name,
                        &ui.get_scale_input(), &ui.get_profile_gauges(), &ui.get_profile_notes())?;
                    let next = upsert_profile(&state.data, profile.clone())?;
                    commit_data(&mut state, next)?;
                    state.active_profile = Some(profile.id.clone());
                    fill_editor(&ui, &profile);
                    refresh_library(&ui, &state);
                    Ok("Instrument profile saved locally. You can update it or start a new profile.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_load_profile(move |index| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let profile = profile_at(&state.data, index)?.clone();
                    let selected = resolve_choice(&profile, &state.choices)?;
                    let mut next = state.data.clone();
                    next.settings.reference_hz = profile.reference_hz;
                    next.mark_recent(&profile.tuning_id)?;
                    next.validate()?;
                    // A restored profile starts with capture paused. No previous
                    // string measurement can be attributed to the new profile.
                    state.commands.send(Command::Listen(false))?;
                    commit_data(&mut state, next)?;
                    state.selected = selected;
                    state.configure()?;
                    // configure clears editing/capture associations.
                    state.active_profile = Some(profile.id.clone());
                    fill_editor(&ui, &profile);
                    ui.set_reference_input(profile.reference_hz.to_string().into());
                    ui.set_reference_label(format!("A4 {} Hz", profile.reference_hz).into());
                    ui.set_capture_summary("Ready to capture".into());
                    ui.set_intonation_action("".into());
                    ui.set_intonation_result(
                        "Capture an open string, then play the same string at fret 12.".into(),
                    );
                    ui.set_stability_result(
                        "Save a baseline of every string, play normally, then compare a rescan."
                            .into(),
                    );
                    refresh_library(&ui, &state);
                    render(&ui, &state, &Snapshot::default());
                    ui.set_page(0);
                    Ok("Profile loaded. Start tuning to capture fresh measurements.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        let state = state.clone();
        ui.on_delete_profile(move |index| {
            if let Some(ui) = weak.upgrade() {
                report(&ui, || {
                    let mut state = state.borrow_mut();
                    let id = profile_at(&state.data, index)?.id.clone();
                    let mut next = state.data.clone();
                    next.profiles.retain(|profile| profile.id != id);
                    commit_data(&mut state, next)?;
                    if state.active_profile.as_deref() == Some(&id) {
                        state.active_profile = None;
                        clear_editor(&ui);
                    }
                    refresh_library(&ui, &state);
                    Ok("Instrument profile and its setup history deleted locally.")
                });
            }
        });
    }
    {
        let weak = ui.as_weak();
        ui.on_new_profile(move || {
            if let Some(ui) = weak.upgrade() {
                let mut state = state.borrow_mut();
                state.active_profile = None;
                clear_editor(&ui);
                refresh(&ui, &state);
                ui.set_message("New profile: choose a name and save the current tuning. Existing profiles are unchanged.".into());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture_choice(data: &AppData) -> Choice {
        choices(data)
            .into_iter()
            .find(|choice| choice.id == "electric-guitar-6-drop-d")
            .expect("Drop D fixture exists")
    }

    #[test]
    fn editing_preserves_identity_and_setup_history_without_mutating_input() {
        let data = AppData::default();
        let choice = fixture_choice(&data);
        let profile = build_profile(
            &data,
            &choice,
            None,
            "My guitar",
            "25.5",
            "0.046 0.036 0.026 0.017 0.013 0.010",
            "Fresh strings",
        )
        .expect("valid physical profile");
        let mut saved = upsert_profile(&data, profile.clone()).expect("create profile");
        saved.profiles[0]
            .setup_history
            .push(noctave_pro::SetupEntry {
                timestamp_unix_ms: 1,
                description: "Intonation checked".into(),
            });
        let updated = build_profile(
            &saved,
            &choice,
            Some(&profile.id),
            "Updated name",
            "26.5",
            "",
            "New notes",
        )
        .expect("edit profile");
        let edited = upsert_profile(&saved, updated).expect("update profile");
        assert_eq!(edited.profiles.len(), 1);
        assert_eq!(edited.profiles[0].id, profile.id);
        assert_eq!(
            edited.profiles[0].setup_history,
            saved.profiles[0].setup_history
        );
        assert_eq!(saved.profiles[0].name, "My guitar");
        assert!(edited.profiles[0].string_gauges_inches.is_empty());
        assert!((edited.profiles[0].scale_length_m.expect("scale") - 26.5 * 0.0254).abs() < 1e-12);
        assert_eq!(edited.profiles[0].notes, "New notes");
    }

    #[test]
    fn invalid_metadata_and_deleted_tunings_are_rejected() {
        let data = AppData::default();
        let choice = fixture_choice(&data);
        assert!(build_profile(&data, &choice, None, "", "25.5", "", "").is_err());
        assert!(build_profile(&data, &choice, None, "Guitar", "NaN", "", "").is_err());
        assert!(build_profile(&data, &choice, None, "Guitar", "25.5", "0.046", "").is_err());
        assert!(
            build_profile(
                &data,
                &choice,
                Some("deleted-profile"),
                "Guitar",
                "",
                "",
                ""
            )
            .is_err()
        );
        let mut profile = build_profile(&data, &choice, None, "Guitar", "", "", "")
            .expect("valid optional fields");
        let catalog = choices(&data);
        profile.reference_hz = 432.0;
        assert_eq!(
            catalog[resolve_choice(&profile, &catalog).expect("restore calibrated Drop D")].id,
            choice.id
        );
        profile.reference_hz = 20_000.0;
        assert!(resolve_choice(&profile, &catalog).is_err());
        profile.reference_hz = 440.0;
        profile.tuning_id = "deleted-custom-tuning".into();
        assert!(resolve_choice(&profile, &choices(&data)).is_err());
        assert!(profile_at(&data, -1).is_err());
    }

    #[test]
    fn failed_persistence_preserves_the_active_profile_and_preferences() {
        let data = AppData::default();
        let choice = fixture_choice(&data);
        let original =
            build_profile(&data, &choice, None, "Original", "25.5", "", "").expect("valid fixture");
        let data = upsert_profile(&data, original.clone()).expect("fixture data");
        let catalog = choices(&data);
        let selected = catalog
            .iter()
            .position(|choice| choice.id == original.tuning_id)
            .expect("profile preset exists");
        let (commands, _receiver) = std::sync::mpsc::channel();
        let mut state = AppState {
            choices: catalog,
            data,
            store: None,
            selected,
            locked_target: None,
            revision: 1,
            commands,
            open: None,
            baseline: None,
            baseline_id: None,
            recorded_complete: false,
            active_profile: Some(original.id.clone()),
            last_snapshot: Snapshot::default(),
            render_cache: std::cell::RefCell::new(crate::RenderCache::default()),
            user_paused: false,
            permission_attempts: 0,
        };
        let mut pending = state.data.clone();
        pending.profiles[0].name = "Unsaved rename".into();
        pending.settings.reference_hz = 432.0;
        assert!(commit_data(&mut state, pending).is_err());
        assert_eq!(state.data.profiles[0].name, "Original");
        assert_eq!(state.data.settings.reference_hz, 440.0);
        assert_eq!(state.active_profile.as_deref(), Some(original.id.as_str()));
    }
}
