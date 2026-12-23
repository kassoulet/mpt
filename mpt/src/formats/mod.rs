//! Binary format parsers.
//!
//! ProTracker MOD (and its many variants), Scream Tracker 3 S3M,
//! FastTracker 2 XM, Impulse Tracker IT and OpenMPT MPTM. Each parser turns
//! a byte slice into a [`Module`]; [`parse_module`] detects the format.
//!
//! The parsers are meant for untrusted input: they return an error instead
//! of panicking on malformed data, and a header cannot make them allocate
//! much more memory than the file could fill.

use crate::module::{
    Cell, ChannelSetting, LoopMode, Module, ModuleFormat, Note, OrderEntry, Pattern,
    PlaybackQuirks, Sample, SampleData, SampleLoop, VolumeCommand,
};
use alloc::{string::String, vec, vec::Vec};

mod it;
mod s3m;

pub use it::parse_it;
pub use s3m::parse_s3m;

/// Why a module could not be parsed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum FormatError {
    /// The data ends before a header, pattern or sample it declares.
    TooShort,
    /// The data is not a supported module, or its header is invalid.
    Unsupported,
}

impl core::fmt::Display for FormatError {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        f.write_str(match self {
            FormatError::TooShort => "module data is truncated",
            FormatError::Unsupported => "unsupported or invalid module format",
        })
    }
}

impl core::error::Error for FormatError {}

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

/// Parses a module, choosing the parser from the file signature.
///
/// Data starting with `Extended Module: ` goes to [`parse_xm`], data starting
/// with `IMPM` (IT and MPTM) to [`parse_it`], data with `SCRM` at offset 44 to
/// [`parse_s3m`], and anything else to [`parse_mod`].
///
/// # Errors
///
/// Returns a [`FormatError`] if the selected parser rejects the data as
/// truncated, malformed or unsupported.
pub fn parse_module(data: &[u8]) -> Result<Module, FormatError> {
    if data.starts_with(b"Extended Module: ") {
        parse_xm(data)
    } else if data.starts_with(b"IMPM") {
        parse_it(data)
    } else if data.len() >= 48 && &data[44..48] == b"SCRM" {
        parse_s3m(data)
    } else {
        parse_mod(data)
    }
}

fn patterns_have_vblank_fingerprint(patterns: &[Pattern]) -> bool {
    let mut has_tempo_commands = false;
    let mut definitely_cia = false;
    for pattern in patterns {
        for row in 0..pattern.rows as usize {
            let mut has_speed = false;
            let mut has_tempo = false;
            for ch in 0..pattern.channels as usize {
                let cell = pattern
                    .cell(row as u16, ch as u16)
                    .copied()
                    .unwrap_or_default();
                if cell.effect.op != 0x0F {
                    continue;
                }
                let p = cell.effect.param;
                if p == 0 {
                    continue;
                }
                if p < 0x20 {
                    has_speed = true;
                } else {
                    has_tempo = true;
                    if p < 100 {
                        has_tempo_commands = true;
                    }
                }
            }
            if has_speed && has_tempo {
                definitely_cia = true;
            }
        }
    }
    has_tempo_commands && !definitely_cia
}

fn simulate_mod_length(orders: &[OrderEntry], patterns: &[Pattern], vblank: bool) -> f64 {
    let mut order = 0usize;
    let mut row = 0usize;
    let mut speed = 6u32;
    let mut tempo = 125u32;
    let mut total = 0.0f64;
    let mut steps = 0u32;
    while order < orders.len() && steps < 1_000_000 {
        let pattern_index = match orders[order] {
            OrderEntry::Pattern(p) => p as usize,
            OrderEntry::Skip => {
                order += 1;
                row = 0;
                continue;
            }
            OrderEntry::End => break,
        };
        let Some(pattern) = patterns.get(pattern_index) else {
            order += 1;
            row = 0;
            continue;
        };
        if row >= pattern.rows as usize {
            order += 1;
            row = 0;
            continue;
        }
        let mut jump = None;
        let mut brk = None;
        let mut pattern_delay = 0u32;
        for ch in 0..pattern.channels as usize {
            let cell = pattern
                .cell(row as u16, ch as u16)
                .copied()
                .unwrap_or_default();
            match cell.effect.op {
                0x0F => {
                    let p = cell.effect.param;
                    if p != 0 {
                        if p < 0x20 || vblank {
                            speed = p as u32;
                        } else {
                            tempo = (p as u32).max(32);
                        }
                    }
                }
                0x0B => jump = Some(cell.effect.param as usize),
                0x0D => {
                    let p = cell.effect.param;
                    brk = Some(((p >> 4) * 10 + (p & 0x0F)) as usize);
                }
                0x0E if cell.effect.param >> 4 == 0x0E => {
                    pattern_delay = (cell.effect.param & 0x0F) as u32;
                }
                _ => {}
            }
        }
        total += speed as f64 * (1 + pattern_delay) as f64 * 2.5 / tempo as f64;
        steps += 1;
        if let Some(target) = jump {
            order = target;
            row = brk.unwrap_or(0);
        } else if let Some(target) = brk {
            order += 1;
            row = target;
        } else {
            row += 1;
        }
    }
    total
}

fn mod_vblank_shortens_song(orders: &[OrderEntry], patterns: &[Pattern]) -> bool {
    let cia = simulate_mod_length(orders, patterns, false);
    if cia < 480.0 {
        return false;
    }
    simulate_mod_length(orders, patterns, true) < cia
}

/// Parses a ProTracker MOD (15 or 31 sample headers, M.K./FLT4/6CHN/xxCH/TDZx/...).
///
/// Data without a recognised channel tag at offset 1080 is read as a
/// 15-sample Soundtracker module.
///
/// # Errors
///
/// Returns [`FormatError::Unsupported`] for data that carries another
/// format's signature (XM, IT, S3M, `Ice!`) or declares no channels, and
/// [`FormatError::TooShort`] when the data ends before the headers, patterns
/// or samples it declares.
pub fn parse_mod(data: &[u8]) -> Result<Module, FormatError> {
    let layout = detect_layout(data)?;

    let title = text(&data[..20]);
    let magic: Option<[u8; 4]> = if layout.sample_count == 31 {
        data.get(1080..1084).and_then(|bytes| bytes.try_into().ok())
    } else {
        None
    };
    // His Master's Noise Tracker stores the finetune sign inverted.
    let is_hmnt = matches!(magic, Some(m) if matches!(&m, b"M&K!" | b"FEST"));
    let is_4chn = layout.channels == 4;
    let mut samples = Vec::with_capacity(layout.sample_count);
    let mut sample_bytes = Vec::with_capacity(layout.sample_count);
    let mut has_rep_len0 = false;
    for i in 0..layout.sample_count {
        let header = 20 + i * 30;
        let length_words = read_u16(data, header + 22)?;
        let mut length = length_words as usize * 2;
        // OpenMPT drops two-byte samples entirely.
        if length == 2 {
            length = 0;
        }
        let raw_finetune = data[header + 24];
        // Our finetune field is in 1/128 semitone.
        let finetune: i8 = if is_hmnt {
            (raw_finetune.wrapping_shl(3) as i8).wrapping_neg()
        } else {
            let nibble = (raw_finetune & 0x0F) as i8;
            let signed = if nibble >= 8 { nibble - 16 } else { nibble };
            signed * 16
        };
        let raw_volume = data[header + 25];
        let volume = raw_volume.min(64);
        let raw_loop_start = read_u16(data, header + 26)?;
        let loop_len_words = read_u16(data, header + 28)?;
        if length_words > 0 && loop_len_words == 0 {
            has_rep_len0 = true;
        }
        let mut loop_start = raw_loop_start as usize * 2;
        let loop_len = loop_len_words as usize * 2;
        // OpenMPT repairs SoundTracker loops that stored a byte offset in
        // the word-sized loop-start field.
        if loop_len > 2 && loop_start + loop_len > length && loop_start / 2 + loop_len <= length {
            loop_start /= 2;
        }
        let loop_info = if length > 0 {
            let mut start = loop_start;
            let mut end = loop_start + loop_len;
            if start >= length {
                start = length - 1;
            }
            if start > end || end < 4 || end - start < 4 {
                start = 0;
                end = 0;
            }
            // Ignore tiny loops at the very start of 4-channel samples.
            if end <= 8 && start == 0 && length > end && is_4chn {
                end = 0;
            }
            (end > start).then_some(SampleLoop {
                start: start as u32,
                end: end as u32,
                mode: LoopMode::Forward,
            })
        } else {
            None
        };
        sample_bytes.push(length);
        samples.push(Sample {
            name: text(&data[header..header + 22]),
            default_volume: volume,
            global_volume: 64,
            c5_speed: MOD_C5_SPEED,
            finetune,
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
                    effect: crate::module::EffectCommand { op: effect, param },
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
    let vblank_timing = magic == Some(*b"M.K.")
        && patterns_have_vblank_fingerprint(&patterns)
        && mod_vblank_shortens_song(&orders, &patterns);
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
            mod_vblank_timing: vblank_timing,
            ..Default::default()
        },
        channel_settings,
        orders,
        patterns,
        samples,
        ..Default::default()
    })
}

const XM_SAMPLE_LOOP: u8 = 0x01;
const XM_SAMPLE_BIDI_LOOP: u8 = 0x02;
const XM_SAMPLE_16BIT: u8 = 0x10;
const XM_SAMPLE_STEREO: u8 = 0x20;

const XM_MAX_PATTERN_ROWS: u16 = 1024;

struct XmSampleHeader {
    length: u32,
    loop_start: u32,
    loop_length: u32,
    volume: u8,
    finetune: i8,
    flags: u8,
    pan: u8,
    relative_note: i8,
    reserved: u8,
    name: String,
}

pub(crate) fn read_u32_le(data: &[u8], at: usize) -> u32 {
    let mut bytes = [0u8; 4];
    if let Some(src) = data.get(at..at + 4) {
        bytes.copy_from_slice(src);
    } else if at < data.len() {
        let n = (data.len() - at).min(4);
        bytes[..n].copy_from_slice(&data[at..at + n]);
    }
    u32::from_le_bytes(bytes)
}

pub(crate) fn read_u16_le(data: &[u8], at: usize) -> u16 {
    let mut bytes = [0u8; 2];
    if let Some(src) = data.get(at..at + 2) {
        bytes.copy_from_slice(src);
    } else if at < data.len() {
        bytes[0] = data[at];
    }
    u16::from_le_bytes(bytes)
}

pub(crate) fn zero_padded(data: &[u8], at: usize, len: usize) -> Vec<u8> {
    let mut out = vec![0u8; len];
    if at < data.len() {
        let n = (data.len() - at).min(len);
        out[..n].copy_from_slice(&data[at..at + n]);
    }
    out
}

/// Truncated samples up to this many frames keep their declared length and
/// are padded with silence, as libopenmpt does.
pub(crate) const LARGE_SAMPLE_THRESHOLD: usize = 0x40000;
/// Hard ceiling on the frames of one sample.
pub(crate) const MAX_SAMPLE_FRAMES: usize = 0x1000_0000;
/// Hard ceiling on the cells of all patterns in one module (128 MiB).
pub(crate) const MAX_PATTERN_CELLS: usize = 1 << 24;

/// Limits a sample's declared frame count so that a header cannot make the
/// parser allocate far more memory than the file could fill.
///
/// `max_frames_from_data` is the most frames the bytes left in the file can
/// decode to. Short truncations keep their declared length; longer samples
/// are cut to what the data can hold.
pub(crate) fn bounded_sample_frames(declared: usize, max_frames_from_data: usize) -> usize {
    let frames = declared.min(MAX_SAMPLE_FRAMES);
    if frames > LARGE_SAMPLE_THRESHOLD {
        frames.min(max_frames_from_data.max(LARGE_SAMPLE_THRESHOLD))
    } else {
        frames
    }
}

/// Running total of pattern cells, so that many large patterns declared by
/// small headers cannot exhaust memory.
pub(crate) struct CellBudget(usize);

impl CellBudget {
    pub(crate) fn new() -> Self {
        Self(MAX_PATTERN_CELLS)
    }

    /// Reserves `rows * channels` cells, or fails if the module would exceed
    /// [`MAX_PATTERN_CELLS`].
    pub(crate) fn take(&mut self, rows: usize, channels: usize) -> Result<(), FormatError> {
        let cells = rows.saturating_mul(channels);
        self.0 = self.0.checked_sub(cells).ok_or(FormatError::Unsupported)?;
        Ok(())
    }
}

pub(crate) fn copy_as_slice(data: &[u8], at: usize, len: usize) -> Vec<u8> {
    if at >= data.len() || len == 0 {
        return Vec::new();
    }
    data[at..(at + len).min(data.len())].to_vec()
}

fn xm_envelope(
    env: &[u8],
    env_base: usize,
    points: u8,
    flags: u8,
    sustain: u8,
    loop_start: u8,
    loop_end: u8,
) -> crate::module::Envelope {
    let count = (points as usize).min(12);
    let mut nodes = Vec::with_capacity(count);
    let mut last_tick: u16 = 0;
    for i in 0..count {
        let mut tick = read_u16_le(env, env_base + i * 4);
        let value = read_u16_le(env, env_base + i * 4 + 2) as i16;
        if i > 0 && tick < last_tick && (tick & 0xFF00) == 0 {
            tick |= last_tick & 0xFF00;
            if tick < last_tick {
                tick = tick.wrapping_add(0x100);
            }
        }
        last_tick = tick;
        nodes.push(crate::module::EnvelopeNode { tick, value });
    }
    let enabled = (flags & 1) != 0 && !nodes.is_empty();
    let sustain_range = if sustain < 12 && (flags & 2) != 0 {
        Some((sustain, sustain))
    } else {
        None
    };
    let loop_range = if loop_end < 12 && loop_end >= loop_start && (flags & 4) != 0 {
        Some((loop_start, loop_end))
    } else {
        None
    };
    crate::module::Envelope {
        enabled,
        carry: false,
        is_filter: false,
        nodes,
        loop_range,
        sustain_range,
    }
}

/// Decodes one XM delta-PCM sample. Missing source bytes leave silent frames.
fn xm_decode_sample(
    header: &XmSampleHeader,
    source: &[u8],
) -> (crate::module::SampleData, Option<crate::module::SampleLoop>) {
    let bit16 = header.flags & XM_SAMPLE_16BIT != 0;
    let stereo = header.flags & XM_SAMPLE_STEREO != 0;
    let elem_bytes = if bit16 { 2usize } else { 1usize };
    let frame_bytes = elem_bytes * if stereo { 2 } else { 1 };
    let declared_frames = header.length as usize / frame_bytes;
    let frames = bounded_sample_frames(declared_frames, source.len() / frame_bytes);

    let data = match (bit16, stereo) {
        (false, false) => {
            let mut out = vec![0i8; frames];
            let mut acc = 0u8;
            for (i, slot) in out.iter_mut().enumerate() {
                if let Some(&b) = source.get(i) {
                    acc = acc.wrapping_add(b);
                    *slot = acc as i8;
                }
            }
            crate::module::SampleData::Mono8(out)
        }
        (true, false) => {
            let mut out = vec![0i16; frames];
            let mut acc = 0u16;
            for (i, slot) in out.iter_mut().enumerate() {
                let at = i * 2;
                if at + 1 < source.len() {
                    let delta = u16::from_le_bytes([source[at], source[at + 1]]);
                    acc = acc.wrapping_add(delta);
                    *slot = acc as i16;
                }
            }
            crate::module::SampleData::Mono16(out)
        }
        (false, true) => {
            let mut out = vec![[0i8; 2]; frames];
            let mut left = 0u8;
            let mut right = 0u8;
            for (i, slot) in out.iter_mut().enumerate() {
                if let Some(&b) = source.get(i) {
                    left = left.wrapping_add(b);
                    slot[0] = left as i8;
                }
                if let Some(&b) = source.get(declared_frames + i) {
                    right = right.wrapping_add(b);
                    slot[1] = right as i8;
                }
            }
            crate::module::SampleData::Stereo8(out)
        }
        (true, true) => {
            let mut out = vec![[0i16; 2]; frames];
            let mut left = 0u16;
            let mut right = 0u16;
            let left_bytes = declared_frames * 2;
            for (i, slot) in out.iter_mut().enumerate() {
                let at = i * 2;
                if at + 1 < source.len() {
                    let delta = u16::from_le_bytes([source[at], source[at + 1]]);
                    left = left.wrapping_add(delta);
                    slot[0] = left as i16;
                }
                let right_at = left_bytes + at;
                if right_at + 1 < source.len() {
                    let delta = u16::from_le_bytes([source[right_at], source[right_at + 1]]);
                    right = right.wrapping_add(delta);
                    slot[1] = right as i16;
                }
            }
            crate::module::SampleData::Stereo16(out)
        }
    };

    let loop_info = if header.flags & (XM_SAMPLE_LOOP | XM_SAMPLE_BIDI_LOOP) != 0 {
        let start = header.loop_start as usize / frame_bytes;
        let end = (header.loop_start.saturating_add(header.loop_length)) as usize / frame_bytes;
        if end > start {
            Some(crate::module::SampleLoop {
                start: start as u32,
                end: end as u32,
                mode: if header.flags & XM_SAMPLE_BIDI_LOOP != 0 {
                    LoopMode::PingPong
                } else {
                    LoopMode::Forward
                },
            })
        } else {
            None
        }
    } else {
        None
    };

    (data, loop_info)
}

/// Parses a FastTracker 2 XM module (version 1.04 or later).
///
/// # Errors
///
/// Returns [`FormatError::Unsupported`] for older XM versions or an invalid
/// header (such as 0 or more than 127 channels), and
/// [`FormatError::TooShort`] when the data is truncated.
pub fn parse_xm(data: &[u8]) -> Result<Module, FormatError> {
    if !data.starts_with(b"Extended Module: ") || data.len() < 80 {
        return Err(FormatError::TooShort);
    }
    let header_size = read_u32_le(data, 60);
    let version = read_u16_le(data, 58);
    let orders_count = read_u16_le(data, 64) as usize;
    let channels = read_u16_le(data, 68);
    let pattern_count = read_u16_le(data, 70) as usize;
    let instruments_count = read_u16_le(data, 72) as usize;
    let flags = read_u16_le(data, 74);
    let speed_header = read_u16_le(data, 76);
    let tempo_header = read_u16_le(data, 78);

    if channels == 0 || channels > 127 {
        return Err(FormatError::Unsupported);
    }
    if orders_count > 256 {
        return Err(FormatError::Unsupported);
    }
    if data.len() < 80 + orders_count + 4 * (pattern_count + instruments_count) {
        return Err(FormatError::TooShort);
    }
    if version < 0x0104 {
        return Err(FormatError::Unsupported);
    }

    let title = text(&data[17..37]);
    let tracker = &data[38..58];
    let linear_slides = (flags & 0x0001) != 0;

    let mut orders = Vec::with_capacity(orders_count + 1);
    for i in 0..orders_count.min(256) {
        let o = data[80 + i] as u16;
        if (o as usize) < pattern_count {
            orders.push(OrderEntry::Pattern(o));
        } else {
            orders.push(OrderEntry::Skip);
        }
    }
    if orders.is_empty() {
        // FT2 clones / OpenMPT allow empty order lists; other files fall back
        // to pattern 0 like libopenmpt does.
        let empty_allowed = data[17..37].contains(&0)
            || tracker.starts_with(b"OpenMPT ")
            || tracker.starts_with(b"MilkyTracker ")
            || tracker.starts_with(b"Skale Tracker")
            || tracker.starts_with(b"Sk@le Tracker");
        if !empty_allowed {
            orders.push(OrderEntry::Pattern(0));
        }
    }
    orders.push(OrderEntry::End);

    let mut pos = 60usize.saturating_add(header_size as usize);
    let mut sample_reserved = 0u8;
    let mut any_bidi_loop_flags = false;
    let mut budget = CellBudget::new();
    let mut patterns = Vec::with_capacity(pattern_count);
    for _ in 0..pattern_count {
        if pos >= data.len() {
            budget.take(64, channels as usize)?;
            patterns.push(Pattern::new(64, channels));
            continue;
        }
        let pattern_header_size = read_u32_le(data, pos) as usize;
        let (rows_raw, packed_size) = if version == 0x0102 {
            let rows = data.get(pos + 5).copied().unwrap_or(0) as u16 + 1;
            (rows, read_u16_le(data, pos + 6))
        } else {
            (read_u16_le(data, pos + 5), read_u16_le(data, pos + 7))
        };
        let rows = if rows_raw == 0 {
            64
        } else {
            rows_raw.min(XM_MAX_PATTERN_ROWS)
        };
        let data_start = pos.saturating_add(pattern_header_size);
        let packed = copy_as_slice(data, data_start, packed_size as usize);
        pos = data_start.saturating_add(packed_size as usize);

        budget.take(rows as usize, channels as usize)?;
        let mut pattern = Pattern::new(rows, channels);
        let mut q = 0usize;
        let read_byte = |q: &mut usize| -> u8 {
            let b = packed.get(*q).copied().unwrap_or(0);
            *q = q.saturating_add(1);
            b
        };
        for cell in &mut pattern.cells {
            let info = read_byte(&mut q);
            let mut note = 0u8;
            let mut instr = 0u8;
            let mut vol = 0u8;
            let mut cmd = 0u8;
            let mut param = 0u8;
            if info & 0x80 != 0 {
                if info & 0x01 != 0 {
                    note = read_byte(&mut q);
                }
                if info & 0x02 != 0 {
                    instr = read_byte(&mut q);
                }
                if info & 0x04 != 0 {
                    vol = read_byte(&mut q);
                }
                if info & 0x08 != 0 {
                    cmd = read_byte(&mut q);
                }
                if info & 0x10 != 0 {
                    param = read_byte(&mut q);
                }
            } else {
                note = info;
                instr = read_byte(&mut q);
                vol = read_byte(&mut q);
                cmd = read_byte(&mut q);
                param = read_byte(&mut q);
            }

            let ast_note = match note {
                0 => Note::None,
                1..=96 => Note::Pitch(note + 11),
                97 => Note::KeyOff,
                _ => Note::None,
            };
            if instr == 0xFF {
                instr = 0;
            }
            let volume_cmd = if (0x10..=0x50).contains(&vol) {
                VolumeCommand {
                    op: crate::module::volume::SET_VOLUME,
                    param: vol - 0x10,
                }
            } else if vol >= 0x60 {
                let local = vol & 0x0F;
                let op = match vol >> 4 {
                    0x6 => crate::module::volume::VOLUME_SLIDE_DOWN,
                    0x7 => crate::module::volume::VOLUME_SLIDE_UP,
                    0x8 => crate::module::volume::FINE_VOLUME_SLIDE_DOWN,
                    0x9 => crate::module::volume::FINE_VOLUME_SLIDE_UP,
                    0xA => crate::module::volume::VIBRATO_SPEED,
                    0xB => crate::module::volume::VIBRATO_DEPTH,
                    0xC => crate::module::volume::SET_PAN,
                    0xD => crate::module::volume::PAN_SLIDE_LEFT,
                    0xE => crate::module::volume::PAN_SLIDE_RIGHT,
                    _ => crate::module::volume::TONE_PORTA,
                };
                VolumeCommand {
                    op,
                    param: if op == crate::module::volume::SET_PAN {
                        local * 4
                    } else {
                        local
                    },
                }
            } else {
                VolumeCommand::default()
            };
            *cell = Cell {
                note: ast_note,
                instrument: instr,
                volume_cmd,
                effect: crate::module::EffectCommand { op: cmd, param },
            };
        }
        patterns.push(pattern);
    }

    let title_has_nul = data[17..37].contains(&0);
    let initial_made_ft2_generic = tracker == b"FastTracker v2.00   "
        && header_size == 276
        && (version < 0x0104 || !title_has_nul)
        || tracker == b"Fasttracker II clone";
    let initial_made_new_modplug =
        tracker == b"FastTracker v2.00   " && header_size == 276 && version >= 0x0104;
    let mut made_ft2_tracking = initial_made_ft2_generic;
    let mut made_new_modplug_tracking = initial_made_new_modplug;
    let mut ft2_invalidated_empty = false;
    let mut ft2_invalidated_type = false;
    let mut first_instr_type: Option<u8> = None;
    let mut instruments = Vec::with_capacity(instruments_count.min(255));
    let mut samples: Vec<Sample> = Vec::new();
    for _ in 0..instruments_count.min(255) {
        let raw_header_size = if pos + 4 <= data.len() {
            read_u32_le(data, pos)
        } else {
            0
        };
        let header_size = if raw_header_size == 0 {
            263
        } else {
            raw_header_size as usize
        };
        let mut header_full = vec![0u8; 263];
        let copy_len = header_size.min(263).min(data.len().saturating_sub(pos));
        if copy_len > 0 {
            header_full[..copy_len].copy_from_slice(&data[pos..pos + copy_len]);
        }
        pos = pos.saturating_add(header_size.max(4));

        let name = text(&header_full[4..26]);
        let num_samples = (read_u16_le(&header_full, 27) as usize).min(32);
        if num_samples == 0 {
            if raw_header_size == 263
                && read_u32_le(&header_full, 29) == 0
                && made_new_modplug_tracking
            {
                // Empty ModPlug instrument confirms an MPT save.
            } else if made_ft2_tracking && raw_header_size != 33 {
                // OpenMPT clears all tracker flags for a non-FT2 empty instrument.
                made_ft2_tracking = false;
                made_new_modplug_tracking = false;
                ft2_invalidated_empty = true;
            }
        }
        let instr_type = header_full[26];
        if let Some(first) = first_instr_type {
            if instr_type != first && made_ft2_tracking {
                // Inconsistent instrument type bytes: an FT2 clone, not FT2.
                made_ft2_tracking = false;
                ft2_invalidated_type = true;
            }
        } else {
            first_instr_type = Some(instr_type);
        }

        let mut sample_headers = Vec::with_capacity(num_samples);
        for _ in 0..num_samples {
            let sh = zero_padded(data, pos, 40);
            pos = pos.saturating_add(40);
            sample_headers.push(XmSampleHeader {
                length: read_u32_le(&sh, 0),
                loop_start: read_u32_le(&sh, 4),
                loop_length: read_u32_le(&sh, 8),
                volume: sh[12],
                finetune: sh[13] as i8,
                flags: sh[14],
                pan: sh[15],
                relative_note: sh[16] as i8,
                reserved: sh[17],
                name: text(&sh[18..40]),
            });
        }

        let base_sample = samples.len() as u16;
        for sh in &sample_headers {
            sample_reserved |= sh.reserved;
            if sh.flags & 3 == 3 {
                any_bidi_loop_flags = true;
            }
            let source = copy_as_slice(data, pos, sh.length as usize);
            pos = pos.saturating_add(sh.length as usize);
            let (sample_data, loop_info) = xm_decode_sample(sh, &source);
            samples.push(Sample {
                name: sh.name.clone(),
                default_volume: sh.volume.min(64),
                global_volume: 64,
                default_pan: Some(sh.pan),
                c5_speed: 8363,
                relative_note: sh.relative_note,
                finetune: sh.finetune,
                loop_info,
                sustain_loop: None,
                data: sample_data,
                ..Default::default()
            });
        }

        let mut instrument = crate::module::Instrument {
            name,
            fadeout: read_u16_le(&header_full, 239),
            global_volume: 128,
            default_pan: None,
            ..Default::default()
        };
        for i in 0..96usize {
            let ast_note = (i + 12) as u8;
            let local = header_full[33 + i] as usize;
            let global = if local < num_samples {
                base_sample + local as u16 + 1
            } else {
                0
            };
            instrument.note_sample_map[ast_note as usize] = (ast_note, global);
        }
        instrument.volume_envelope = xm_envelope(
            &header_full,
            33 + 96,
            header_full[225],
            header_full[233],
            header_full[227],
            header_full[228],
            header_full[229],
        );
        instrument.panning_envelope = xm_envelope(
            &header_full,
            33 + 96 + 48,
            header_full[226],
            header_full[234],
            header_full[230],
            header_full[231],
            header_full[232],
        );
        instrument.auto_vibrato = crate::module::AutoVibrato {
            waveform: header_full[235],
            sweep: header_full[236],
            depth: header_full[237],
            rate: header_full[238],
        };
        instruments.push(instrument);
    }

    let channel_settings = (0..channels)
        .map(|_| ChannelSetting {
            initial_pan: 128,
            initial_volume: 64,
            ..Default::default()
        })
        .collect();

    // OpenMPT stores its extended song properties in an "STPM" chunk
    // after the sample data. It can override the mix level (PMM.) and
    // playback compatibility flags (MSF.).
    let mut has_stpm = false;
    let mut stpm_mix: Option<u8> = None;
    let mut stpm_msf: Option<&[u8]> = None;
    let mut stpm_version: Option<u32> = None;
    if let Some(rel) = data[pos.min(data.len())..]
        .windows(4)
        .position(|w| w == b"STPM")
    {
        has_stpm = true;
        let mut q = pos + rel + 4;
        while q + 6 <= data.len() {
            let code = &data[q..q + 4];
            let sz = read_u16_le(data, q + 4) as usize;
            q += 6;
            if q + sz > data.len() {
                break;
            }
            if code == b".MMP" && sz >= 1 {
                stpm_mix = Some(data[q]);
            } else if code == b".FSM" {
                stpm_msf = Some(&data[q..q + sz]);
            } else if code == b"VWSL" && sz >= 4 {
                let v = read_u32_le(data, q);
                if v != 0 {
                    stpm_version = Some(v);
                }
            }
            q += sz;
        }
    }

    let mut made_ft2_generic = false;
    let mut made_new_modplug = false;
    let mut made_openmpt = false;
    let mut made_milky = false;
    let mut made_confirmed = false;
    let mut made_modplug_1_09 = false;
    let mut made_skale = false;
    let mut tracker_version: u32 = 0;
    if tracker == b"FastTracker v2.00   " && header_size == 276 {
        if version < 0x0104 {
            made_ft2_generic = true;
            made_confirmed = true;
        } else if title_has_nul {
            made_new_modplug = true;
        } else {
            made_ft2_generic = true;
            made_new_modplug = true;
        }
        made_confirmed = made_confirmed || (version < 0x0104);
    } else if tracker == b"Fasttracker II clone" {
        made_ft2_generic = true;
        made_confirmed = true;
    } else if tracker.starts_with(b"OpenMPT ") {
        // Version components are parsed as hex values, like OpenMPT does.
        let mut raw: u32 = 0;
        for (i, part) in tracker[8..20].split(|&b| b == b'.').take(4).enumerate() {
            let mut v: u32 = 0;
            for &c in part {
                let d = match c {
                    b'0'..=b'9' => c - b'0',
                    b'a'..=b'z' => c - b'a' + 10,
                    b'A'..=b'Z' => c - b'A' + 10,
                    _ => break,
                };
                v = (v << 4) | d as u32;
            }
            raw |= (v & 0xFF) << ((3 - i) * 8);
        }
        tracker_version = raw;
        made_openmpt = true;
        made_confirmed = true;
    } else if tracker.starts_with(b"MilkyTracker ") {
        made_milky = true;
        made_confirmed = true;
    } else if tracker.starts_with(b"Skale Tracker") || tracker.starts_with(b"Sk@le Tracker") {
        made_skale = true;
        made_confirmed = true;
    } else {
        made_confirmed = true;
    }
    if ft2_invalidated_empty {
        made_ft2_generic = false;
        made_new_modplug = false;
        made_confirmed = false;
    } else if ft2_invalidated_type {
        made_ft2_generic = false;
    }
    if made_new_modplug && sample_reserved == 0 && title_has_nul {
        made_confirmed = true;
    }
    if made_new_modplug && any_bidi_loop_flags {
        made_modplug_1_09 = true;
    }
    // Song comments and similar trailing chunks also confirm a ModPlug save.
    let tail = &data[pos.min(data.len())..];
    if tail.starts_with(b"text")
        || tail.starts_with(b"MIDI")
        || tail.starts_with(b"PNAM")
        || tail.starts_with(b"CNAM")
    {
        made_confirmed = true;
    }
    if made_confirmed && made_new_modplug {
        // ModPlug 1.09/1.16 version marks land in lastSaved, which selects
        // the legacy Original mix level below.
        if made_modplug_1_09 {
            tracker_version = 0x01090000;
        } else if tracker_version == 0 {
            tracker_version = 0x01160000;
        }
    }

    let mut mix_ft2 = false;
    if made_ft2_generic {
        mix_ft2 = true;
    }
    if made_milky && &tracker[12..20] != b"        " {
        mix_ft2 = true;
    }
    if made_openmpt {
        mix_ft2 = tracker_version >= 0x01220719;
    }
    let mut mix_original = false;
    if tracker_version != 0 && !made_openmpt && made_new_modplug {
        mix_original = true;
        mix_ft2 = false;
    }
    let xm_toneporta_additive = mix_original;
    let mut mix_compatible = (ft2_invalidated_empty || ft2_invalidated_type)
        && tracker_version == 0
        && !made_openmpt
        && !made_milky;
    if let Some(m) = stpm_mix {
        mix_ft2 = m == 5;
        mix_original = m == 0;
        mix_compatible = false;
    }

    let mut xm_ft2_ramping = (made_ft2_generic || mix_compatible) && !has_stpm;
    let mut xm_ft2_reload_settings = (made_ft2_generic || mix_compatible) && !has_stpm;
    let mut xm_finetune_precision = !(made_modplug_1_09 || (made_new_modplug && made_confirmed));
    if made_openmpt && !has_stpm {
        xm_finetune_precision = tracker_version >= 0x01220719;
    }
    if has_stpm {
        xm_finetune_precision = false;
        if let Some(msf) = stpm_msf {
            let bit = |idx: usize| -> bool {
                msf.get(idx / 8)
                    .map(|b| (b >> (idx % 8)) & 1 != 0)
                    .unwrap_or(false)
            };
            // kFT2VolumeRamping = 4, kFT2ReloadSampleSettings = 65.
            xm_ft2_ramping = bit(4);
            xm_ft2_reload_settings = bit(65);
            // OpenMPT upgrades pre-1.26 XM files in compatible mode based on
            // their saved-with version. kFT2FinetunePrecision was added in
            // 1.22.07.19; newer files store the flag explicitly (bit 76).
            let saved = stpm_version.unwrap_or(tracker_version);
            if saved >= 0x01260000 {
                xm_finetune_precision = bit(76);
            } else if bit(0) {
                xm_finetune_precision = saved >= 0x01220719;
            }
        }
    }
    let mut ft2_pattern_loop_bug = true;
    let mut ft2_arpeggio_lut_wrap = true;
    if mix_original {
        // Original mix also clears all playback compatibility flags.
        mix_compatible = false;
        xm_ft2_ramping = false;
        xm_ft2_reload_settings = false;
        ft2_pattern_loop_bug = false;
        ft2_arpeggio_lut_wrap = false;
    }
    if made_skale {
        ft2_arpeggio_lut_wrap = false;
    }
    if has_stpm {
        // LoadExtendedSongProperties resets all playback flags, then an
        // MSF. chunk restores the saved bits.
        ft2_pattern_loop_bug = false;
        ft2_arpeggio_lut_wrap = false;
        if let Some(msf) = stpm_msf {
            let bit = |idx: usize| -> bool {
                msf.get(idx / 8)
                    .map(|b| (b >> (idx % 8)) & 1 != 0)
                    .unwrap_or(false)
            };
            // kFT2Arpeggio = 51, kFT2PatternLoopWithJumps = 68.
            ft2_arpeggio_lut_wrap = bit(51);
            ft2_pattern_loop_bug = bit(68);
        }
    }
    let saved_version = if has_stpm {
        stpm_version.unwrap_or(tracker_version)
    } else {
        tracker_version
    };
    let mut xm_ft2_periods = true;
    let mut xm_ft2_noteoff_flags = true;
    let mut xm_ft2_dont_reset_noteoff_porta = true;
    if mix_original || has_stpm {
        xm_ft2_noteoff_flags = false;
        xm_ft2_dont_reset_noteoff_porta = false;
        if has_stpm && !mix_original {
            if let Some(msf) = stpm_msf {
                let bit = |idx: usize| -> bool {
                    msf.get(idx / 8)
                        .map(|b| (b >> (idx % 8)) & 1 != 0)
                        .unwrap_or(false)
                };
                // kITFT2DontResetNoteOffOnPorta = 40, kFT2NoteOffFlags = 86.
                xm_ft2_dont_reset_noteoff_porta = bit(40);
                xm_ft2_noteoff_flags = bit(86);
            }
        }
    } else if saved_version != 0 {
        xm_ft2_periods = saved_version >= 0x0122_0301;
        xm_ft2_noteoff_flags = saved_version >= 0x0127_0027;
        xm_ft2_dont_reset_noteoff_porta = saved_version >= 0x0129_0034;
    }
    if made_ft2_generic {
        // Load_xm reapplies the FT2 mix level and FT2 ramping after any
        // ModPlug version reset. The other compatibility flags stay reset.
        mix_ft2 = true;
        mix_original = false;
        xm_ft2_ramping = version >= 0x0104;
    }
    // UpgradePatternData: old OpenMPT XM files with volume-column vibrato
    // plus effect-column vibrato need the legacy command rewrite.
    if saved_version != 0 && saved_version < 0x0127_0037 && saved_version != 0x0127_0000 {
        for pattern in &mut patterns {
            for cell in &mut pattern.cells {
                if cell.volume_cmd.op == crate::module::volume::VIBRATO_DEPTH {
                    let vol = cell.volume_cmd.param & 0x0F;
                    if cell.effect.op == 0x06 && cell.volume_cmd.param > 0 {
                        cell.effect.op = 0x0A;
                    } else if matches!(cell.effect.op, 0x04 | 0x16)
                        && (cell.effect.param & 0x0F) == 0
                    {
                        cell.effect.op = 0x04;
                        cell.effect.param |= vol;
                        cell.volume_cmd = VolumeCommand::default();
                    } else if matches!(cell.effect.op, 0x04 | 0x06 | 0x16) {
                        cell.volume_cmd = VolumeCommand::default();
                    }
                }
            }
        }
    }

    let has_midi_config = data[pos.min(data.len())..].windows(4).any(|w| w == b"MIDI");
    Ok(Module {
        title,
        format: ModuleFormat::Xm,
        quirks: PlaybackQuirks {
            ft2_pattern_loop_bug,
            ft2_arpeggio_lut_wrap,
            xm_ft2_panning: mix_ft2,
            xm_original_mix: mix_original,
            xm_compatible_mix: mix_compatible,
            xm_zxx_disabled: made_ft2_generic && !has_midi_config,
            xm_ft2_ramping,
            xm_ft2_reload_settings,
            xm_finetune_precision,
            xm_ft2_periods,
            imprecise_pingpong_loops: saved_version != 0
                && saved_version < 0x0130_0054
                && samples
                    .iter()
                    .any(|s| s.loop_info.is_some_and(|l| l.mode == LoopMode::PingPong)),
            xm_ft2_noteoff_flags,
            xm_toneporta_additive,
            xm_ft2_dont_reset_noteoff_porta,
            ..Default::default()
        },
        initial_speed: if speed_header == 0 { 6 } else { speed_header },
        initial_tempo: if tempo_header == 0 {
            125
        } else {
            tempo_header.clamp(32, 255)
        },
        global_volume: 128,
        mix_volume: 128,
        panning_separation: 128,
        linear_slides,
        channel_settings,
        orders,
        patterns,
        instruments,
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

pub(crate) fn text(bytes: &[u8]) -> String {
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

    fn build_xm() -> Vec<u8> {
        let mut xm = vec![0u8; 80];
        xm[..17].copy_from_slice(b"Extended Module: ");
        xm[17..21].copy_from_slice(b"xm  ");
        xm[37] = 0x1A;
        xm[38..58].copy_from_slice(b"FastTracker v2.00   ");
        xm[58..60].copy_from_slice(&0x0104u16.to_le_bytes());
        xm[60..64].copy_from_slice(&276u32.to_le_bytes());
        xm[64..66].copy_from_slice(&1u16.to_le_bytes());
        xm[68..70].copy_from_slice(&1u16.to_le_bytes());
        xm[70..72].copy_from_slice(&1u16.to_le_bytes());
        xm[72..74].copy_from_slice(&1u16.to_le_bytes());
        xm[74..76].copy_from_slice(&1u16.to_le_bytes());
        xm[76..78].copy_from_slice(&6u16.to_le_bytes());
        xm[78..80].copy_from_slice(&125u16.to_le_bytes());
        xm.push(0); // order 0
        xm.resize(60 + 276, 0);
        // Pattern: 9-byte v1.04 header, 64 rows, one packed row-0 cell.
        xm.extend_from_slice(&9u32.to_le_bytes());
        xm.push(0);
        xm.extend_from_slice(&64u16.to_le_bytes());
        xm.extend_from_slice(&6u16.to_le_bytes());
        xm.extend_from_slice(&[0x9F, 49, 1, 0x10, 0, 0]);
        // Instrument header (263 bytes), one 8-bit sample with a loop.
        let mut ins = vec![0u8; 263];
        ins[0..4].copy_from_slice(&263u32.to_le_bytes());
        ins[4..6].copy_from_slice(b"in");
        ins[27..29].copy_from_slice(&1u16.to_le_bytes());
        ins[29..33].copy_from_slice(&40u32.to_le_bytes());
        ins[33] = 1;
        ins[239..241].copy_from_slice(&256u16.to_le_bytes());
        xm.extend_from_slice(&ins);
        let mut smp = vec![0u8; 40];
        smp[0..4].copy_from_slice(&16u32.to_le_bytes());
        smp[4..8].copy_from_slice(&4u32.to_le_bytes());
        smp[8..12].copy_from_slice(&8u32.to_le_bytes());
        smp[12] = 32;
        smp[13] = 0;
        smp[14] = 1;
        smp[15] = 0;
        smp[16] = 0;
        smp[18..22].copy_from_slice(b"samp");
        xm.extend_from_slice(&smp);
        xm.extend_from_slice(&[1, 1, 2, 3, 4, 5, 6, 7, 0, 0, 0, 0, 0, 0, 0, 0]);
        xm
    }

    #[test]
    fn parses_xm_header_pattern_and_sample() {
        let module = parse_module(&build_xm()).unwrap();
        assert_eq!(module.format, ModuleFormat::Xm);
        assert_eq!(module.title, "xm");
        assert_eq!(module.patterns.len(), 1);
        assert_eq!(module.patterns[0].rows, 64);
        assert_eq!(module.patterns[0].channels, 1);
        let cell = module.patterns[0].cell(0, 0).unwrap();
        assert_eq!(cell.note, Note::Pitch(60));
        assert_eq!(cell.instrument, 1);
        assert_eq!(cell.volume_cmd.op, crate::module::volume::SET_VOLUME);
        assert_eq!(cell.volume_cmd.param, 0);
        assert_eq!(module.instruments.len(), 1);
        assert_eq!(module.instruments[0].fadeout, 256);
        assert_eq!(module.samples.len(), 1);
        assert_eq!(module.samples[0].data.frame_count(), 16);
        assert_eq!(module.samples[0].default_volume, 32);
        assert_eq!(module.samples[0].relative_note, 0);
        assert_eq!(
            module.samples[0].loop_info,
            Some(SampleLoop {
                start: 4,
                end: 12,
                mode: LoopMode::Forward
            })
        );
        match &module.samples[0].data {
            SampleData::Mono8(raw) => {
                assert_eq!(raw[0], 1);
                assert_eq!(raw[1], 2);
                assert_eq!(raw[2], 4);
            }
            _ => panic!("expected Mono8"),
        }
    }

    #[test]
    fn rejects_bad_xm_header() {
        assert!(matches!(parse_xm(b"short"), Err(FormatError::TooShort)));
        let mut bad = build_xm();
        bad[68..70].copy_from_slice(&0u16.to_le_bytes());
        assert!(matches!(parse_xm(&bad), Err(FormatError::Unsupported)));
    }
}
