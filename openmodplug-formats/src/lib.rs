//! Binary format parsers.
//!
//! Only ProTracker MOD is implemented so far; S3M / XM / IT return
//! [`FormatError::Unsupported`] once detection reaches them.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{string::String, vec, vec::Vec};
use openmodplug_core::{
    Cell, ChannelSetting, LoopMode, Module, ModuleFormat, Note, OrderEntry, Pattern,
    PlaybackQuirks, Sample, SampleData, SampleLoop,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatError {
    /// Fewer bytes than the smallest supported header.
    TooShort,
    /// Recognised container that this crate cannot parse yet.
    Unsupported,
}

/// ProTracker periods for finetune 0, C-1..B-3. Index 12 (428) is the
/// reference note: libopenmpt renders it at the PAL clock / 856 = 8287.14 Hz,
/// which our AST calls note 60 (C-5).
const PERIODS: [u16; 36] = [
    856, 808, 762, 720, 678, 640, 604, 570, 538, 508, 480, 453, 428, 404, 381, 360, 339, 320, 302,
    285, 269, 254, 240, 226, 214, 202, 190, 180, 170, 160, 151, 143, 135, 127, 120, 113,
];

/// `PERIODS[12]` maps to note 60, so the table starts at note 48.
const FIRST_NOTE: u8 = 48;

/// PAL sample rate of a MOD sample at note 60 (7093789.2 / 856).
const MOD_C5_SPEED: u32 = 8287;

struct Layout {
    channels: u16,
    sample_count: usize,
    song_len_offset: usize,
    orders_offset: usize,
    pattern_offset: usize,
}

/// Channel count from a 31-sample MOD's tag word. `FA0x` (Digital Tracker)
/// also shifts the pattern data by four bytes.
fn channels_from_magic(magic: &[u8]) -> Option<(u16, usize)> {
    let m: [u8; 4] = magic.try_into().ok()?;
    let channels = match &m {
        b"M.K." | b"M!K!" | b"PATT" | b"NSMS" | b"LARD" | b"FEST" | b"M&K!" | b"N.T." => 4,
        b"6CHN" => 6,
        b"8CHN" | b"OCTA" | b"OKTA" => 8,
        _ => {
            if m[0] == b'F' && m[1] == b'A' && m[2] == b'0' && (b'4'..=b'8').contains(&m[3]) {
                // Digital Tracker: 4 filler bytes follow the magic.
                return Some(((m[3] - b'0') as u16, 1088));
            }
            if (m[0] == b'F' && m[1] == b'L' && m[2] == b'T')
                || (m[0] == b'E' && m[1] == b'X' && m[2] == b'O')
            {
                // Startrekker: FLTx / EXOx.
                if m[3] == b'4' || m[3] == b'8' {
                    return Some(((m[3] - b'0') as u16, 1084));
                }
            }
            if m[0] == b'C' && m[1] == b'D' && (m[2] == b'6' || m[2] == b'8') && m[3] == b'1' {
                // Octalyser on Atari STe/Falcon.
                return Some(((m[2] - b'0') as u16, 1084));
            }
            if m[2] == b'C'
                && (m[3] == b'H' || m[3] == b'N')
                && m[0].is_ascii_digit()
                && m[1].is_ascii_digit()
            {
                let channels = (m[0] - b'0') as u16 * 10 + (m[1] - b'0') as u16;
                return (1..=64).contains(&channels).then_some((channels, 1084));
            }
            if m[0] == b'T' && m[1] == b'D' && m[2] == b'Z' && m[3].is_ascii_digit() {
                let channels = (m[3] - b'0') as u16;
                // TDZ0 has no channels and cannot describe a playable module.
                return (channels > 0).then_some((channels, 1084));
            }
            return None;
        }
    };
    Some((channels, 1084))
}

fn detect_layout(data: &[u8]) -> Result<Layout, FormatError> {
    if data.starts_with(b"Extended Module: ")
        || data.starts_with(b"IMPM")
        || data.starts_with(b"Ice!")
    {
        return Err(FormatError::Unsupported);
    }
    if data.len() >= 48 && &data[44..48] == b"SCRM" {
        return Err(FormatError::Unsupported);
    }
    if data.len() >= 1084 {
        if &data[1080..1083] == b"TDZ" && data[1083] == b'0' {
            return Err(FormatError::Unsupported);
        }
        if let Some((channels, pattern_offset)) = channels_from_magic(&data[1080..1084]) {
            if channels == 0 {
                return Err(FormatError::Unsupported);
            }
            return Ok(Layout {
                channels,
                sample_count: 31,
                song_len_offset: 950,
                orders_offset: 952,
                pattern_offset,
            });
        }
    }
    // Classic heuristic: no recognised tag means the 15-sample layout
    // (450 bytes of headers instead of 930, no magic word).
    if data.len() >= 600 {
        return Ok(Layout {
            channels: 4,
            sample_count: 15,
            song_len_offset: 470,
            orders_offset: 472,
            pattern_offset: 600,
        });
    }
    Err(FormatError::TooShort)
}

/// Parses a ProTracker MOD (15 or 31 sample headers, M.K./FLT4/6CHN/xxCH/TDZx/...).
pub fn parse_mod(data: &[u8]) -> Result<Module, FormatError> {
    let layout = detect_layout(data)?;

    let title = text(&data[..20]);
    let mut samples = Vec::with_capacity(layout.sample_count);
    let mut sample_bytes = Vec::with_capacity(layout.sample_count);
    let mut has_rep_len0 = false;
    for i in 0..layout.sample_count {
        let header = 20 + i * 30;
        let length = read_u16(data, header + 22)? as usize * 2;
        // MOD finetune: 0..7 = +0..+7/8 semitone, 8..15 = -8..-1/8.
        let finetune = (data[header + 24] & 0x0F) as i8;
        let finetune = if finetune >= 8 {
            finetune - 16
        } else {
            finetune
        };
        let volume = data[header + 25].min(64);
        let loop_start = read_u16(data, header + 26)? as usize * 2;
        let loop_len = read_u16(data, header + 28)? as usize * 2;
        if length > 0 && loop_len == 0 {
            has_rep_len0 = true;
        }
        let loop_info = (loop_len > 2).then(|| SampleLoop {
            start: loop_start as u32,
            end: (loop_start + loop_len) as u32,
            mode: LoopMode::Forward,
        });
        sample_bytes.push(length);
        samples.push(Sample {
            name: text(&data[header..header + 22]),
            default_volume: volume,
            global_volume: 64,
            c5_speed: MOD_C5_SPEED,
            // Our finetune field is in 1/128 semitone.
            finetune: finetune * 16,
            loop_info,
            data: SampleData::Mono8(Vec::new()),
            ..Default::default()
        });
    }

    let song_len = data[layout.song_len_offset].min(128) as usize;
    if song_len == 0 {
        return Err(FormatError::TooShort);
    }
    let order_bytes = &data[layout.orders_offset..layout.orders_offset + 128];
    let pattern_size = 64 * 4 * layout.channels as usize;
    let sample_total: usize = sample_bytes.iter().sum();

    // Patterns must fit between the header and the sample data, and the
    // sample data must be fully present.
    let available = data
        .len()
        .saturating_sub(layout.pattern_offset)
        .saturating_sub(sample_total);
    let max_patterns = available / pattern_size;

    let mut pattern_index = 0u16;
    for &o in &order_bytes[..song_len] {
        if o < 128 {
            pattern_index = pattern_index.max(o as u16 + 1);
        }
    }
    // Everything the header points at must exist. A file that claims no
    // patterns, more patterns, or more sample data than it holds is not a
    // MOD; without these checks a random binary would "parse" through the
    // 15-sample fallback.
    if pattern_index == 0 || pattern_index as usize > max_patterns {
        return Err(FormatError::TooShort);
    }
    let pattern_count = pattern_index as usize;
    let sample_start = layout.pattern_offset + pattern_count * pattern_size;
    if sample_start + sample_total > data.len() {
        return Err(FormatError::TooShort);
    }

    // OpenMPT's MOD heuristics for ProTracker playback quirks.
    let mut only_amiga_notes = true;
    let mut max_panning: u8 = 0;
    let mut swap_detected = false;
    let mut patterns = Vec::with_capacity(pattern_count);
    for p in 0..pattern_count {
        let base = layout.pattern_offset + p * pattern_size;
        let mut cells = Vec::with_capacity(64 * layout.channels as usize);
        let mut last_instrument = vec![0u8; layout.channels as usize];
        let mut swaps_without_note = vec![0u8; layout.channels as usize];
        for row in 0..64 {
            for ch in 0..layout.channels as usize {
                let cell = base + (row * layout.channels as usize + ch) * 4;
                let bytes = &data[cell..cell + 4];
                let period = ((bytes[0] as u16 & 0x0F) << 8) | bytes[1] as u16;
                let sample = (bytes[0] & 0xF0) | (bytes[2] >> 4);
                let effect = bytes[2] & 0x0F;
                let param = bytes[3];
                if period != 0 && !(113..=856).contains(&period) {
                    only_amiga_notes = false;
                }
                if effect == 0x08 {
                    max_panning = max_panning.max(param);
                } else if effect == 0x0E && (param & 0xF0) == 0x80 {
                    max_panning = max_panning.max((param & 0x0F) << 4);
                }
                if period == 0 && sample != 0 {
                    if last_instrument[ch] != 0 && last_instrument[ch] != sample {
                        swaps_without_note[ch] += 1;
                        if swaps_without_note[ch] >= 4 {
                            swap_detected = true;
                        }
                    }
                } else if period != 0 {
                    swaps_without_note[ch] = 0;
                }
                if sample != 0 {
                    last_instrument[ch] = sample;
                }
                cells.push(Cell {
                    note: note_from_period(period),
                    instrument: sample,
                    volume_cmd: Default::default(),
                    effect: openmodplug_core::EffectCommand { op: effect, param },
                });
            }
        }
        patterns.push(Pattern {
            rows: 64,
            channels: layout.channels,
            cells,
        });
    }

    let mut offset = sample_start;
    for (sample, length) in samples.iter_mut().zip(&sample_bytes) {
        let end = offset + length;
        sample.data = SampleData::Mono8(
            // MOD samples are signed 8-bit PCM, like the AST stores.
            data[offset..end].iter().map(|&b| b as i8).collect(),
        );
        offset = end;
    }

    let mut orders = Vec::with_capacity(song_len + 1);
    for &o in &order_bytes[..song_len] {
        if (o as usize) < pattern_count {
            orders.push(OrderEntry::Pattern(o as u16));
        } else {
            orders.push(OrderEntry::Skip);
        }
    }
    orders.push(OrderEntry::End);

    // ProTracker 1/2 mode: M.K./M!K!/PATT modules that stay inside the Amiga
    // note range and have no sample with a zero loop length.
    let pt_magic = matches!(&data[1080..1084], b"M.K." | b"M!K!" | b"PATT");
    let pt_mode = pt_magic && only_amiga_notes && !has_rep_len0;
    // ProTracker's "one-shot loop" behaviour applies in PT mode when 8xx
    // is not used as a sync marker (parameters below 0x30).
    let one_shot_loops = pt_mode && max_panning < 0x30 && data[951] != 0x7F;
    let ignore_panning = pt_mode && max_panning < 0x30;
    let sample_swap = pt_mode || swap_detected;

    let channels = layout.channels;
    let channel_settings = (0..channels)
        .map(|ch| ChannelSetting {
            // Amiga LRRL panning repeats every four channels, at 25% / 75%
            // like OpenMPT (not hard left / right).
            initial_pan: if matches!(ch & 3, 1 | 2) { 192 } else { 64 },
            ..Default::default()
        })
        .collect();

    Ok(Module {
        title,
        format: ModuleFormat::Mod,
        quirks: PlaybackQuirks {
            pt_swap_on_loop: sample_swap,
            mod_one_shot_loops: one_shot_loops,
            mod_pt_mode: pt_mode,
            mod_ignore_panning: ignore_panning,
            ..Default::default()
        },
        channel_settings,
        orders,
        patterns,
        samples,
        ..Default::default()
    })
}

fn note_from_period(period: u16) -> Note {
    if period == 0 {
        return Note::None;
    }
    // Pick the nearest entry of the raw ProTracker period table, like
    // OpenMPT does. The sample finetune is applied during playback, not here.
    let mut best = 0;
    let mut best_delta = u16::MAX;
    for (i, &p) in PERIODS.iter().enumerate() {
        let delta = p.abs_diff(period);
        if delta < best_delta {
            best_delta = delta;
            best = i;
        }
    }
    Note::Pitch(FIRST_NOTE + best as u8)
}

fn read_u16(data: &[u8], at: usize) -> Result<u16, FormatError> {
    let bytes = data.get(at..at + 2).ok_or(FormatError::TooShort)?;
    Ok(u16::from_be_bytes([bytes[0], bytes[1]]))
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes)
        .trim_end_matches('\0')
        .trim()
        .into()
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;

    /// Minimal 4-channel MOD: one looping sample, one note on row 0.
    fn build_mod(period: u16, finetune: u8) -> Vec<u8> {
        let mut mod_ = vec![0u8; 1084];
        mod_[..6].copy_from_slice(b"probe\0");
        let frames = 64u16;
        mod_[42..44].copy_from_slice(&(frames / 2).to_be_bytes());
        mod_[44] = finetune;
        mod_[45] = 64;
        mod_[46..48].copy_from_slice(&0u16.to_be_bytes());
        mod_[48..50].copy_from_slice(&(frames / 2).to_be_bytes());
        mod_[950] = 1;
        mod_[951] = 0x7F;
        mod_[1080..1084].copy_from_slice(b"M.K.");
        mod_.extend_from_slice(&[0u8; 1024]);
        let cell = 1084;
        mod_[cell] = ((period >> 8) & 0x0F) as u8;
        mod_[cell + 1] = period as u8;
        mod_[cell + 2] = 0x10; // sample 1
        mod_.extend((0..64u8).map(|i| (i as i8).wrapping_mul(2) as u8));
        mod_
    }

    #[test]
    fn parses_header_and_note() {
        let module = parse_mod(&build_mod(428, 0)).unwrap();
        assert_eq!(module.title, "probe");
        assert_eq!(module.format, ModuleFormat::Mod);
        assert_eq!(module.patterns.len(), 1);
        assert_eq!(module.patterns[0].channels, 4);
        assert_eq!(module.patterns[0].rows, 64);
        assert_eq!(module.channel_settings.len(), 4);
        assert_eq!(module.channel_settings[0].initial_pan, 64);
        assert_eq!(module.channel_settings[1].initial_pan, 192);
        let cell = module.patterns[0].cell(0, 0).unwrap();
        assert_eq!(cell.note, Note::Pitch(60));
        assert_eq!(cell.instrument, 1);
        assert_eq!(module.samples[0].data.frame_count(), 64);
        assert_eq!(module.orders, vec![OrderEntry::Pattern(0), OrderEntry::End]);
    }

    #[test]
    fn period_table_maps_to_notes() {
        assert_eq!(note_from_period(856), Note::Pitch(48));
        assert_eq!(note_from_period(428), Note::Pitch(60));
        assert_eq!(note_from_period(285), Note::Pitch(67));
        assert_eq!(note_from_period(113), Note::Pitch(83));
        assert_eq!(note_from_period(0), Note::None);
    }

    #[test]
    fn exp2_matches_reference_values() {
        for (x, want) in [
            (0.0, 1.0),
            (1.0, 2.0),
            (-1.0, 0.5),
            (12.0, 4096.0),
            (0.5, core::f64::consts::SQRT_2),
        ] {
            let got = libm::exp2(x);
            assert!((got - want).abs() < 1e-6, "2^{x} = {got}, want {want}");
        }
    }

    #[test]
    fn rejects_short_files() {
        assert!(matches!(parse_mod(&[0u8; 10]), Err(FormatError::TooShort)));
    }

    #[test]
    fn rejects_invalid_mod_input() {
        // Unknown TDZ channel count.
        let mut zero_channel = build_mod(428, 0);
        zero_channel[1080..1084].copy_from_slice(b"TDZ0");
        assert!(matches!(
            parse_mod(&zero_channel),
            Err(FormatError::Unsupported)
        ));

        // Empty order list.
        let mut empty_orders = build_mod(428, 0);
        empty_orders[950] = 0;
        assert!(matches!(
            parse_mod(&empty_orders),
            Err(FormatError::TooShort)
        ));

        // Order list points at a pattern that is not in the file.
        let mut missing_pattern = build_mod(428, 0);
        missing_pattern[952] = 1;
        assert!(matches!(
            parse_mod(&missing_pattern),
            Err(FormatError::TooShort)
        ));

        // Sample data is shorter than the header says.
        let mut truncated = build_mod(428, 0);
        truncated.pop();
        assert!(matches!(parse_mod(&truncated), Err(FormatError::TooShort)));
    }
}
