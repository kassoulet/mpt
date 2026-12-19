//! Impulse Tracker IT module parser.

use alloc::{string::String, vec, vec::Vec};
use openmodplug_core::{
    effect as fx, volume as vol, Cell, ChannelSetting, DuplicateCheckAction, DuplicateCheckType,
    EffectCommand, Envelope, EnvelopeNode, Instrument, InstrumentFilterMode, LoopMode, Module,
    ModuleFormat, NewNoteAction, Note, OrderEntry, Pattern, PlaybackQuirks, Sample, SampleData,
    SampleLoop, VolumeCommand,
};

use crate::{read_u16_le, read_u32_le, text, FormatError};

const MAX_PATTERNS: usize = 200;
const MAX_PATTERN_ROWS: usize = 1024;
const MAX_SAMPLES: usize = 3999;
const MAX_INSTRUMENTS: usize = 255;
const MAX_CHANNELS: usize = 127;
const MAX_ORDERS: usize = 256;

// IT-specific effects that have no dedicated canonical opcode in the core AST.
// They are kept as their ASCII command letter ('A'..'Z', '\\', '[', ...) with
// the raw IT parameter, so no information is lost.
const VOL_PITCH_SLIDE_DOWN: u8 = 0xC0;
const VOL_PITCH_SLIDE_UP: u8 = 0xD0;
const VOL_OFFSET: u8 = 0xE0;

const IT_SAMPLE_LOOP: u8 = 0x10;
const IT_SAMPLE_SUSTAIN: u8 = 0x20;
const IT_SAMPLE_BIDI_LOOP: u8 = 0x40;
const IT_SAMPLE_BIDI_SUSTAIN: u8 = 0x80;

/// Parses an Impulse Tracker IT module.
///
/// OpenMPT MPTM files, which share the `IMPM` header, are also accepted.
/// Compressed (IT 2.14/2.15) and ModPlug ADPCM samples are decoded.
///
/// # Errors
///
/// Returns [`FormatError::Unsupported`] if the data does not start with
/// `IMPM` or declares too many instruments or samples, and
/// [`FormatError::TooShort`] when it is truncated.
pub fn parse_it(data: &[u8]) -> Result<Module, FormatError> {
    if data.len() < 192 {
        return Err(FormatError::TooShort);
    }
    if !data.starts_with(b"IMPM") {
        return Err(FormatError::Unsupported);
    }

    let title = text(&data[4..30]);
    let ordnum = read_u16_le(data, 32) as usize;
    let insnum = read_u16_le(data, 34) as usize;
    let smpnum = read_u16_le(data, 36) as usize;
    let patnum = read_u16_le(data, 38) as usize;
    let cwtv = read_u16_le(data, 40);
    let cmwt = read_u16_le(data, 42);
    let flags = read_u16_le(data, 44);
    let special = read_u16_le(data, 46);
    let globalvol = data[48];
    let mv = data[49];
    let speed = data[50];
    let tempo = data[51];
    let sep = data[52];
    let msglength = read_u16_le(data, 54) as usize;
    let msgoffset = read_u32_le(data, 56) as usize;
    let chnpan = &data[64..128];
    let chnvol = &data[128..192];

    if insnum > 0xFF || smpnum >= 4000 {
        return Err(FormatError::Unsupported);
    }

    let ord_count = ordnum.min(MAX_ORDERS);
    let ptr_base = 192 + ord_count;
    let ptr_count = insnum.saturating_add(smpnum).saturating_add(patnum);
    let ptr_bytes = ptr_count.saturating_mul(4);
    if ptr_base.saturating_add(ptr_bytes) > data.len() {
        return Err(FormatError::TooShort);
    }

    let mut ins_pos = Vec::with_capacity(insnum);
    for i in 0..insnum {
        ins_pos.push(read_u32_le(data, ptr_base + i * 4) as usize);
    }
    let smp_ptr_base = ptr_base + insnum * 4;
    let mut smp_pos = Vec::with_capacity(smpnum);
    for i in 0..smpnum {
        smp_pos.push(read_u32_le(data, smp_ptr_base + i * 4) as usize);
    }
    let pat_ptr_base = smp_ptr_base + smpnum * 4;
    let num_pats = patnum.min(MAX_PATTERNS);
    let mut pat_pos = Vec::with_capacity(num_pats);
    for i in 0..num_pats {
        pat_pos.push(read_u32_le(data, pat_ptr_base + i * 4) as usize);
    }

    let mut orders = Vec::with_capacity(ord_count + 1);
    let mut saw_end = false;
    for i in 0..ord_count {
        let o = data[192 + i];
        if o == 0xFF {
            orders.push(OrderEntry::End);
            saw_end = true;
            break;
        } else if o == 0xFE {
            orders.push(OrderEntry::Skip);
        } else if (o as usize) < num_pats {
            orders.push(OrderEntry::Pattern(o as u16));
        } else {
            orders.push(OrderEntry::Skip);
        }
    }
    if !saw_end {
        orders.push(OrderEntry::End);
    }

    let linear_slides = flags & 0x0008 != 0;
    let mut it_old_effects = flags & 0x0010 != 0;
    let mut it_compatible_gxx = flags & 0x0020 != 0;
    // Determine whether OpenMPT plays this file in frequency (Hertz) or
    // period domain. Mirrors the version checks in UpgradeModule.cpp.
    let reserved = read_u32_le(data, 60);
    let is_mptm = is_mptm_file(data, cwtv);
    let mut saved_version: u32 = 0;
    let mut schism_offset: Option<u32> = None;
    if cwtv & 0xF000 == 0x5000 {
        let mut version = ((cwtv & 0x0FFF) as u32) << 16;
        if &data[60..64] != b"OMPT" && version >= 0x0129_0000 {
            version |= reserved & 0xFFFF;
        }
        saved_version = version;
    } else if cwtv == 0x0888 || cmwt == 0x0888 {
        saved_version = 0x0117_0000;
    } else if cwtv >> 12 == 1 {
        schism_offset = Some(if cwtv == 0x1FFF {
            reserved
        } else {
            cwtv.wrapping_sub(0x1050) as u32
        });
    }
    let mut it_periods_are_hertz = if is_mptm {
        true
    } else if let Some(offset) = schism_offset {
        if linear_slides {
            offset >= 1916
        } else {
            offset >= 4201
        }
    } else if saved_version == 0 {
        // OpenMPT does not run UpgradeModule() when the saved version is
        // unknown, so the default frequency-domain behaviour stays enabled.
        true
    } else if linear_slides {
        saved_version >= 0x0124_0000
    } else {
        saved_version >= 0x0130_0036 || saved_version == 0x0130_0000
    };
    let instrument_mode = flags & 0x0004 != 0;
    // Old ModPlug/OpenMPT IT fingerprints that libopenmpt treats as
    // ModPlug-made. It resets playback behaviours and uses original mix
    // levels for these files. MPTM files share the IT header fields but are
    // not ModPlug IT files.
    let it_original_mix = !is_mptm
        && (cwtv == 0x0888
            || cmwt == 0x0888
            || (cwtv == 0x0217 && cmwt == 0x0200 && reserved == 0)
            || (cwtv == 0x0214 && cmwt == 0x0202 && reserved == 0)
            || (cwtv == 0x0300
                && cmwt == 0x0300
                && reserved == 0
                && ordnum == 256
                && sep == 128
                && data[53] == 0));
    let it_modplug_1_00a5 = !is_mptm
        && cwtv == 0x0214
        && cmwt == 0x0200
        && data[30] == 0
        && data[31] == 0
        && reserved == 0;
    let it_modplug_old = it_original_mix || it_modplug_1_00a5;
    if it_modplug_old {
        it_old_effects = false;
        it_compatible_gxx = false;
        it_periods_are_hertz = false;
    }
    let initial_speed = if speed == 0 { 6 } else { speed as u16 };
    let initial_tempo = tempo.max(31) as u16;
    let global_volume = globalvol.min(128);
    let mix_volume = mv.min(128);
    let panning_separation = sep.min(128);

    // Instruments.
    let mut instruments = Vec::new();
    if instrument_mode {
        let count = insnum.min(MAX_INSTRUMENTS);
        instruments.reserve(count);
        for &pos in ins_pos.iter().take(count) {
            let mut instrument = Instrument::default();
            if pos > 0 && pos + 554 <= data.len() {
                let bytes = &data[pos..];
                if cmwt < 0x0200 {
                    instrument = parse_old_instrument(bytes);
                } else {
                    instrument = parse_new_instrument(bytes, data, pos);
                }
            }
            instruments.push(instrument);
        }
    }

    // Samples.
    let sample_count = smpnum.min(MAX_SAMPLES);
    let mut samples = Vec::with_capacity(sample_count);
    let mut max_data_end = ptr_base + ptr_bytes;
    let mut sample_end = max_data_end;
    for &pos in smp_pos.iter().take(sample_count) {
        let mut sample = Sample::default();
        if pos > 0 && pos + 80 <= data.len() {
            max_data_end = max_data_end.max(pos + 80);
            let header = &data[pos..pos + 80];
            if header.starts_with(b"IMPS") {
                let (parsed, end) = parse_sample(data, header, cwtv);
                sample = parsed;
                max_data_end = max_data_end.max(end);
                sample_end = sample_end.max(end);
            }
        }
        samples.push(sample);
    }

    // Channel count and pattern data end. OpenMPT determines the channel count
    // by scanning all pattern channel masks, starting at one channel.
    let mut channels = 1usize;
    let mut max_pattern_end = max_data_end;
    for &pat in &pat_pos {
        let (found, end) = scan_pattern_channels(data, pat);
        channels = channels.max(found);
        max_pattern_end = max_pattern_end.max(end);
    }
    let data_end = max_data_end.max(max_pattern_end).max(sample_end);

    // Optional CNAM chunk gives an explicit channel count.
    if let Some(cnam) = find_channel_names(
        data,
        ptr_base + ptr_bytes,
        &ins_pos,
        &smp_pos,
        &pat_pos,
        msgoffset,
        special,
    ) {
        channels = channels.max(cnam);
    }

    // OpenMPT extensions: XTPM (instrument properties) and STPM (song
    // properties) follow the sample and pattern data.
    let search_start = data_end.min(data.len());
    if let Some(rel) = data[search_start..].windows(4).position(|w| w == b"XTPM") {
        parse_xtpm(data, search_start + rel + 4, &mut instruments);
    }
    let mut extra_channels = vec![(0xFFu8, 64u8); MAX_CHANNELS.saturating_sub(64)];
    let mut tempo_after_ext = initial_tempo;
    let mut global_after_ext = global_volume;
    let mut mix_after_ext = mix_volume;
    let mut it_pingpong_mode = !it_modplug_old;
    if let Some(rel) = data[search_start..].windows(4).position(|w| w == b"STPM") {
        parse_stpm(
            data,
            search_start + rel + 4,
            &mut channels,
            &mut tempo_after_ext,
            &mut global_after_ext,
            &mut mix_after_ext,
            &mut extra_channels,
            &mut it_periods_are_hertz,
            &mut it_pingpong_mode,
            is_mptm,
        );
    }
    channels = channels.clamp(1, MAX_CHANNELS);
    let channels_u16 = channels as u16;

    // Patterns.
    let mut budget = crate::CellBudget::new();
    let mut patterns = Vec::with_capacity(num_pats);
    for &pat in &pat_pos {
        let (rows, cells) = parse_pattern(data, pat, channels);
        // Each pattern is at most MAX_PATTERN_ROWS x MAX_CHANNELS, so
        // checking after the allocation still bounds the total.
        budget.take(rows as usize, channels)?;
        patterns.push(Pattern {
            rows,
            channels: channels_u16,
            cells,
        });
    }

    // Channel settings.
    let mut channel_settings = Vec::with_capacity(channels);
    for i in 0..channels {
        let mut setting = ChannelSetting::default();
        if i < 64 {
            let pan = chnpan[i];
            if pan != 0xFF {
                setting.initial_volume = chnvol[i].min(64);
                setting.muted = pan & 0x80 != 0;
                let n = pan & 0x7F;
                if n <= 64 {
                    setting.initial_pan = ((n as u16 * 4).min(255)) as u8;
                }
                if n == 100 {
                    setting.surround = true;
                }
            }
        } else if let Some(&(pan, vol)) = extra_channels.get(i - 64) {
            if pan != 0xFF {
                let mut s = ChannelSetting {
                    initial_volume: vol.min(64),
                    muted: pan & 0x80 != 0,
                    ..Default::default()
                };
                let n = pan & 0x7F;
                if n <= 64 {
                    s.initial_pan = ((n as u16 * 4).min(255)) as u8;
                }
                if n == 100 {
                    s.surround = true;
                }
                setting = s;
            }
        }
        channel_settings.push(setting);
    }

    // Song message.
    let message = if special & 0x0001 != 0 && msglength > 0 && msgoffset < data.len() {
        let end = msgoffset.saturating_add(msglength).min(data.len());
        decode_message(&data[msgoffset..end])
    } else {
        String::new()
    };

    // MIDI macros (global/SFx/Zxx config).
    let mut cfg_pos = 192usize.saturating_add(ordnum).saturating_add(ptr_bytes);
    if special & 0x0002 != 0 {
        let mut min_ptr = usize::MAX;
        for &p in ins_pos.iter().chain(smp_pos.iter()).chain(pat_pos.iter()) {
            if p > 0 && p < min_ptr {
                min_ptr = p;
            }
        }
        if special & 0x0001 != 0 {
            min_ptr = min_ptr.min(msgoffset);
        }
        if cfg_pos + 2 <= data.len() {
            let nflt = read_u16_le(data, cfg_pos) as usize;
            let history_end = cfg_pos
                .saturating_add(2)
                .saturating_add(nflt.saturating_mul(8));
            if history_end <= data.len() && history_end <= min_ptr {
                cfg_pos = history_end;
            }
        }
    }
    let (mut midi_sfx, mut midi_zxx) = default_midi_macros();
    let has_midi_config = flags & 0x0080 != 0 || special & 0x0008 != 0;
    if has_midi_config && cfg_pos.saturating_add(4896) <= data.len() {
        for (i, out) in midi_sfx.iter_mut().enumerate() {
            read_midi_macro(data, cfg_pos + (9 + i) * 32, out);
        }
        for (i, out) in midi_zxx.iter_mut().enumerate() {
            read_midi_macro(data, cfg_pos + 25 * 32 + i * 32, out);
        }
    }
    if cwtv < 0x0214 {
        for m in midi_sfx.iter_mut().chain(midi_zxx.iter_mut()) {
            m.clear();
        }
    }

    Ok(Module {
        title,
        message,
        format: ModuleFormat::It,
        quirks: PlaybackQuirks {
            it_old_effects,
            it_compatible_gxx,
            it_periods_are_hertz,
            it_modplug_old,
            it_original_mix,
            it_pingpong_mode,
            it_extended_filter_range: flags & 0x1000 != 0 && !it_modplug_old,
            ..Default::default()
        },
        initial_speed,
        initial_tempo: tempo_after_ext,
        global_volume: global_after_ext,
        mix_volume: mix_after_ext,
        panning_separation,
        linear_slides,
        channel_settings,
        orders,
        patterns,
        instruments,
        samples,
        midi_sfx,
        midi_zxx,
    })
}

fn is_mptm_file(data: &[u8], cwtv: u16) -> bool {
    if cwtv <= 0x888 || cwtv > 0x0FFF || data.len() < 0x104 {
        return false;
    }
    let start = read_u32_le(data, data.len() - 4) as usize;
    start >= 0x100 && start + 3 <= data.len() && &data[start..start + 3] == b"228"
}

fn default_midi_macros() -> (Vec<Vec<u8>>, Vec<Vec<u8>>) {
    let mut sfx = vec![Vec::new(); 16];
    sfx[0] = b"F0F000z".to_vec();
    let mut zxx = vec![Vec::new(); 128];
    let hex = |v: u8| -> u8 {
        if v < 10 {
            b'0' + v
        } else {
            b'A' + (v - 10)
        }
    };
    for (i, m) in zxx.iter_mut().take(16).enumerate() {
        let p = (i * 8) as u8;
        *m = vec![
            b'F',
            b'0',
            b'F',
            b'0',
            b'0',
            b'1',
            hex(p >> 4),
            hex(p & 0x0F),
        ];
    }
    (sfx, zxx)
}

fn read_midi_macro(data: &[u8], pos: usize, out: &mut Vec<u8>) {
    out.clear();
    if pos + 32 > data.len() {
        return;
    }
    for &b in &data[pos..pos + 32] {
        if b == 0 {
            break;
        }
        if (0x20..=0x7E).contains(&b) {
            out.push(b);
        }
    }
    while out.last() == Some(&b' ') {
        out.pop();
    }
}

fn parse_old_instrument(bytes: &[u8]) -> Instrument {
    if bytes.len() < 554 || &bytes[0..4] != b"IMPI" {
        return Instrument::default();
    }
    let mut ins = Instrument {
        name: text(&bytes[32..58]),
        fadeout: (read_u16_le(bytes, 24) as u32 * 64).min(u16::MAX as u32) as u16,
        global_volume: 128,
        default_pan: None,
        nna: map_nna(bytes[26]),
        dct: map_dct(bytes[27]),
        dca: DuplicateCheckAction::Cut,
        pitch_pan_center: 60,
        ..Default::default()
    };
    let flags = bytes[17];
    let mut nodes = Vec::new();
    for i in 0..25 {
        let tick = bytes[504 + i * 2];
        if tick == 0xFF {
            break;
        }
        let value = bytes[504 + i * 2 + 1] as i16;
        nodes.push(EnvelopeNode {
            tick: tick as u16,
            value: value.clamp(0, 64),
        });
    }
    let loop_range = if flags & 0x02 != 0 {
        let s = bytes[18];
        let e = bytes[19];
        if (s as usize) < nodes.len() && (e as usize) < nodes.len() && e >= s {
            Some((s, e))
        } else {
            None
        }
    } else {
        None
    };
    let sustain_range = if flags & 0x04 != 0 {
        let s = bytes[20];
        let e = bytes[21];
        if (s as usize) < nodes.len() && (e as usize) < nodes.len() && e >= s {
            Some((s, e))
        } else {
            None
        }
    } else {
        None
    };
    let enabled = flags & 0x01 != 0 && !nodes.is_empty();
    ins.volume_envelope = Envelope {
        enabled,
        nodes,
        loop_range,
        sustain_range,
        ..Default::default()
    };
    fill_sample_map(&mut ins, &bytes[64..304], None);
    ins
}

fn parse_new_instrument(bytes: &[u8], data: &[u8], pos: usize) -> Instrument {
    if bytes.len() < 554 || &bytes[0..4] != b"IMPI" {
        return Instrument::default();
    }
    let base = &bytes[..554];
    let gbv = base[24];
    let dfp = base[25];
    let default_pan = if dfp & 0x80 == 0 {
        let pan = (dfp & 0x7F) as u16 * 4;
        Some(if pan > 256 { 128 } else { pan.min(255) as u8 })
    } else {
        None
    };
    let ifc = base[58];
    let ifr = base[59];
    let mut ins = Instrument {
        name: text(&base[32..58]),
        fadeout: (read_u16_le(base, 20) as u32 * 32).min(u16::MAX as u32) as u16,
        global_volume: ((gbv / 2) * 2).min(128),
        default_pan,
        pan_swing: base[27].min(64),
        volume_swing: base[26].min(100),
        nna: map_nna(base[17]),
        dct: map_dct(base[18]),
        dca: map_dca(base[19]),
        pitch_pan_separation: base[22] as i8,
        pitch_pan_center: base[23],
        filter_cutoff: (ifc & 0x80 != 0).then_some(ifc & 0x7F),
        filter_resonance: (ifr & 0x80 != 0).then_some(ifr & 0x7F),
        ..Default::default()
    };

    let extended = base[550..554] == *b"MPTX" || base[550..554] == *b"XTPM";
    let high = if extended && pos + 554 <= data.len() {
        Some(&data[(pos + 554).min(data.len())..(pos + 674).min(data.len())])
    } else {
        None
    };
    fill_sample_map(&mut ins, &base[64..304], high);

    ins.volume_envelope = parse_envelope(&base[304..386], 0, false);
    ins.panning_envelope = parse_envelope(&base[386..468], 32, false);
    ins.pitch_envelope = parse_envelope(&base[468..550], 32, true);
    ins
}

fn parse_envelope(raw: &[u8], offset: i16, pitch: bool) -> Envelope {
    if raw.len() < 82 {
        return Envelope::default();
    }
    let flags = raw[0];
    let num = (raw[1] as usize).min(25);
    let mut nodes = Vec::with_capacity(num);
    let mut last_tick = 0u16;
    for i in 0..num {
        let v = (raw[6 + i * 3] as i8 as i16 + offset).clamp(0, 64);
        let mut tick = read_u16_le(raw, 6 + i * 3 + 1);
        if i > 0 && tick < last_tick && (tick & 0xFF00) == 0 {
            tick |= last_tick & 0xFF00;
            if tick < last_tick {
                tick = tick.wrapping_add(0x100);
            }
        }
        last_tick = tick;
        nodes.push(EnvelopeNode { tick, value: v });
    }
    let count = nodes.len();
    let loop_range = if flags & 0x02 != 0 {
        let s = raw[2];
        let e = raw[3];
        if (s as usize) < count && (e as usize) < count && e >= s {
            Some((s, e))
        } else {
            None
        }
    } else {
        None
    };
    let sustain_range = if flags & 0x04 != 0 {
        let s = raw[4];
        let e = raw[5];
        if (s as usize) < count && (e as usize) < count && e >= s {
            Some((s, e))
        } else {
            None
        }
    } else {
        None
    };
    Envelope {
        enabled: flags & 0x01 != 0 && !nodes.is_empty(),
        carry: flags & 0x08 != 0,
        is_filter: pitch && flags & 0x80 != 0,
        nodes,
        loop_range,
        sustain_range,
    }
}

fn fill_sample_map(ins: &mut Instrument, keyboard: &[u8], high: Option<&[u8]>) {
    for i in 0..120usize {
        if i * 2 + 1 >= keyboard.len() {
            break;
        }
        let mut sample = keyboard[i * 2 + 1] as u16;
        if let Some(h) = high {
            if let Some(&b) = h.get(i) {
                sample |= (b as u16) << 8;
            }
        }
        if sample as usize >= 4000 {
            sample = 0;
        }
        let raw_note = keyboard[i * 2];
        let mapped = if raw_note < 120 { raw_note } else { i as u8 };
        ins.note_sample_map[i] = (mapped, sample);
    }
}

fn map_nna(v: u8) -> NewNoteAction {
    match v {
        1 => NewNoteAction::Continue,
        2 => NewNoteAction::NoteOff,
        3 => NewNoteAction::NoteFade,
        _ => NewNoteAction::Cut,
    }
}

fn map_dct(v: u8) -> DuplicateCheckType {
    match v {
        1 => DuplicateCheckType::Note,
        2 => DuplicateCheckType::Sample,
        3 => DuplicateCheckType::Instrument,
        _ => DuplicateCheckType::Off,
    }
}

fn map_dca(v: u8) -> DuplicateCheckAction {
    match v {
        1 => DuplicateCheckAction::NoteOff,
        2 => DuplicateCheckAction::NoteFade,
        _ => DuplicateCheckAction::Cut,
    }
}

fn parse_sample(data: &[u8], h: &[u8], cwtv: u16) -> (Sample, usize) {
    let name = text(&h[20..46]);
    let filename = text(&h[4..17]);
    let gvl = h[17];
    let flags = h[18];
    let vol = h[19];
    let cvt = h[46];
    let dfp = h[47];
    let length = read_u32_le(h, 48) as usize;
    let loop_begin = read_u32_le(h, 52);
    let loop_end_in = read_u32_le(h, 56);
    let c5_in = read_u32_le(h, 60);
    let sus_begin = read_u32_le(h, 64);
    let sus_end_in = read_u32_le(h, 68);
    let ptr = read_u32_le(h, 72) as usize;
    // Compressed IT samples can expand to at most 8 frames per byte (1-bit
    // blocks); all other encodings to at most 2 (ADPCM nibbles).
    let frames_per_byte = if flags & 0x08 != 0 { 8 } else { 2 };
    let length = crate::bounded_sample_frames(
        length,
        data.len()
            .saturating_sub(ptr)
            .saturating_mul(frames_per_byte),
    );
    let vib_rate = h.get(76).copied().unwrap_or(0);
    let vib_depth = h.get(77).copied().unwrap_or(0) & 0x7F;
    let vib_sweep = h.get(78).copied().unwrap_or(0);
    let vib_type = h.get(79).copied().unwrap_or(0);
    const IT_VIB_TO_XM: [u8; 8] = [0, 3, 1, 4, 2, 0, 0, 0];
    let auto_vibrato = openmodplug_core::AutoVibrato {
        waveform: IT_VIB_TO_XM[(vib_type & 7) as usize],
        sweep: vib_sweep,
        depth: vib_depth,
        rate: vib_rate,
    };

    let c5_speed = if c5_in == 0 { 8363 } else { c5_in.max(256) };
    let default_pan = if dfp & 0x80 != 0 {
        Some((((dfp & 0x7F) as u16) * 4).min(255) as u8)
    } else {
        None
    };

    let len_u32 = length.min(u32::MAX as usize) as u32;
    let mut loop_info = None;
    if flags & IT_SAMPLE_LOOP != 0 {
        let start = loop_begin.min(len_u32);
        let end = loop_end_in.min(len_u32);
        if end > start {
            loop_info = Some(SampleLoop {
                start,
                end,
                mode: if flags & IT_SAMPLE_BIDI_LOOP != 0 {
                    LoopMode::PingPong
                } else {
                    LoopMode::Forward
                },
            });
        }
    }
    let mut sustain_loop = None;
    if flags & IT_SAMPLE_SUSTAIN != 0 {
        let start = sus_begin.min(len_u32);
        let end = sus_end_in.min(len_u32);
        if end > start {
            sustain_loop = Some(SampleLoop {
                start,
                end,
                mode: if flags & IT_SAMPLE_BIDI_SUSTAIN != 0 {
                    LoopMode::PingPong
                } else {
                    LoopMode::Forward
                },
            });
        }
    }

    let source = if ptr < data.len() {
        &data[ptr..]
    } else {
        &[][..]
    };
    let (sample_data, consumed) = decode_it_sample(source, length, flags, cvt, cwtv);
    let end = ptr.saturating_add(consumed).min(data.len());

    let sample = Sample {
        name,
        filename,
        default_volume: vol.min(64),
        global_volume: gvl.min(64),
        default_pan,
        c5_speed,
        relative_note: 0,
        finetune: 0,
        loop_info,
        sustain_loop,
        auto_vibrato,
        adlib: None,
        data: sample_data,
    };
    (sample, end)
}

fn decode_it_sample(
    source: &[u8],
    length: usize,
    flags: u8,
    cvt: u8,
    cwtv: u16,
) -> (SampleData, usize) {
    let bit16 = flags & 0x02 != 0;
    let stereo = flags & 0x04 != 0 && cwtv >= 0x0214;
    let compressed = flags & 0x08 != 0;
    let signed = cvt & 0x01 != 0;
    let big_endian = cvt & 0x02 != 0;
    let delta = cvt & 0x04 != 0;
    let ptm8to16 = cvt & 0x08 != 0 && bit16;

    if compressed {
        let is215 = delta;
        let (data, consumed) = decode_it_compressed(source, length, bit16, stereo, is215);
        return (data, consumed);
    }
    if !bit16 && cvt == 0xFF {
        let (data, consumed) = decode_adpcm(source, length);
        return (data, consumed);
    }
    if bit16 && ptm8to16 {
        let (data, consumed) = decode_ptm8to16(source, length);
        return (data, consumed);
    }

    if bit16 {
        if stereo {
            let mut out = vec![[0i16; 2]; length];
            let elem = 2usize;
            let block = length.saturating_mul(elem);
            let left_bytes = source.len().min(block);
            let left_count = (left_bytes / elem).min(length);
            let mut acc = 0u16;
            for (i, frame) in out.iter_mut().enumerate().take(left_count) {
                let at = i * 2;
                let raw = if big_endian {
                    read_u16_be_at(source, at)
                } else {
                    read_u16_le(source, at)
                };
                frame[0] = decode_16(raw, signed, delta, &mut acc);
            }
            let right_slice = source.get(block..).unwrap_or(&[]);
            let right_count = (right_slice.len() / elem).min(length);
            let mut acc = 0u16;
            for (i, frame) in out.iter_mut().enumerate().take(right_count) {
                let at = i * 2;
                let raw = if big_endian {
                    read_u16_be_at(right_slice, at)
                } else {
                    read_u16_le(right_slice, at)
                };
                frame[1] = decode_16(raw, signed, delta, &mut acc);
            }
            let consumed = length.saturating_mul(elem).saturating_mul(2);
            (SampleData::Stereo16(out), consumed)
        } else {
            let mut out = vec![0i16; length];
            let elem = 2usize;
            let count = (source.len() / elem).min(length);
            let mut acc = 0u16;
            for (i, slot) in out.iter_mut().enumerate().take(count) {
                let at = i * 2;
                let raw = if big_endian {
                    read_u16_be_at(source, at)
                } else {
                    read_u16_le(source, at)
                };
                *slot = decode_16(raw, signed, delta, &mut acc);
            }
            (SampleData::Mono16(out), length.saturating_mul(elem))
        }
    } else if stereo {
        let mut out = vec![[0i8; 2]; length];
        let left_count = source.len().min(length);
        let mut acc = 0u8;
        for (i, frame) in out.iter_mut().enumerate().take(left_count) {
            frame[0] = decode_8(source[i], signed, delta, &mut acc);
        }
        let right_slice = source.get(length..).unwrap_or(&[]);
        let right_count = right_slice.len().min(length);
        let mut acc = 0u8;
        for (i, frame) in out.iter_mut().enumerate().take(right_count) {
            frame[1] = decode_8(right_slice[i], signed, delta, &mut acc);
        }
        (SampleData::Stereo8(out), length.saturating_mul(2))
    } else {
        let mut out = vec![0i8; length];
        let count = source.len().min(length);
        let mut acc = 0u8;
        for (i, slot) in out.iter_mut().enumerate().take(count) {
            *slot = decode_8(source[i], signed, delta, &mut acc);
        }
        (SampleData::Mono8(out), length)
    }
}

fn read_u16_be_at(data: &[u8], at: usize) -> u16 {
    let b0 = data.get(at).copied().unwrap_or(0);
    let b1 = data.get(at + 1).copied().unwrap_or(0);
    u16::from_be_bytes([b0, b1])
}

fn decode_8(raw: u8, signed: bool, delta: bool, acc: &mut u8) -> i8 {
    if delta {
        *acc = acc.wrapping_add(raw);
        *acc as i8
    } else if signed {
        raw as i8
    } else {
        (raw as i16 - 128) as i8
    }
}

fn decode_16(raw: u16, signed: bool, delta: bool, acc: &mut u16) -> i16 {
    if delta {
        *acc = acc.wrapping_add(raw);
        *acc as i16
    } else if signed {
        raw as i16
    } else {
        (raw as i32 - 0x8000) as i16
    }
}

fn decode_adpcm(source: &[u8], length: usize) -> (SampleData, usize) {
    let mut out = vec![0i8; length];
    if source.len() < 16 {
        return (SampleData::Mono8(out), 0);
    }
    let mut table = [0i8; 16];
    for (i, t) in table.iter_mut().enumerate() {
        *t = source[i] as i8;
    }
    let read_len = length.div_ceil(2).min(source.len() - 16);
    let mut delta = 0u8;
    let mut index = 0usize;
    for &byte in &source[16..16 + read_len] {
        delta = delta.wrapping_add(table[(byte & 0x0F) as usize] as u8);
        if index < length {
            out[index] = delta as i8;
            index += 1;
        }
        delta = delta.wrapping_add(table[((byte >> 4) & 0x0F) as usize] as u8);
        if index < length {
            out[index] = delta as i8;
            index += 1;
        }
    }
    (SampleData::Mono8(out), 16 + read_len)
}

fn decode_ptm8to16(source: &[u8], length: usize) -> (SampleData, usize) {
    let mut out = vec![0i16; length];
    let count = (source.len() / 2).min(length);
    let mut delta = 0u16;
    for (i, slot) in out.iter_mut().enumerate().take(count) {
        let at = i * 2;
        delta = delta.wrapping_add(source[at] as u16);
        let lo = delta & 0xFF;
        delta = delta.wrapping_add(source[at + 1] as u16);
        *slot = (lo | ((delta & 0xFF) << 8)) as i16;
    }
    (SampleData::Mono16(out), length.saturating_mul(2))
}

struct BitReader<'a> {
    data: &'a [u8],
    pos: usize,
    bit_buf: u32,
    bit_num: u32,
}

impl<'a> BitReader<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self {
            data,
            pos: 0,
            bit_buf: 0,
            bit_num: 0,
        }
    }

    fn read_bits(&mut self, num: i32) -> Option<u32> {
        if num <= 0 || num > 31 {
            return Some(0);
        }
        let n = num as u32;
        while self.bit_num < n {
            let byte = *self.data.get(self.pos)?;
            self.pos += 1;
            self.bit_buf |= (byte as u32) << self.bit_num;
            self.bit_num += 8;
        }
        let mask = (1u32 << n) - 1;
        let value = self.bit_buf & mask;
        self.bit_buf >>= n;
        self.bit_num -= n;
        Some(value)
    }
}

fn it_change_width(cur_width: &mut i32, raw_width: u32) {
    let mut width = raw_width as i32 + 1;
    if width >= *cur_width {
        width += 1;
    }
    *cur_width = width;
}

struct ItPcmWriter<'a> {
    mono8: &'a mut [i8],
    mono16: &'a mut [i16],
    bit16: bool,
    channels: usize,
    chn: usize,
    written: usize,
}

impl ItPcmWriter<'_> {
    fn write(&mut self, mut v: i32, top_bit: i32, is215: bool, mem1: &mut u32, mem2: &mut u32) {
        if v & top_bit != 0 {
            v -= top_bit << 1;
        }
        *mem1 = mem1.wrapping_add(v as u32);
        *mem2 = mem2.wrapping_add(*mem1);
        let out = if is215 { *mem2 } else { *mem1 };
        let idx = self.written * self.channels + self.chn;
        if self.bit16 {
            if idx < self.mono16.len() {
                self.mono16[idx] = out as u16 as i16;
            }
        } else if idx < self.mono8.len() {
            self.mono8[idx] = out as u8 as i8;
        }
        self.written += 1;
    }
}

fn decode_it_compressed(
    source: &[u8],
    length: usize,
    bit16: bool,
    stereo: bool,
    is215: bool,
) -> (SampleData, usize) {
    let channels = if stereo { 2 } else { 1 };
    let mut mono8 = if !bit16 {
        vec![0i8; length * channels]
    } else {
        Vec::new()
    };
    let mut mono16 = if bit16 {
        vec![0i16; length * channels]
    } else {
        Vec::new()
    };
    let def_width = if bit16 { 17 } else { 9 };
    let fetch_a = if bit16 { 4 } else { 3 };
    let lower_b = if bit16 { -8 } else { -4 };
    let upper_b = if bit16 { 7 } else { 3 };
    let block_samples = if bit16 { 0x8000 / 2 } else { 0x8000 };
    let mut cursor = 0usize;
    for chn in 0..channels {
        let mut writer = ItPcmWriter {
            mono8: &mut mono8[..],
            mono16: &mut mono16[..],
            bit16,
            channels,
            chn,
            written: 0,
        };
        while writer.written < length && cursor + 2 <= source.len() {
            let compressed_size = read_u16_le(source, cursor) as usize;
            cursor += 2;
            if compressed_size == 0 {
                continue;
            }
            let end = cursor.saturating_add(compressed_size).min(source.len());
            let block = &source[cursor..end];
            cursor = cursor.saturating_add(compressed_size).min(source.len());
            let mut bits = BitReader::new(block);
            let mut mem1 = 0u32;
            let mut mem2 = 0u32;
            let mut width = def_width;
            let mut remaining = (length - writer.written).min(block_samples);
            while remaining > 0 {
                if !(1..=def_width).contains(&width) {
                    break;
                }
                let Some(v) = bits.read_bits(width) else {
                    break;
                };
                let top_bit = 1i32 << (width - 1);
                if width <= 6 {
                    if v as i32 == top_bit {
                        let Some(raw) = bits.read_bits(fetch_a) else {
                            break;
                        };
                        it_change_width(&mut width, raw);
                    } else {
                        writer.write(v as i32, top_bit, is215, &mut mem1, &mut mem2);
                        remaining -= 1;
                    }
                } else if width < def_width {
                    let lo = top_bit + lower_b;
                    let hi = top_bit + upper_b;
                    let vi = v as i32;
                    if vi >= lo && vi <= hi {
                        it_change_width(&mut width, (vi - lo) as u32);
                    } else {
                        writer.write(vi, top_bit, is215, &mut mem1, &mut mem2);
                        remaining -= 1;
                    }
                } else if v & (top_bit as u32) != 0 {
                    width = ((v & !(top_bit as u32)) as i32) + 1;
                } else {
                    writer.write(
                        (v & !(top_bit as u32)) as i32,
                        top_bit >> 1,
                        is215,
                        &mut mem1,
                        &mut mem2,
                    );
                    remaining -= 1;
                }
            }
        }
    }
    let consumed = cursor;
    let data = if bit16 {
        if stereo {
            let mut out = vec![[0i16; 2]; length];
            for (i, frame) in out.iter_mut().enumerate() {
                frame[0] = mono16[i * 2];
                frame[1] = mono16[i * 2 + 1];
            }
            SampleData::Stereo16(out)
        } else {
            SampleData::Mono16(mono16)
        }
    } else if stereo {
        let mut out = vec![[0i8; 2]; length];
        for (i, frame) in out.iter_mut().enumerate() {
            frame[0] = mono8[i * 2];
            frame[1] = mono8[i * 2 + 1];
        }
        SampleData::Stereo8(out)
    } else {
        SampleData::Mono8(mono8)
    };
    (data, consumed)
}

fn scan_pattern_channels(data: &[u8], pos: usize) -> (usize, usize) {
    if pos == 0 || pos + 8 > data.len() {
        return (1, pos.min(data.len()));
    }
    let length = read_u16_le(data, pos) as usize;
    let rows = read_u16_le(data, pos + 2) as usize;
    let end = pos.saturating_add(8).saturating_add(length).min(data.len());
    if !(1..=MAX_PATTERN_ROWS).contains(&rows) || pos + 8 > data.len() {
        return (1, end);
    }
    let chunk = &data[pos + 8..end];
    let mut masks: Vec<u8> = Vec::new();
    let mut max_ch = 1usize;
    let mut i = 0usize;
    let mut row = 0usize;
    while row < rows && i < chunk.len() {
        let b = chunk[i];
        i += 1;
        if b == 0 {
            row += 1;
            continue;
        }
        let mut ch = (b & 0x7F) as usize;
        ch = ch.saturating_sub(1);
        if ch >= masks.len() {
            masks.resize(ch + 1, 0);
        }
        if b & 0x80 != 0 {
            if i >= chunk.len() {
                break;
            }
            masks[ch] = chunk[i];
            i += 1;
        }
        let mask = masks[ch];
        if mask & 0x0F != 0 && ch < MAX_CHANNELS {
            max_ch = max_ch.max(ch + 1);
        }
        let mut need = 0usize;
        if mask & 1 != 0 {
            need += 1;
        }
        if mask & 2 != 0 {
            need += 1;
        }
        if mask & 4 != 0 {
            need += 1;
        }
        if mask & 8 != 0 {
            need += 2;
        }
        if i.saturating_add(need) > chunk.len() {
            break;
        }
        i += need;
    }
    (max_ch, end)
}

fn find_channel_names(
    data: &[u8],
    start: usize,
    ins_pos: &[usize],
    smp_pos: &[usize],
    pat_pos: &[usize],
    msgoffset: usize,
    special: u16,
) -> Option<usize> {
    if start >= data.len() {
        return None;
    }
    let mut min_ptr = data.len();
    for &p in ins_pos.iter().chain(smp_pos.iter()).chain(pat_pos.iter()) {
        if p > 0 && p < min_ptr {
            min_ptr = p;
        }
    }
    if special & 0x0001 != 0 && msgoffset > 0 {
        min_ptr = min_ptr.min(msgoffset);
    }
    let end = min_ptr.min(data.len());
    if start >= end {
        return None;
    }
    let tail = &data[start..end];
    let rel = tail.windows(4).position(|w| w == b"CNAM")?;
    let len_at = start + rel + 4;
    if len_at + 4 > end {
        return None;
    }
    let size = read_u32_le(data, len_at) as usize;
    Some((size / 20).min(MAX_CHANNELS))
}

fn parse_pattern(data: &[u8], pos: usize, channels: usize) -> (u16, Vec<Cell>) {
    let mut rows = 64usize;
    let mut chunk: &[u8] = &[];
    if pos != 0 && pos + 8 <= data.len() {
        let length = read_u16_le(data, pos) as usize;
        let r = read_u16_le(data, pos + 2) as usize;
        if (1..=MAX_PATTERN_ROWS).contains(&r) {
            rows = r;
        }
        let end = pos.saturating_add(8).saturating_add(length).min(data.len());
        if pos + 8 <= end {
            chunk = &data[pos + 8..end];
        }
    }
    let mut cells = vec![Cell::default(); rows * channels];
    let mut masks = vec![0u8; channels];
    let mut last_note = vec![Note::None; channels];
    let mut last_instr = vec![0u8; channels];
    let mut last_vol = vec![VolumeCommand::default(); channels];
    let mut last_effect = vec![EffectCommand::default(); channels];
    let mut i = 0usize;
    let mut row = 0usize;
    while row < rows && i < chunk.len() {
        let b = chunk[i];
        i += 1;
        if b == 0 {
            row += 1;
            continue;
        }
        let mut ch = (b & 0x7F) as usize;
        ch = ch.saturating_sub(1);
        if ch >= channels {
            // This should not happen after the channel scan, but consume the
            // entry safely if it does.
            if b & 0x80 != 0 && i < chunk.len() {
                i += 1;
            }
            continue;
        }
        if b & 0x80 != 0 {
            if i >= chunk.len() {
                break;
            }
            masks[ch] = chunk[i];
            i += 1;
        }
        let mask = masks[ch];
        let idx = row * channels + ch;
        let cell = &mut cells[idx];
        if mask & 0x10 != 0 {
            cell.note = last_note[ch];
        }
        if mask & 0x20 != 0 {
            cell.instrument = last_instr[ch];
        }
        if mask & 0x40 != 0 {
            cell.volume_cmd = last_vol[ch];
        }
        if mask & 0x80 != 0 {
            cell.effect = last_effect[ch];
        }
        if mask & 1 != 0 {
            if i >= chunk.len() {
                break;
            }
            let note = map_it_note(chunk[i]);
            i += 1;
            cell.note = note;
            last_note[ch] = note;
        }
        if mask & 2 != 0 {
            if i >= chunk.len() {
                break;
            }
            let instrument = chunk[i];
            i += 1;
            cell.instrument = instrument;
            last_instr[ch] = instrument;
        }
        if mask & 4 != 0 {
            if i >= chunk.len() {
                break;
            }
            let volume = map_it_volume(chunk[i]);
            i += 1;
            cell.volume_cmd = volume;
            last_vol[ch] = volume;
        }
        if mask & 8 != 0 {
            if i + 1 >= chunk.len() {
                break;
            }
            let raw_cmd = chunk[i];
            let param = chunk[i + 1];
            i += 2;
            let effect = map_it_effect(raw_cmd, param);
            cell.effect = effect;
            last_effect[ch] = effect;
        }
    }
    (rows as u16, cells)
}

fn map_it_note(raw: u8) -> Note {
    match raw {
        0..=119 => Note::Pitch(raw),
        120..=252 => Note::NoteFade,
        253 => Note::None,
        254 => Note::NoteCut,
        _ => Note::KeyOff,
    }
}

fn map_it_volume(vol: u8) -> VolumeCommand {
    let (op, param) = if vol <= 64 {
        (vol::SET_VOLUME, vol)
    } else if vol < 75 {
        (vol::FINE_VOLUME_SLIDE_UP, vol - 65)
    } else if vol < 85 {
        (vol::FINE_VOLUME_SLIDE_DOWN, vol - 75)
    } else if vol < 95 {
        (vol::VOLUME_SLIDE_UP, vol - 85)
    } else if vol < 105 {
        (vol::VOLUME_SLIDE_DOWN, vol - 95)
    } else if vol < 115 {
        (VOL_PITCH_SLIDE_DOWN, vol - 105)
    } else if vol < 125 {
        (VOL_PITCH_SLIDE_UP, vol - 115)
    } else if (128..=192).contains(&vol) {
        (vol::SET_PAN, (((vol - 128) as u16 * 4).min(255)) as u8)
    } else if (193..=202).contains(&vol) {
        (vol::TONE_PORTA, vol - 193)
    } else if (203..=212).contains(&vol) {
        (vol::VIBRATO_DEPTH, vol - 203)
    } else if (223..=232).contains(&vol) {
        (VOL_OFFSET, vol - 223)
    } else {
        (vol::NONE, 0)
    };
    VolumeCommand { op, param }
}

fn map_it_effect(raw_command: u8, param: u8) -> EffectCommand {
    if raw_command == 0 {
        return EffectCommand::default();
    }
    let letter = raw_command | 0x40;
    match letter {
        b'A' => EffectCommand {
            op: fx::SPEED_TEMPO,
            param,
        },
        b'B' => EffectCommand {
            op: fx::POSITION_JUMP,
            param,
        },
        b'C' => EffectCommand {
            op: fx::PATTERN_BREAK,
            param: hex_row_to_bcd(param),
        },
        b'D' => EffectCommand {
            op: fx::VOLUME_SLIDE,
            param,
        },
        b'E' => EffectCommand {
            op: fx::PORTA_DOWN,
            param,
        },
        b'F' => EffectCommand {
            op: fx::PORTA_UP,
            param,
        },
        b'G' => EffectCommand {
            op: fx::TONE_PORTA,
            param,
        },
        b'H' => EffectCommand {
            op: fx::VIBRATO,
            param,
        },
        b'J' => EffectCommand {
            op: if param == 0 {
                fx::IT_ARPEGGIO_MEM
            } else {
                fx::ARPEGGIO
            },
            param,
        },
        b'K' => EffectCommand {
            op: fx::VIBRATO_VOL_SLIDE,
            param,
        },
        b'L' => EffectCommand {
            op: fx::TONE_PORTA_VOL_SLIDE,
            param,
        },
        b'M' => EffectCommand {
            op: fx::CHANNEL_VOLUME,
            param,
        },
        b'N' => EffectCommand {
            op: fx::CHANNEL_VOL_SLIDE,
            param,
        },
        b'I' => EffectCommand {
            op: fx::TREMOR,
            param,
        },
        b'O' => EffectCommand {
            op: fx::SAMPLE_OFFSET,
            param,
        },
        b'Q' => EffectCommand {
            op: fx::RETRIG,
            param,
        },
        b'R' => EffectCommand {
            op: fx::TREMOLO,
            param,
        },
        b'S' => EffectCommand {
            op: fx::SPECIAL,
            param,
        },
        b'T' => EffectCommand {
            op: fx::SET_TEMPO,
            param,
        },
        b'V' => EffectCommand {
            op: fx::GLOBAL_VOLUME,
            param,
        },
        b'W' => EffectCommand {
            op: fx::GLOBAL_VOL_SLIDE,
            param,
        },
        b'X' => EffectCommand {
            op: fx::SET_PAN,
            param,
        },
        b'Y' => EffectCommand {
            op: fx::PANBRELLO,
            param,
        },
        _ => EffectCommand { op: letter, param },
    }
}

fn hex_row_to_bcd(param: u8) -> u8 {
    let row = (param as u16).min(99) as u8;
    ((row / 10) << 4) | (row % 10)
}

fn decode_message(raw: &[u8]) -> String {
    let mut end = raw.len();
    while end > 0 && raw[end - 1] == 0 {
        end -= 1;
    }
    let raw = &raw[..end];
    let mut n_cr = 0usize;
    let mut n_lf = 0usize;
    let mut n_crlf = 0usize;
    for i in 0..raw.len() {
        let c = raw[i];
        if c == b'\r' {
            n_cr += 1;
        } else if c == b'\n' {
            n_lf += 1;
        }
        if i > 0 && raw[i - 1] == b'\r' && c == b'\n' {
            n_crlf += 1;
        }
    }
    let crlf = n_cr == n_lf && n_cr == n_crlf;
    let cr = n_cr > 0 && n_lf == 0;
    let lf = n_cr == 0 && n_lf > 0;
    let mixed = !crlf && !cr && !lf;
    let mut out = Vec::with_capacity(raw.len());
    let mut i = 0usize;
    while i < raw.len() {
        let c = raw[i];
        match c {
            b'\r' => {
                if crlf {
                    i += 1;
                    out.push(b'\n');
                } else if cr || mixed {
                    out.push(b'\n');
                } else {
                    out.push(b' ');
                }
            }
            b'\n' => {
                if lf || mixed {
                    out.push(b'\n');
                } else {
                    out.push(b' ');
                }
            }
            0 => out.push(b' '),
            _ => out.push(c),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn valid_chunk_id(code: &[u8]) -> bool {
    code.len() == 4 && code.iter().all(|&b| b < 0x80) && code.iter().any(|&b| (b & 0x60) != 0)
}

fn parse_xtpm(data: &[u8], start: usize, instruments: &mut [Instrument]) {
    let mut pos = start;
    let count = instruments.len();
    while pos + 6 <= data.len() {
        let code = &data[pos..pos + 4];
        if code == b"STPM" || code == b"MPTS" || code == b"228\x04" || !valid_chunk_id(code) {
            break;
        }
        let size = read_u16_le(data, pos + 4) as usize;
        pos += 6;
        if size == 0 || count == 0 {
            break;
        }
        let total = match size.checked_mul(count) {
            Some(v) => v,
            None => break,
        };
        if pos.saturating_add(total) > data.len() {
            break;
        }
        for (i, ins) in instruments.iter_mut().enumerate() {
            let field = &data[pos + i * size..pos + (i + 1) * size];
            apply_xtpm_field(ins, code, field);
        }
        pos += total;
    }
}

fn read_sized_le(field: &[u8], max: usize) -> u32 {
    let n = field.len().min(max).min(4);
    let mut value = 0u32;
    for (i, &b) in field.iter().take(n).enumerate() {
        value |= (b as u32) << (i * 8);
    }
    value
}

fn apply_xtpm_field(ins: &mut Instrument, code: &[u8], field: &[u8]) {
    match code {
        b"..OF" => {
            let v = read_sized_le(field, 4);
            ins.fadeout = v.min(u16::MAX as u32) as u16;
        }
        b"..Fd" => {
            let v = read_sized_le(field, 1);
            let set = |env: &mut Envelope, enabled: u32, sustain: u32, loop_: u32, carry: u32| {
                env.enabled = v & enabled != 0;
                env.carry = v & carry != 0;
                if v & loop_ == 0 {
                    env.loop_range = None;
                }
                if v & sustain == 0 {
                    env.sustain_range = None;
                }
            };
            set(&mut ins.volume_envelope, 0x0001, 0x0002, 0x0004, 0x0800);
            set(&mut ins.panning_envelope, 0x0008, 0x0010, 0x0020, 0x1000);
            set(&mut ins.pitch_envelope, 0x0040, 0x0080, 0x0100, 0x2000);
            ins.pitch_envelope.is_filter = v & 0x0400 != 0;
            if v & 0x0200 == 0 {
                ins.default_pan = None;
            }
        }
        b"..VG" => {
            let v = read_sized_le(field, 4);
            ins.global_volume = (v.saturating_mul(2)).min(128) as u8;
        }
        b"...P" => {
            let v = read_sized_le(field, 4);
            ins.default_pan = Some(v.min(255) as u8);
        }
        b"..SP" => {
            if let Some(&b) = field.first() {
                ins.pan_swing = b.min(64);
            }
        }
        b"..RV" => {
            if let Some(&b) = field.first() {
                ins.volume_swing = b.min(100);
            }
        }
        b".ANN" => {
            if let Some(&b) = field.first() {
                ins.nna = map_nna(b);
            }
        }
        b".TCD" => {
            if let Some(&b) = field.first() {
                ins.dct = map_dct(b);
            }
        }
        b".AND" => {
            if let Some(&b) = field.first() {
                ins.dca = map_dca(b);
            }
        }
        b".SPP" => {
            if let Some(&b) = field.first() {
                ins.pitch_pan_separation = b as i8;
            }
        }
        b".CPP" => {
            if let Some(&b) = field.first() {
                ins.pitch_pan_center = b;
            }
        }
        b".CFI" => {
            if let Some(&b) = field.first() {
                ins.filter_cutoff = if b & 0x80 != 0 { Some(b & 0x7F) } else { None };
            }
        }
        b".RFI" => {
            if let Some(&b) = field.first() {
                ins.filter_resonance = if b & 0x80 != 0 { Some(b & 0x7F) } else { None };
            }
        }
        b"..MF" => {
            if let Some(&b) = field.first() {
                ins.filter_mode = match b {
                    0 => InstrumentFilterMode::LowPass,
                    1 => InstrumentFilterMode::HighPass,
                    _ => InstrumentFilterMode::Unchanged,
                };
            }
        }
        b".SLV" => update_env_loop(&mut ins.volume_envelope, field, true, false),
        b".ELV" => update_env_loop(&mut ins.volume_envelope, field, false, false),
        b".BSV" => update_env_loop(&mut ins.volume_envelope, field, true, true),
        b".ESV" => update_env_loop(&mut ins.volume_envelope, field, false, true),
        b".SLP" => update_env_loop(&mut ins.panning_envelope, field, true, false),
        b".ELP" => update_env_loop(&mut ins.panning_envelope, field, false, false),
        b".BSP" => update_env_loop(&mut ins.panning_envelope, field, true, true),
        b".ESP" => update_env_loop(&mut ins.panning_envelope, field, false, true),
        b"SLiP" => update_env_loop(&mut ins.pitch_envelope, field, true, false),
        b"ELiP" => update_env_loop(&mut ins.pitch_envelope, field, false, false),
        b"BSiP" => update_env_loop(&mut ins.pitch_envelope, field, true, true),
        b"ESiP" => update_env_loop(&mut ins.pitch_envelope, field, false, true),
        _ => {}
    }
}

fn update_env_loop(env: &mut Envelope, field: &[u8], start: bool, sustain: bool) {
    let Some(&value) = field.first() else {
        return;
    };
    if sustain {
        let s = if start {
            value
        } else {
            env.sustain_range.map(|(s, _)| s).unwrap_or(0)
        };
        let e = if start {
            env.sustain_range.map(|(_, e)| e).unwrap_or(value)
        } else {
            value
        };
        env.sustain_range = (s <= e).then_some((s, e));
    } else {
        let s = if start {
            value
        } else {
            env.loop_range.map(|(s, _)| s).unwrap_or(0)
        };
        let e = if start {
            env.loop_range.map(|(_, e)| e).unwrap_or(value)
        } else {
            value
        };
        env.loop_range = (s <= e).then_some((s, e));
    }
}

#[allow(clippy::too_many_arguments)]
fn parse_stpm(
    data: &[u8],
    start: usize,
    channels: &mut usize,
    tempo: &mut u16,
    global_volume: &mut u8,
    mix_volume: &mut u8,
    extra_channels: &mut [(u8, u8)],
    periods_are_hertz: &mut bool,
    pingpong_mode: &mut bool,
    is_mptm: bool,
) {
    // LoadExtendedSongProperties resets playback flags before restoring
    // them from the .FSM chunk.
    *pingpong_mode = false;
    let mut pos = start;
    while pos + 6 <= data.len() {
        let code = &data[pos..pos + 4];
        let size = read_u16_le(data, pos + 4) as usize;
        if code == b"228\x04" || !valid_chunk_id(code) {
            break;
        }
        let data_pos = pos + 6;
        if data_pos.saturating_add(size) > data.len() {
            break;
        }
        let field = &data[data_pos..data_pos + size];
        match code {
            b"...C" => {
                if size >= 2 {
                    let ch = read_u16_le(field, 0) as usize;
                    *channels = (*channels).max(ch.min(MAX_CHANNELS));
                }
            }
            b"..TD" => {
                if size >= 1 {
                    let v = read_sized_le(field, 4);
                    *tempo = v.clamp(32, 255) as u16;
                }
            }
            b".VGD" => {
                if size >= 1 {
                    let v = read_sized_le(field, 4);
                    *global_volume = v.min(128) as u8;
                }
            }
            b".APS" => {
                if size >= 1 {
                    let v = read_sized_le(field, 4);
                    *mix_volume = v.min(128) as u8;
                }
            }
            b"SnhC" => {
                let n = (size / 2).min(extra_channels.len());
                for i in 0..n {
                    let pan = field[i * 2];
                    let vol = field[i * 2 + 1];
                    extra_channels[i] = (pan, vol);
                }
            }
            b".FSM" => {
                if let Some(&flags) = field.first() {
                    if is_mptm {
                        *periods_are_hertz = flags & 0x80 != 0;
                    }
                    // kITPingPongMode = 33.
                    *pingpong_mode = field
                        .get(33 / 8)
                        .map(|b| (b >> (33 % 8)) & 1 != 0)
                        .unwrap_or(false);
                }
            }
            _ => {}
        }
        pos = data_pos + size;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_it_header(
        cwtv: u16,
        cmwt: u16,
        reserved: u32,
        ordnum: u16,
        sep: u8,
        pwd: u8,
    ) -> Vec<u8> {
        let mut data = vec![0u8; 192 + ordnum as usize];
        data[0..4].copy_from_slice(b"IMPM");
        data[32..34].copy_from_slice(&ordnum.to_le_bytes());
        data[40..42].copy_from_slice(&cwtv.to_le_bytes());
        data[42..44].copy_from_slice(&cmwt.to_le_bytes());
        data[44..46].copy_from_slice(&(0x0010u16 | 0x0020 | 0x1000).to_le_bytes());
        data[48] = 64;
        data[49] = 48;
        data[50] = 6;
        data[51] = 125;
        data[52] = sep;
        data[53] = pwd;
        data[60..64].copy_from_slice(&reserved.to_le_bytes());
        data[192..].fill(0xFF);
        data
    }

    #[test]
    fn old_modplug_it_fingerprints_are_detected() {
        let cases = [
            ("cwtv 0888", 0x0888, 0x0214, 0, 1, 128, 0),
            ("cmwt 0888", 0x0214, 0x0888, 0, 1, 128, 0),
            ("cwtv 0217", 0x0217, 0x0200, 0, 1, 128, 0),
            ("cwtv 0214", 0x0214, 0x0202, 0, 1, 128, 0),
            ("cwtv 0300", 0x0300, 0x0300, 0, 256, 128, 0),
        ];
        for (label, cwtv, cmwt, reserved, ordnum, sep, pwd) in cases {
            let data = test_it_header(cwtv, cmwt, reserved, ordnum, sep, pwd);
            let quirks = parse_it(&data).unwrap().quirks;
            assert!(quirks.it_modplug_old, "{label}");
            assert!(quirks.it_original_mix, "{label}");
            assert!(!quirks.it_old_effects, "{label}");
            assert!(!quirks.it_compatible_gxx, "{label}");
            assert!(!quirks.it_periods_are_hertz, "{label}");
            assert!(!quirks.it_extended_filter_range, "{label}");
        }
    }

    #[test]
    fn modplug_1_00a5_keeps_compatible_mix_levels() {
        let data = test_it_header(0x0214, 0x0200, 0, 1, 128, 0);
        let quirks = parse_it(&data).unwrap().quirks;
        assert!(quirks.it_modplug_old);
        assert!(!quirks.it_original_mix);
        assert!(!quirks.it_old_effects);
        assert!(!quirks.it_compatible_gxx);
        assert!(!quirks.it_periods_are_hertz);
        assert!(!quirks.it_extended_filter_range);
    }

    #[test]
    fn old_modplug_it_fingerprint_near_misses_are_rejected() {
        let ompt = u32::from_le_bytes(*b"OMPT");
        let cases = [
            ("0217 reserved", 0x0217, 0x0200, 1, 1, 128, 0),
            ("0214 reserved", 0x0214, 0x0202, 1, 1, 128, 0),
            ("0300 orders", 0x0300, 0x0300, 0, 255, 128, 0),
            ("0300 separation", 0x0300, 0x0300, 0, 256, 127, 0),
            ("0300 pitch wheel depth", 0x0300, 0x0300, 0, 256, 128, 1),
            ("0300 OMPT marker", 0x0300, 0x0300, ompt, 256, 128, 0),
        ];
        for (label, cwtv, cmwt, reserved, ordnum, sep, pwd) in cases {
            let data = test_it_header(cwtv, cmwt, reserved, ordnum, sep, pwd);
            let quirks = parse_it(&data).unwrap().quirks;
            assert!(!quirks.it_modplug_old, "{label}");
            assert!(!quirks.it_original_mix, "{label}");
            assert!(quirks.it_old_effects, "{label}");
            assert!(quirks.it_compatible_gxx, "{label}");
            assert!(quirks.it_periods_are_hertz, "{label}");
            assert!(quirks.it_extended_filter_range, "{label}");
        }
    }

    #[test]
    fn mptm_trailer_detection_and_tempo_mapping() {
        let mut data = vec![0u8; 0x120];
        let marker = 0x110usize;
        data[marker..marker + 3].copy_from_slice(b"228");
        data[0x11c..0x120].copy_from_slice(&(marker as u32).to_le_bytes());
        assert!(is_mptm_file(&data, 0x0891));
        assert!(!is_mptm_file(&data, 0x0888));
        assert!(!is_mptm_file(&data, 0x0214));

        let effect = map_it_effect(b'T', 1);
        assert_eq!(effect.op, fx::SET_TEMPO);
        assert_eq!(effect.param, 1);
    }

    #[test]
    fn xtpm_filter_mode_and_it_sample_auto_vibrato_parse() {
        let mut ins = Instrument::default();
        for (raw, mode) in [
            (0, InstrumentFilterMode::LowPass),
            (1, InstrumentFilterMode::HighPass),
            (0xFF, InstrumentFilterMode::Unchanged),
        ] {
            apply_xtpm_field(&mut ins, b"..MF", &[raw]);
            assert_eq!(ins.filter_mode, mode);
        }

        let mut header = vec![0u8; 80];
        header[0..4].copy_from_slice(b"IMPS");
        header[76] = 13;
        header[77] = 5;
        header[78] = 109;
        header[79] = 2;
        let (sample, _) = parse_sample(&[], &header, 0x0214);
        assert_eq!(sample.auto_vibrato.rate, 13);
        assert_eq!(sample.auto_vibrato.depth, 5);
        assert_eq!(sample.auto_vibrato.sweep, 109);
        assert_eq!(sample.auto_vibrato.waveform, 1);

        let mut instrument = vec![0u8; 554];
        instrument[0..4].copy_from_slice(b"IMPI");
        instrument[27] = 64;
        let parsed = parse_new_instrument(&instrument, &instrument, 0);
        assert_eq!(parsed.pan_swing, 64);
        instrument[27] = 99;
        let parsed = parse_new_instrument(&instrument, &instrument, 0);
        assert_eq!(parsed.pan_swing, 64);
        apply_xtpm_field(&mut ins, b"..SP", &[64]);
        assert_eq!(ins.pan_swing, 64);
        apply_xtpm_field(&mut ins, b"..SP", &[200]);
        assert_eq!(ins.pan_swing, 64);

        let effect = map_it_effect(b'Y', 0x48);
        assert_eq!(effect.op, fx::PANBRELLO);
        assert_eq!(effect.param, 0x48);
    }
}
