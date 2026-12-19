use alloc::string::String;
use alloc::{vec, vec::Vec};
use openmodplug_core::{
    effect, volume, Cell, ChannelSetting, EffectCommand, LoopMode, Module, ModuleFormat, Note,
    OrderEntry, Pattern, PlaybackQuirks, Sample, SampleData, SampleLoop, VolumeCommand,
};

use crate::{
    bounded_sample_frames, copy_as_slice, read_u16_le, read_u32_le, text, CellBudget, FormatError,
};
use FormatError::TooShort;

const HEADER_SIZE: usize = 96;
const SAMPLE_HEADER_SIZE: usize = 80;
const OLD_VERSION: u16 = 1;
const NEW_VERSION: u16 = 2;

const TRACKER_MASK: u16 = 0xF000;
const TRK_SCREAM_TRACKER: u16 = 0x1000;
const TRK_IMAGO_ORPHEUS: u16 = 0x2000;
const TRK_IMPULSE_TRACKER: u16 = 0x3000;
const TRK_SCHISM_TRACKER: u16 = 0x4000;
const TRK_OPENMPT: u16 = 0x5000;
const TRK_ST3_00: u16 = 0x1300;
const TRK_ST3_01: u16 = 0x1301;
const TRK_ST3_20: u16 = 0x1320;
const TRK_GRAOUMF_TRACKER: u16 = 0x5447;

// S3M/IT extension effects that do not map onto the MOD/XM opcodes in
// `openmodplug_core::effect`. They are kept here with explicit values until
// they are promoted to shared canonical opcodes.
const FX_FINE_VIBRATO: u8 = 0x16;
const FX_PANNING_SLIDE: u8 = 0x17;
const FX_MIDI: u8 = 0x19;

struct S3mHeader {
    title: [u8; 28],
    ord_num: usize,
    smp_num: usize,
    pat_num: usize,
    flags: u16,
    cwtv: u16,
    format_version: u16,
    global_volume: u8,
    speed: u8,
    tempo: u8,
    master_volume: u8,
    ultra_clicks: u8,
    use_panning_table: u8,
    reserved2: u16,
    special: u16,
    channels: [u8; 32],
}

impl S3mHeader {
    fn read(data: &[u8]) -> Result<Self, FormatError> {
        if data.len() < HEADER_SIZE {
            return Err(TooShort);
        }
        if &data[44..48] != b"SCRM" || data[29] != 0x10 {
            return Err(FormatError::Unsupported);
        }
        let format_version = read_u16_le(data, 42);
        if format_version != OLD_VERSION && format_version != NEW_VERSION {
            return Err(FormatError::Unsupported);
        }
        let mut title = [0u8; 28];
        title.copy_from_slice(&data[..28]);
        let mut channels = [0u8; 32];
        channels.copy_from_slice(&data[64..96]);

        let ord_num = read_u16_le(data, 32) as usize;
        let smp_num = read_u16_le(data, 34) as usize;
        let pat_num = read_u16_le(data, 36) as usize;
        let minimum = HEADER_SIZE
            .checked_add(ord_num)
            .and_then(|n| n.checked_add(smp_num.checked_mul(2)?))
            .and_then(|n| n.checked_add(pat_num.checked_mul(2)?));
        match minimum {
            Some(minimum) if data.len() >= minimum => {}
            _ => return Err(TooShort),
        }

        Ok(Self {
            title,
            ord_num,
            smp_num,
            pat_num,
            flags: read_u16_le(data, 38),
            cwtv: read_u16_le(data, 40),
            format_version,
            global_volume: data[48],
            speed: data[49],
            tempo: data[50],
            master_volume: data[51],
            ultra_clicks: data[52],
            use_panning_table: data[53],
            reserved2: read_u16_le(data, 54),
            special: read_u16_le(data, 62),
            channels,
        })
    }
}

/// Reads one byte, returning 0 for reads past the end of the input.
fn next_byte(data: &[u8], pos: &mut usize) -> u8 {
    let byte = data.get(*pos).copied().unwrap_or(0);
    *pos = pos.saturating_add(1);
    byte
}

/// Converts an S3M effect letter and parameter into the AST effect table.
fn convert_effect(command: u8, param: u8, cwtv: u16) -> EffectCommand {
    let letter = command | 0x40;
    let mut effect = EffectCommand::default();
    match letter {
        b'@' => {
            if param != 0 {
                effect = EffectCommand { op: 0x7F, param };
            }
        }
        b'A' => {
            effect = EffectCommand {
                op: effect::SPEED_TEMPO,
                param,
            }
        }
        b'B' => {
            effect = EffectCommand {
                op: effect::POSITION_JUMP,
                param,
            }
        }
        b'C' => {
            effect = EffectCommand {
                op: effect::PATTERN_BREAK,
                param,
            }
        }
        b'D' => {
            effect = EffectCommand {
                op: effect::VOLUME_SLIDE,
                param,
            }
        }
        b'E' => {
            effect = EffectCommand {
                op: effect::PORTA_DOWN,
                param,
            }
        }
        b'F' => {
            effect = EffectCommand {
                op: effect::PORTA_UP,
                param,
            }
        }
        b'G' => {
            effect = EffectCommand {
                op: effect::TONE_PORTA,
                param,
            }
        }
        b'H' => {
            effect = EffectCommand {
                op: effect::VIBRATO,
                param,
            }
        }
        b'I' => {
            effect = EffectCommand {
                op: effect::TREMOR,
                param,
            }
        }
        b'J' => {
            effect = EffectCommand {
                op: if param == 0 {
                    effect::IT_ARPEGGIO_MEM
                } else {
                    effect::ARPEGGIO
                },
                param,
            }
        }
        b'K' => {
            effect = EffectCommand {
                op: effect::VIBRATO_VOL_SLIDE,
                param,
            }
        }
        b'L' => {
            effect = EffectCommand {
                op: effect::TONE_PORTA_VOL_SLIDE,
                param,
            }
        }
        b'M' => {
            effect = EffectCommand {
                op: effect::CHANNEL_VOLUME,
                param,
            }
        }
        b'N' => {
            effect = EffectCommand {
                op: effect::CHANNEL_VOL_SLIDE,
                param,
            }
        }
        b'O' => {
            if !(param == 0 && cwtv <= TRK_ST3_01) {
                effect = EffectCommand {
                    op: effect::SAMPLE_OFFSET,
                    param,
                };
            }
        }
        b'P' => {
            effect = EffectCommand {
                op: FX_PANNING_SLIDE,
                param,
            }
        }
        b'Q' => {
            effect = EffectCommand {
                op: effect::RETRIG,
                param,
            }
        }
        b'R' => {
            effect = EffectCommand {
                op: effect::TREMOLO,
                param,
            }
        }
        b'S' => {
            let mut converted = param;
            if cwtv < TRK_ST3_20 && (param & 0xF0) == 0xA0 {
                converted = 0x80 | ((param & 0x0F) ^ 8);
            }
            effect = EffectCommand {
                op: effect::SPECIAL,
                param: converted,
            };
        }
        b'T' => {
            effect = EffectCommand {
                op: effect::SET_TEMPO,
                param,
            }
        }
        b'U' => {
            effect = EffectCommand {
                op: FX_FINE_VIBRATO,
                param,
            }
        }
        b'V' => {
            effect = EffectCommand {
                op: effect::GLOBAL_VOLUME,
                param,
            }
        }
        b'W' => {
            effect = EffectCommand {
                op: effect::GLOBAL_VOL_SLIDE,
                param,
            }
        }
        b'X' => {
            if param <= 0x80 {
                effect = EffectCommand {
                    op: effect::SET_PAN,
                    param: ((param as u16) << 1).min(255) as u8,
                };
            } else if param == 0xA4 {
                effect = EffectCommand {
                    op: effect::SET_PAN,
                    param: 128,
                };
            }
        }
        b'Y' => {
            effect = EffectCommand {
                op: effect::PANBRELLO,
                param,
            }
        }
        b'Z' | b'\\' => effect = EffectCommand { op: FX_MIDI, param },
        _ => {}
    }
    effect
}

struct SampleHeader {
    sample_type: u8,
    filename: String,
    data_pointer: [u8; 3],
    length: u32,
    loop_start: u32,
    loop_end: u32,
    default_volume: u8,
    adlib: [u8; 12],
    pack: u8,
    flags: u8,
    c5_speed: u32,
    gus_address: u16,
    name: String,
}

impl SampleHeader {
    fn read(data: &[u8], offset: usize) -> Option<Self> {
        let header = data.get(offset..offset.checked_add(SAMPLE_HEADER_SIZE)?)?;
        Some(Self {
            sample_type: header[0],
            filename: text(&header[1..13]),
            data_pointer: [header[13], header[14], header[15]],
            length: read_u32_le(header, 16),
            loop_start: read_u32_le(header, 20),
            loop_end: read_u32_le(header, 24),
            default_volume: header[28].min(64),
            adlib: {
                let mut patch = [0u8; 12];
                patch.copy_from_slice(&header[16..28]);
                patch
            },
            pack: header[30],
            flags: header[31],
            c5_speed: read_u32_le(header, 32),
            gus_address: read_u16_le(header, 40),
            name: text(&header[48..76]),
        })
    }

    fn data_offset(&self) -> usize {
        ((self.data_pointer[1] as usize) << 4)
            | ((self.data_pointer[2] as usize) << 12)
            | ((self.data_pointer[0] as usize) << 20)
    }
}

fn decode_sample(
    header: &SampleHeader,
    data: &[u8],
    signed: bool,
) -> (SampleData, Option<SampleLoop>) {
    if header.sample_type != 1 || header.length == 0 {
        return (SampleData::Mono8(Vec::new()), None);
    }

    let bit16 = header.flags & 0x04 != 0;
    let stereo = header.flags & 0x02 != 0;
    let bytes_per_sample = if bit16 { 2usize } else { 1usize };
    let channels = if stereo { 2usize } else { 1usize };
    let data_offset = header.data_offset();
    let available = data.len().saturating_sub(data_offset);
    let frames = bounded_sample_frames(
        header.length as usize,
        available / (bytes_per_sample * channels),
    );
    let encoded_size = frames.saturating_mul(bytes_per_sample * channels);
    let source = copy_as_slice(data, data_offset, encoded_size);

    let decode8 = |byte: u8| -> i8 {
        if signed {
            byte as i8
        } else {
            (byte ^ 0x80) as i8
        }
    };
    let decode16 = |lo: u8, hi: u8| -> i16 {
        let raw = u16::from_le_bytes([lo, hi]);
        let value = if signed { raw } else { raw ^ 0x8000 };
        value as i16
    };

    let data = if header.pack == 4 && !bit16 && !stereo {
        let mut out = vec![0i8; frames];
        let mut delta = 0i8;
        let table = source.get(..16);
        if let Some(table) = table {
            for (i, slot) in out.iter_mut().enumerate() {
                let byte = source.get(16 + i / 2).copied().unwrap_or(0);
                let nibble = if i % 2 == 0 { byte & 0x0F } else { byte >> 4 };
                let step = table.get((nibble & 0x0F) as usize).copied().unwrap_or(0) as i8;
                delta = delta.wrapping_add(step);
                *slot = delta;
            }
        }
        SampleData::Mono8(out)
    } else if !bit16 && !stereo {
        let mut out = vec![0i8; frames];
        for (i, slot) in out.iter_mut().enumerate() {
            if let Some(&byte) = source.get(i) {
                *slot = decode8(byte);
            }
        }
        SampleData::Mono8(out)
    } else if bit16 && !stereo {
        let mut out = vec![0i16; frames];
        for (i, slot) in out.iter_mut().enumerate() {
            let at = i * 2;
            if at + 1 < source.len() {
                *slot = decode16(source[at], source[at + 1]);
            }
        }
        SampleData::Mono16(out)
    } else if !bit16 && stereo {
        let mut out = vec![[0i8; 2]; frames];
        let right_base = frames;
        for (i, slot) in out.iter_mut().enumerate() {
            if let Some(&byte) = source.get(i) {
                slot[0] = decode8(byte);
            }
            if let Some(&byte) = source.get(right_base + i) {
                slot[1] = decode8(byte);
            }
        }
        SampleData::Stereo8(out)
    } else {
        let mut out = vec![[0i16; 2]; frames];
        let right_base = frames * 2;
        for (i, slot) in out.iter_mut().enumerate() {
            let left_at = i * 2;
            if left_at + 1 < source.len() {
                slot[0] = decode16(source[left_at], source[left_at + 1]);
            }
            let right_at = right_base + left_at;
            if right_at + 1 < source.len() {
                slot[1] = decode16(source[right_at], source[right_at + 1]);
            }
        }
        SampleData::Stereo16(out)
    };

    let loop_start = header.loop_start as usize;
    let loop_end = header.loop_end as usize;
    let mut loop_info = None;
    if header.sample_type == 1 {
        let start = loop_start.min(frames.saturating_sub(1));
        let end = loop_end.min(frames);
        if header.flags & 0x01 != 0 && end >= 2 && start < end && end - start >= 1 {
            loop_info = Some(SampleLoop {
                start: start as u32,
                end: end as u32,
                mode: LoopMode::Forward,
            });
        }
    }
    (data, loop_info)
}

/// Parses a Scream Tracker 3 S3M module.
///
/// Files saved by other trackers (ModPlug/OpenMPT, Impulse Tracker, Schism
/// Tracker, ...) are recognised from the header so their playback quirks can
/// be applied.
///
/// # Errors
///
/// Returns a [`FormatError`] if the header is not a valid S3M header or the
/// data is truncated.
pub fn parse_s3m(data: &[u8]) -> Result<Module, FormatError> {
    let header = S3mHeader::read(data)?;

    let tracker = header.cwtv & TRACKER_MASK;
    let mut is_st3 = false;
    let mut non_compat_tracker = false;
    let mut saved_with_modplug = false;
    let mut mpt_version: u32 = 0;
    match tracker {
        TRK_SCREAM_TRACKER => {
            if header.cwtv == TRK_ST3_20
                && header.special == 0
                && (header.ord_num & 0x0F) == 0
                && header.ultra_clicks == 0
                && (header.flags & !0x50) == 0
            {
                // ModPlug Tracker / early OpenMPT saves an ST3.20 header.
                saved_with_modplug = true;
                non_compat_tracker = true;
            } else if header.cwtv == TRK_ST3_20
                && header.special == 0
                && header.ultra_clicks == 0
                && header.flags == 0
                && header.use_panning_table == 0
            {
                // Velvet Studio.
            } else {
                is_st3 = true;
            }
        }
        TRK_IMAGO_ORPHEUS | TRK_IMPULSE_TRACKER | TRK_SCHISM_TRACKER => {
            non_compat_tracker = true;
        }
        TRK_OPENMPT if header.cwtv != TRK_GRAOUMF_TRACKER => {
            let mut version = ((header.cwtv & 0x0FFF) as u32) << 16;
            if version >= 0x0129_0000 {
                version |= header.reserved2 as u32;
            }
            mpt_version = version;
            saved_with_modplug = version != 0;
        }
        TRK_OPENMPT => {}
        _ => {}
    }
    let is_st3_for_samples = is_st3;

    let is_stereo = header.master_volume & 0x80 != 0 || saved_with_modplug;
    let mut channel_settings: Vec<ChannelSetting> = Vec::with_capacity(32);
    let mut is_adlib_channel = [false; 32];
    let mut channel_count = 4usize;
    for i in 0..32 {
        let raw = header.channels[i];
        let ctype = raw & !0x80;
        let mut setting = ChannelSetting::default();
        if raw != 0xFF {
            channel_count = i + 1;
            if is_stereo {
                setting.initial_pan = if ctype & 8 != 0 { 0xCC } else { 0x33 };
            }
        }
        if raw & 0x80 != 0 {
            setting.muted = true;
        }
        if (16..=29).contains(&ctype) {
            setting.initial_pan = 128;
            is_adlib_channel[i] = true;
        }
        channel_settings.push(setting);
    }
    if channel_count < 1 {
        channel_count = 1;
    }
    channel_settings.truncate(channel_count);

    let sample_offsets_pos = HEADER_SIZE + header.ord_num;
    let pattern_offsets_pos = sample_offsets_pos + header.smp_num * 2;
    let panning_table_pos = pattern_offsets_pos + header.pat_num * 2;
    if header.use_panning_table == 0xFC {
        for (i, &is_adlib) in is_adlib_channel.iter().enumerate() {
            let value = data.get(panning_table_pos + i).copied().unwrap_or(0);
            if value & 0x20 != 0 && (!is_st3_for_samples || !is_adlib) {
                let pan = (((value & 0x0F) as u16) * 256 + 8) / 15;
                if let Some(setting) = channel_settings.get_mut(i) {
                    setting.initial_pan = pan.min(255) as u8;
                }
            }
        }
    }

    let read_patterns = header.pat_num.min(255);
    let mut orders = Vec::new();
    for &order in &data[HEADER_SIZE..HEADER_SIZE + header.ord_num] {
        match order {
            0xFF => orders.push(OrderEntry::End),
            0xFE => orders.push(OrderEntry::Skip),
            value if (value as usize) < read_patterns => {
                orders.push(OrderEntry::Pattern(value as u16));
            }
            _ => orders.push(OrderEntry::Skip),
        }
    }
    orders.push(OrderEntry::End);

    let sample_count = header.smp_num.min(255);
    let signed = header.format_version == OLD_VERSION;
    let mut samples = Vec::with_capacity(sample_count);
    let mut any_samples = false;
    let mut gus_addresses = 0u16;
    for index in 0..sample_count {
        let file_offset = read_u16_le(data, sample_offsets_pos + index * 2) as usize * 16;
        let Some(sample_header) = SampleHeader::read(data, file_offset) else {
            samples.push(Sample::default());
            continue;
        };

        let mut c5_speed = sample_header.c5_speed;
        if is_st3_for_samples {
            if sample_header.sample_type == 2 {
                c5_speed &= 0xFFFF;
            } else {
                c5_speed = c5_speed.min(0xFFFF);
            }
        }
        if c5_speed == 0 {
            c5_speed = 8363;
        } else if c5_speed < 1024 {
            c5_speed = 1024;
        }

        let mut loop_info = None;
        let adlib = (sample_header.sample_type == 2).then_some(sample_header.adlib);
        let mut sample_data = SampleData::Mono8(Vec::new());
        if sample_header.sample_type < 2 {
            gus_addresses |= sample_header.gus_address;
            if sample_header.length != 0 && sample_header.data_offset() <= data.len() {
                any_samples = true;
            }
            if sample_header.sample_type == 1 {
                let (decoded, looped) = decode_sample(&sample_header, data, signed);
                sample_data = decoded;
                loop_info = looped;
            }
        }

        samples.push(Sample {
            name: sample_header.name,
            filename: sample_header.filename,
            default_volume: sample_header.default_volume,
            global_volume: 64,
            default_pan: None,
            c5_speed,
            loop_info,
            adlib,
            data: sample_data,
            ..Default::default()
        });
    }

    let mut sample_preamp: u32 = if header.format_version == OLD_VERSION && header.master_volume < 8
    {
        (((header.master_volume as u32) + 1) * 0x10).min(0x7F)
    } else if header.master_volume == 2 || header.master_volume == 0x12 {
        0x20
    } else if header.master_volume & 0x7F == 0 {
        48
    } else {
        ((header.master_volume & 0x7F) as u32).max(0x10)
    };
    if !is_stereo {
        sample_preamp = (sample_preamp * 8 + 5) / 11;
    }

    let use_gus = is_st3
        && !(any_samples && gus_addresses == 0 && header.cwtv != TRK_ST3_00)
        && gus_addresses > 1;
    if use_gus {
        sample_preamp = 48;
    }

    let mut budget = CellBudget::new();
    let mut patterns = Vec::with_capacity(read_patterns);
    let mut pix_play_panning = header.cwtv < TRK_ST3_20;
    let mut zxx_count_left = 0i32;
    let mut zxx_count_right = 0i32;
    for pat_index in 0..read_patterns {
        budget.take(64, channel_count)?;
        let mut pattern = Pattern::new(64, channel_count as u16);
        let offset = read_u16_le(data, pattern_offsets_pos + pat_index * 2) as usize * 16;
        if offset == 0 || offset >= data.len() {
            patterns.push(pattern);
            continue;
        }
        let mut pos = offset.saturating_add(2);
        let mut row = 0u16;
        while row < 64 {
            let info = next_byte(data, &mut pos);
            if info == 0 {
                row += 1;
                continue;
            }
            let channel = (info & 0x1F) as usize;
            let mut cell = Cell::default();

            if info & 0x20 != 0 {
                let note = next_byte(data, &mut pos);
                let instrument = next_byte(data, &mut pos);
                cell.instrument = instrument;
                cell.note = match note {
                    0x00..=0xEF => {
                        let pitch = ((note & 0x0F) as u16)
                            .saturating_add(12 * (note >> 4) as u16)
                            .saturating_add(12)
                            .min(119);
                        Note::Pitch(pitch as u8)
                    }
                    0xFE => Note::NoteCut,
                    _ => Note::None,
                };
            }

            if info & 0x40 != 0 {
                let volume = next_byte(data, &mut pos);
                if (128..=192).contains(&volume) {
                    let pan = ((volume - 128) as u16 * 4).min(255) as u8;
                    cell.volume_cmd = VolumeCommand {
                        op: volume::SET_PAN,
                        param: pan,
                    };
                } else {
                    cell.volume_cmd = VolumeCommand {
                        op: volume::SET_VOLUME,
                        param: volume.min(64),
                    };
                }
            }

            if info & 0x80 != 0 {
                let command = next_byte(data, &mut pos);
                let param = next_byte(data, &mut pos);
                let effect = convert_effect(command, param, header.cwtv);
                cell.effect = effect;
                if effect.op == FX_MIDI {
                    if effect.param > 0x0F {
                        pix_play_panning = false;
                    } else if effect.param < 0x08 {
                        zxx_count_left += 1;
                    } else if effect.param > 0x08 {
                        zxx_count_right += 1;
                    }
                }
            }

            if channel < channel_count {
                if let Some(slot) = pattern.cell_mut(row, channel as u16) {
                    *slot = cell;
                }
            }
        }
        patterns.push(pattern);
    }

    if pix_play_panning
        && zxx_count_left + zxx_count_right >= channel_count as i32
        && (-zxx_count_left + zxx_count_right) < channel_count as i32
    {
        for pattern in &mut patterns {
            for cell in &mut pattern.cells {
                if cell.effect.op == FX_MIDI {
                    cell.effect.op = effect::SPECIAL;
                    cell.effect.param |= 0x80;
                }
            }
        }
    }

    let initial_speed = if header.speed == 0 || (header.speed == 255 && is_st3_for_samples) {
        6
    } else {
        header.speed
    };
    let initial_tempo = if header.tempo < 33 {
        if is_st3_for_samples {
            125
        } else {
            32
        }
    } else {
        header.tempo
    };
    let mut global_volume = header.global_volume.min(64) * 2;
    if global_volume == 0 && header.cwtv < TRK_ST3_20 {
        global_volume = 128;
    }

    Ok(Module {
        title: text(&header.title),
        format: ModuleFormat::S3m,
        quirks: PlaybackQuirks {
            s3m_shared_effect_memory: !non_compat_tracker,
            s3m_fast_volume_slides: header.cwtv == 0x1300 || header.flags & 0x40 != 0,
            s3m_no_muted_channels: !non_compat_tracker,
            it_periods_are_hertz: tracker == TRK_IMPULSE_TRACKER,
            s3m_amiga_limits: header.flags & 0x10 != 0,
            s3m_porta_sample_change: !non_compat_tracker
                && (mpt_version == 0 || mpt_version >= 0x0122_0000),
            s3m_porta_after_arpeggio: !non_compat_tracker
                && (mpt_version == 0 || mpt_version >= 0x0127_0000),
            s3m_upper_period_limit: !non_compat_tracker
                && (mpt_version == 0 || mpt_version >= 0x0130_0045),
            ..Default::default()
        },
        initial_speed: initial_speed as u16,
        initial_tempo: initial_tempo as u16,
        global_volume,
        mix_volume: sample_preamp.min(128) as u8,
        panning_separation: 128,
        linear_slides: false,
        channel_settings,
        orders,
        patterns,
        samples,
        ..Default::default()
    })
}
