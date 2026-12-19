//! Focused regression tests for IT playback paths that fixed parity with
//! libopenmpt: channel filters, envelope carry/reset, MIDI macros, and
//! stereo samples. These do not need libopenmpt to run.

use std::path::Path;

use openmodplug::core_types::{
    DuplicateCheckAction, DuplicateCheckType, Module, ModuleFormat, NewNoteAction, SampleData,
};

fn load(name: &str) -> Module {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../testdata/modules")
        .join(name);
    let data = std::fs::read(path).unwrap();
    openmodplug_formats::parse_module(&data).unwrap()
}

fn render(module: Module) -> Vec<f32> {
    let mut config = openmodplug::RenderConfig::default();
    config.sample_rate = 48_000.0;
    config.interpolation = openmodplug::InterpolationMode::Linear;
    config.ramp_frames = 0;
    config.stereo_separation = Some(128);
    let mut player = openmodplug::Player::new(module, config);
    let mut out = Vec::new();
    let mut buf = vec![0.0f32; 4096 * 2];
    let limit = 48_000 * 2 * 30;
    while !player.is_finished() && out.len() < limit {
        player.render(&mut buf);
        out.extend_from_slice(&buf);
    }
    out
}

fn rms(buf: &[f32], start_frame: usize, end_frame: usize) -> f32 {
    let frames = buf.len() / 2;
    let start = start_frame.min(frames);
    let end = end_frame.min(frames);
    if start >= end {
        return 0.0;
    }
    let mut sum = 0.0f64;
    for frame in start..end {
        let l = buf[frame * 2] as f64;
        let r = buf[frame * 2 + 1] as f64;
        sum += l * l + r * r;
    }
    (sum / (2 * (end - start)) as f64).sqrt() as f32
}

fn nrmse(a: &[f32], b: &[f32]) -> f32 {
    assert_eq!(a.len(), b.len());
    let mut err = 0.0f64;
    let mut signal = 0.0f64;
    for (&x, &y) in a.iter().zip(b) {
        let d = x as f64 - y as f64;
        err += d * d;
        signal += (y as f64) * (y as f64);
    }
    (err / signal.max(1e-12)).sqrt() as f32
}

fn mono_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum: f64 = samples.iter().map(|&v| (v as f64) * (v as f64)).sum();
    (sum / samples.len() as f64).sqrt() as f32
}

fn duration(buf: &[f32]) -> f32 {
    buf.len() as f32 / 2.0 / 48_000.0
}

#[test]
fn it_envelope_reset_and_carry_follow_fixed_fadeout_paths() {
    let reset = load("it_fade_env_reset.it");
    let carry = load("it_fade_env_reset_carry.it");
    assert_eq!(reset.format, ModuleFormat::It);
    assert_eq!(carry.format, ModuleFormat::It);

    let reset_ins = &reset.instruments[0];
    let carry_ins = &carry.instruments[0];
    assert!(reset_ins.volume_envelope.enabled);
    assert!(reset_ins.panning_envelope.enabled);
    assert!(reset_ins.pitch_envelope.enabled && reset_ins.pitch_envelope.is_filter);
    assert!(carry_ins.volume_envelope.enabled);
    assert!(carry_ins.panning_envelope.enabled);
    assert!(carry_ins.pitch_envelope.enabled && carry_ins.pitch_envelope.is_filter);
    assert!(!reset_ins.panning_envelope.carry);
    assert!(carry_ins.panning_envelope.carry);
    assert!(reset_ins.fadeout > 0 && carry_ins.fadeout > 0);

    let reset_out = render(reset);
    let carry_out = render(carry);
    assert!((duration(&reset_out) - 4.01).abs() < 0.05);
    assert!((duration(&carry_out) - 4.01).abs() < 0.05);

    let reset_rms = rms(&reset_out, 0, reset_out.len() / 2);
    let carry_rms = rms(&carry_out, 0, carry_out.len() / 2);
    let reset_tail = rms(&reset_out, 4 * 5760, reset_out.len() / 2);
    let carry_tail = rms(&carry_out, 4 * 5760, carry_out.len() / 2);
    let reset_first = rms(&reset_out, 0, 5760);
    let carry_first = rms(&carry_out, 0, 5760);
    assert!(reset_rms > 0.02);
    assert!(
        carry_rms > reset_rms * 1.4,
        "carry overall rms {carry_rms}, reset {reset_rms}"
    );
    assert!(
        carry_tail > reset_tail * 1.3,
        "carry tail rms {carry_tail}, reset {reset_tail}"
    );
    assert!(
        (reset_first - carry_first).abs() < 0.005,
        "first row differs: carry {carry_first}, reset {reset_first}"
    );
}

#[test]
fn it_channel_filter_uses_instrument_and_macro_filter_data() {
    let module = load("it_channel_filter.it");
    assert_eq!(module.format, ModuleFormat::It);
    assert_eq!(module.instruments[1].filter_cutoff, Some(96));
    assert_eq!(module.instruments[1].filter_resonance, Some(60));
    assert_eq!(module.instruments[2].filter_cutoff, Some(127));
    assert_eq!(module.midi_sfx[0], b"F0F000z");

    let pattern = &module.patterns[0];
    let has_sfx = (0..pattern.rows).any(|row| {
        let effect = pattern.cell(row, 0).unwrap().effect;
        effect.op == 0x5A && effect.param < 0x80
    });
    let has_zxx = (0..pattern.rows).any(|row| {
        let effect = pattern.cell(row, 0).unwrap().effect;
        effect.op == 0x5A && effect.param >= 0x80
    });
    assert!(has_sfx && has_zxx);

    let normal = render(module.clone());
    assert!((duration(&normal) - 6.4).abs() < 0.05);
    assert!(rms(&normal, 0, normal.len() / 2) > 0.05);

    let mut neutral = module;
    for ins in &mut neutral.instruments {
        ins.filter_cutoff = None;
        ins.filter_resonance = None;
    }
    neutral.midi_sfx.clear();
    neutral.midi_zxx.clear();
    let without_filter = render(neutral);
    assert_eq!(normal.len(), without_filter.len());
    let difference = nrmse(&normal, &without_filter);
    assert!(
        difference > 0.15,
        "filter path changed output by only {difference} nrmse"
    );
}

#[test]
fn it_smooth_macro_interpolates_filter_parameters_over_rows() {
    let module = load("it_smooth_macro.it");
    assert_eq!(module.format, ModuleFormat::It);
    assert_eq!(module.midi_sfx[0], b"F0F000z");
    assert_eq!(module.midi_sfx[1], b"F0F001z");
    let sample = &module.samples[0];
    assert!(sample.sustain_loop.is_some());

    let pattern = &module.patterns[0];
    let selects_macro = (0..pattern.rows).any(|row| {
        let effect = pattern.cell(row, 0).unwrap().effect;
        effect.op == 0x0E && (effect.param == 0xF0 || effect.param == 0xF1)
    });
    let has_smooth = (0..pattern.rows).any(|row| {
        let effect = pattern.cell(row, 0).unwrap().effect;
        effect.op == 0x5C
    });
    let has_macro = (0..pattern.rows).any(|row| {
        let effect = pattern.cell(row, 0).unwrap().effect;
        effect.op == 0x5A
    });
    assert!(selects_macro && has_smooth && has_macro);

    let normal = render(module.clone());
    assert_eq!(normal.len(), 376_832 * 2);
    assert!((duration(&normal) - 7.85).abs() < 0.05);
    assert!(rms(&normal, 0, 5760) < 1e-6);
    let early = rms(&normal, 5760, 2 * 5760);
    let late = rms(&normal, 11 * 5760, 12 * 5760);
    assert!(
        late > early * 4.0,
        "smooth macro did not open the filter: early {early}, late {late}"
    );

    let mut without_macros = module;
    without_macros.midi_sfx.clear();
    without_macros.midi_zxx.clear();
    let no_macro_out = render(without_macros);
    assert_eq!(normal.len(), no_macro_out.len());
    let difference = nrmse(&normal, &no_macro_out);
    assert!(
        difference > 0.5,
        "MIDI macro path changed output by only {difference} nrmse"
    );
}

#[test]
fn stereo_it_keeps_stereo_samples_and_panning_envelope() {
    let module = load("stereo.it");
    assert_eq!(module.format, ModuleFormat::It);
    assert!(matches!(module.samples[0].data, SampleData::Stereo8(_)));
    assert!(matches!(module.samples[1].data, SampleData::Stereo16(_)));
    assert!(module.instruments[0].panning_envelope.enabled);
    assert!(module.instruments[1].panning_envelope.enabled);

    let out = render(module);
    assert_eq!(out.len(), 561_152 * 2);
    assert!((duration(&out) - 11.69).abs() < 0.05);
    let left: Vec<f32> = out.iter().step_by(2).copied().collect();
    let right: Vec<f32> = out.iter().skip(1).step_by(2).copied().collect();
    let left_rms = mono_rms(&left);
    let right_rms = mono_rms(&right);
    assert!(
        left_rms > right_rms * 2.0,
        "unexpected stereo balance: left {left_rms}, right {right_rms}"
    );
    assert!(
        nrmse(&left, &right) > 0.5,
        "left and right channels are too similar"
    );
}

#[test]
fn it_old_modplug_and_background_voice_fixtures_cover_playback_paths() {
    let old_modplug = load("it_old_modplug_playback.it");
    assert!(old_modplug.quirks.it_modplug_old);
    assert!(old_modplug.quirks.it_original_mix);
    let old_out = render(old_modplug.clone());
    let old_rms = rms(&old_out, 0, old_out.len() / 2);
    assert!(old_rms > 0.02);
    let mut normal = old_modplug;
    normal.quirks.it_modplug_old = false;
    normal.quirks.it_original_mix = false;
    let normal_out = render(normal);
    let normal_rms = rms(&normal_out, 0, normal_out.len() / 2);
    assert!(
        normal_rms > old_rms * 1.3,
        "old ModPlug mix level did not change output: old {old_rms}, normal {normal_rms}"
    );

    let nna = load("it_nna_background_voice.it");
    let nna_ins = &nna.instruments[0];
    assert_eq!(nna_ins.nna, NewNoteAction::Continue);
    assert!(nna_ins.pitch_envelope.enabled && nna_ins.pitch_envelope.is_filter);
    let nna_out = render(nna.clone());
    let nna_rms = rms(&nna_out, 0, nna_out.len() / 2);
    assert!(nna_rms > 0.005, "NNA fixture rms is only {nna_rms}");
    let mut cut = nna;
    cut.instruments[0].nna = NewNoteAction::Cut;
    let cut_out = render(cut);
    let difference = nrmse(&nna_out, &cut_out);
    assert!(
        difference > 0.05,
        "NNA Continue background voice changed output by only {difference} nrmse"
    );

    let fade = load("it_nna_note_fade_background.it");
    assert_eq!(fade.instruments[0].nna, NewNoteAction::NoteFade);
    assert!(fade.instruments[0].fadeout > 0);
    let fade_out = render(fade.clone());
    let mut cut = fade;
    cut.instruments[0].nna = NewNoteAction::Cut;
    let cut_out = render(cut);
    let difference = nrmse(&fade_out, &cut_out);
    assert!(
        difference > 0.03,
        "NNA NoteFade background voice changed output by only {difference} nrmse"
    );

    let dna = load("it_dna_background_voice.it");
    assert_eq!(dna.instruments[0].nna, NewNoteAction::Continue);
    assert_eq!(dna.instruments[0].dct, DuplicateCheckType::Note);
    assert_eq!(dna.instruments[0].dca, DuplicateCheckAction::NoteFade);
    let dna_out = render(dna.clone());
    let mut no_dna = dna;
    no_dna.instruments[0].dct = DuplicateCheckType::Off;
    let no_dna_out = render(no_dna);
    let difference = nrmse(&dna_out, &no_dna_out);
    assert!(
        difference > 0.03,
        "DNA background voice check changed output by only {difference} nrmse"
    );
}
