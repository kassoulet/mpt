//! Owned, inspectable module AST for MOD / S3M / XM / IT.
//!
//! The crate is `no_std` (it only needs `alloc`). Nothing here interprets
//! playback: `EffectCommand` and `VolumeCommand` are raw `(op, param)` pairs
//! whose canonical opcodes are documented in [`effect`] and [`volume`].

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

use alloc::{string::String, vec::Vec};

/// Top-level representation of a parsed or constructed tracker module.
#[derive(Debug, Clone)]
pub struct Module {
    pub title: String,
    pub message: String,
    pub format: ModuleFormat,
    pub quirks: PlaybackQuirks,
    pub initial_speed: u16,
    pub initial_tempo: u16,
    pub global_volume: u8,      // 0..=128
    pub mix_volume: u8,         // 0..=128
    pub panning_separation: u8, // 0..=128
    pub linear_slides: bool,
    pub channel_settings: Vec<ChannelSetting>,
    pub orders: Vec<OrderEntry>,
    pub patterns: Vec<Pattern>,
    pub instruments: Vec<Instrument>,
    pub samples: Vec<Sample>,
    /// IT MIDI macro strings for S F x (16 entries).
    pub midi_sfx: Vec<Vec<u8>>,
    /// IT MIDI macro strings for Zxx / \xx (128 entries).
    pub midi_zxx: Vec<Vec<u8>>,
}

impl Default for Module {
    fn default() -> Self {
        Self {
            title: String::new(),
            message: String::new(),
            format: ModuleFormat::Mod,
            quirks: PlaybackQuirks::default(),
            initial_speed: 6,
            initial_tempo: 125,
            global_volume: 128,
            mix_volume: 128,
            panning_separation: 128,
            linear_slides: false,
            channel_settings: Vec::new(),
            orders: Vec::new(),
            patterns: Vec::new(),
            instruments: Vec::new(),
            samples: Vec::new(),
            midi_sfx: Vec::new(),
            midi_zxx: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ModuleFormat {
    Mod,
    S3m,
    Xm,
    It,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct PlaybackQuirks {
    pub ft2_pattern_loop_bug: bool,
    pub ft2_arpeggio_lut_wrap: bool,
    /// XM files using FT2-style square-root panning (CompatibleFT2).
    /// Otherwise libopenmpt uses the linear compatible pan law.
    pub xm_ft2_panning: bool,
    /// XM files with libopenmpt's legacy "Original" mix level, which
    /// scales all sample volumes by 2/3 compared to the compatible levels.
    pub xm_original_mix: bool,
    /// XM files that keep the default Compatible mix level (same 2/3
    /// volume scale as Original, but without the FT2 playback reset).
    pub xm_compatible_mix: bool,
    /// FT2Generic files without a MIDI config have their Zxx macros erased.
    pub xm_zxx_disabled: bool,
    /// FT2Generic files with kFT2VolumeRamping (minimum 5 ms ramp).
    pub xm_ft2_ramping: bool,
    /// kFT2ReloadSampleSettings (volume reload on note delay without instrument).
    pub xm_ft2_reload_settings: bool,
    /// kFT2FinetunePrecision: truncate the lower three finetune bits.
    pub xm_finetune_precision: bool,
    /// kFT2Periods: FT2's period conversion/rounding behavior.
    pub xm_ft2_periods: bool,
    /// kImprecisePingPongLoops: old ping-pong wraparound overshoot.
    pub imprecise_pingpong_loops: bool,
    /// kFT2NoteOffFlags: note-off sets/resets fade and key-off flags.
    pub xm_ft2_noteoff_flags: bool,
    /// Old ModPlug XM exports apply volume-column and effect-column tone
    /// portamento additively; compatible-mode files double Mx and ignore 3xx.
    pub xm_toneporta_additive: bool,
    /// kITFT2DontResetNoteOffOnPorta: portamento without instrument keeps
    /// key-off and fade-out flags in XM files.
    pub xm_ft2_dont_reset_noteoff_porta: bool,
    pub s3m_shared_effect_memory: bool,
    pub s3m_fast_volume_slides: bool,
    /// kST3NoMutedChannels: muted S3M channels skip all cell and effect work.
    pub s3m_no_muted_channels: bool,
    /// SONG_AMIGALIMITS: clamp S3M output/channel periods to 113..856.
    pub s3m_amiga_limits: bool,
    /// kST3PortaSampleChange: portamento with a new sample keeps the old
    /// sample playing but takes the new sample's volume and C-5 speed.
    pub s3m_porta_sample_change: bool,
    /// KST3PortaAfterArpeggio: portamento resets to the last arpeggio note.
    pub s3m_porta_after_arpeggio: bool,
    /// kApplyUpperPeriodLimit: clamp S3M channel period to 32767.
    pub s3m_upper_period_limit: bool,
    pub it_old_effects: bool,
    pub it_compatible_gxx: bool,
    /// kITPingPongMode: IT ping-pong loops repeat one less sample point.
    pub it_pingpong_mode: bool,
    /// kPeriodsAreHertz: IT files play in frequency-domain rather than
    /// period-domain. Old IT files (and old OpenMPT/Schism exports) use
    /// periods even with linear slides enabled.
    pub it_periods_are_hertz: bool,
    /// Old ModPlug Tracker IT exports disable all compatible-playback quirks.
    pub it_modplug_old: bool,
    /// Old ModPlug IT exports that use the Original mix level.
    pub it_original_mix: bool,
    /// IT extended filter range (flags bit 0x1000).
    pub it_extended_filter_range: bool,
    pub pt_swap_on_loop: bool,
    /// ProTracker one-shot loops: a sample whose loop starts at 0 loops the
    /// whole sample instead of just the header's loop length.
    pub mod_one_shot_loops: bool,
    /// ProTracker 1/2 playback mode (M.K./M!K!/PATT, Amiga notes only, no
    /// zero-length sample loop in the file).
    pub mod_pt_mode: bool,
    /// ProTracker ignores 8xx / E8x panning commands (used as sync markers).
    pub mod_ignore_panning: bool,
    /// kMODVBlankTiming: all Fxx commands set speed instead of tempo.
    pub mod_vblank_timing: bool,
}

#[derive(Debug, Clone, Copy)]
pub struct ChannelSetting {
    pub initial_pan: u8,    // 0..=255 (128 = center)
    pub initial_volume: u8, // 0..=64
    pub muted: bool,
    pub surround: bool,
}

impl Default for ChannelSetting {
    fn default() -> Self {
        Self {
            initial_pan: 128,
            initial_volume: 64,
            muted: false,
            surround: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderEntry {
    Pattern(u16),
    Skip, // +++ (IT/S3M marker)
    End,  // --- (end of song)
}

// ---------------------------------------------------------------------------
// Patterns
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Pattern {
    pub rows: u16,
    pub channels: u16,
    /// Row-major storage: index = row * channels + channel
    pub cells: Vec<Cell>,
}

impl Pattern {
    /// Allocates a blank pattern of `rows * channels` empty cells.
    pub fn new(rows: u16, channels: u16) -> Self {
        Self {
            rows,
            channels,
            cells: alloc::vec![Cell::default(); rows as usize * channels as usize],
        }
    }

    #[inline]
    pub fn cell(&self, row: u16, channel: u16) -> Option<&Cell> {
        let idx = (row as usize) * (self.channels as usize) + (channel as usize);
        self.cells.get(idx)
    }

    #[inline]
    pub fn cell_mut(&mut self, row: u16, channel: u16) -> Option<&mut Cell> {
        let idx = (row as usize) * (self.channels as usize) + (channel as usize);
        self.cells.get_mut(idx)
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cell {
    pub note: Note,
    pub instrument: u8, // 0 = none, 1..=255 = 1-based index
    pub volume_cmd: VolumeCommand,
    pub effect: EffectCommand,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Note {
    #[default]
    None,
    /// MIDI-style note number: 0 = C-0, 60 = C-5, max 119 = B-9
    Pitch(u8),
    KeyOff,   // === (XM / IT)
    NoteCut,  // ^^^ (IT / S3M)
    NoteFade, // ~~~ (IT)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolumeCommand {
    pub op: u8,
    pub param: u8,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffectCommand {
    pub op: u8,
    pub param: u8,
}

// ---------------------------------------------------------------------------
// Instruments & envelopes
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstrumentFilterMode {
    #[default]
    Unchanged,
    LowPass,
    HighPass,
}

#[derive(Debug, Clone)]
pub struct Instrument {
    pub name: String,
    pub fadeout: u16,
    pub global_volume: u8, // 0..=128
    pub default_pan: Option<u8>,
    /// IT instrument random pan swing (0..=64).
    pub pan_swing: u8,
    /// IT instrument random volume swing (0..=100).
    pub volume_swing: u8,
    pub nna: NewNoteAction,
    pub dct: DuplicateCheckType,
    pub dca: DuplicateCheckAction,
    pub pitch_pan_separation: i8,
    pub pitch_pan_center: u8,
    pub filter_cutoff: Option<u8>,    // 0..=127
    pub filter_resonance: Option<u8>, // 0..=127
    pub filter_mode: InstrumentFilterMode,
    /// Maps note index (0..120) -> (transposed_note, 1-based sample_index)
    pub note_sample_map: [(u8, u16); 120],
    pub volume_envelope: Envelope,
    pub panning_envelope: Envelope,
    pub pitch_envelope: Envelope,
    pub autovibrato: AutoVibrato,
}

impl Default for Instrument {
    fn default() -> Self {
        Self {
            name: String::new(),
            fadeout: 0,
            global_volume: 128,
            default_pan: None,
            pan_swing: 0,
            volume_swing: 0,
            nna: NewNoteAction::default(),
            dct: DuplicateCheckType::default(),
            dca: DuplicateCheckAction::default(),
            pitch_pan_separation: 0,
            pitch_pan_center: 128,
            filter_cutoff: None,
            filter_resonance: None,
            filter_mode: InstrumentFilterMode::Unchanged,
            note_sample_map: [(0, 0); 120],
            volume_envelope: Envelope::default(),
            panning_envelope: Envelope::default(),
            pitch_envelope: Envelope::default(),
            autovibrato: AutoVibrato::default(),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Envelope {
    pub enabled: bool,
    pub carry: bool,
    pub is_filter: bool, // True when pitch envelope acts as IT filter cutoff envelope
    pub nodes: Vec<EnvelopeNode>,
    pub loop_range: Option<(u8, u8)>,
    pub sustain_range: Option<(u8, u8)>,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct EnvelopeNode {
    pub tick: u16,
    pub value: i16, // 0..=64 for volume, -32..=32 for pan/pitch
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NewNoteAction {
    #[default]
    Cut,
    Continue,
    NoteOff,
    NoteFade,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DuplicateCheckType {
    #[default]
    Off,
    Note,
    Sample,
    Instrument,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DuplicateCheckAction {
    #[default]
    Cut,
    NoteOff,
    NoteFade,
}

#[derive(Debug, Clone, Copy, Default)]
pub struct AutoVibrato {
    pub waveform: u8,
    pub sweep: u8,
    pub depth: u8,
    pub rate: u8,
}

// ---------------------------------------------------------------------------
// Samples
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub struct Sample {
    pub name: String,
    pub filename: String,
    pub default_volume: u8, // 0..=64
    pub global_volume: u8,  // 0..=64
    pub default_pan: Option<u8>,
    pub c5_speed: u32,     // Base sample rate at C-5 (e.g., 8363 Hz)
    pub relative_note: i8, // XM semitone transpose
    pub finetune: i8,      // XM finetune (-128..=127)
    pub loop_info: Option<SampleLoop>,
    pub sustain_loop: Option<SampleLoop>,
    pub auto_vibrato: AutoVibrato,
    /// S3M Adlib/OPL instrument patch (12 bytes from the sample header).
    pub adlib: Option<[u8; 12]>,
    pub data: SampleData,
}

impl Default for Sample {
    fn default() -> Self {
        Self {
            name: String::new(),
            filename: String::new(),
            default_volume: 64,
            global_volume: 64,
            default_pan: None,
            c5_speed: 8363,
            relative_note: 0,
            finetune: 0,
            loop_info: None,
            sustain_loop: None,
            auto_vibrato: AutoVibrato::default(),
            adlib: None,
            data: SampleData::Mono8(Vec::new()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleLoop {
    pub start: u32, // Frame index
    pub end: u32,   // Exclusive frame index
    pub mode: LoopMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    Forward,
    PingPong,
}

/// Owned, uncompressed sample frames ready for direct inspection, editing, or resampling.
#[derive(Debug, Clone)]
pub enum SampleData {
    Mono8(Vec<i8>),
    Mono16(Vec<i16>),
    Stereo8(Vec<[i8; 2]>),
    Stereo16(Vec<[i16; 2]>),
}

impl SampleData {
    /// Number of frames (a stereo frame counts once).
    pub fn frame_count(&self) -> usize {
        match self {
            SampleData::Mono8(v) => v.len(),
            SampleData::Mono16(v) => v.len(),
            SampleData::Stereo8(v) => v.len(),
            SampleData::Stereo16(v) => v.len(),
        }
    }
}

// ---------------------------------------------------------------------------
// Canonical effect opcodes
// ---------------------------------------------------------------------------

/// Canonical effect opcodes stored in [`EffectCommand::op`].
///
/// `0x00..=0x0F` follow MOD / XM letter semantics, so those two formats can
/// store their effect letter directly. S3M and IT parsers must remap their
/// letter codes onto this table (IT `Axx` speed becomes [`SPEED_TEMPO`](effect::SPEED_TEMPO),
/// `Sxx` becomes [`SPECIAL`](effect::SPECIAL), and so on).
/// [`PATTERN_BREAK`](effect::PATTERN_BREAK) takes a binary-coded-decimal row
/// like MOD/XM `Dxx`; IT `Cxx` is hexadecimal and must be converted by the
/// parser.
pub mod effect {
    pub const ARPEGGIO: u8 = 0x0;
    pub const PORTA_UP: u8 = 0x1;
    pub const PORTA_DOWN: u8 = 0x2;
    pub const TONE_PORTA: u8 = 0x3;
    pub const VIBRATO: u8 = 0x4;
    pub const TONE_PORTA_VOL_SLIDE: u8 = 0x5;
    pub const VIBRATO_VOL_SLIDE: u8 = 0x6;
    pub const TREMOLO: u8 = 0x7;
    pub const SET_PAN: u8 = 0x8;
    pub const SAMPLE_OFFSET: u8 = 0x9;
    pub const VOLUME_SLIDE: u8 = 0xA;
    pub const POSITION_JUMP: u8 = 0xB;
    pub const SET_VOLUME: u8 = 0xC;
    pub const PATTERN_BREAK: u8 = 0xD;
    /// `E1x` fine porta up, `E2x` fine porta down, `E5x` finetune,
    /// `E6x` pattern loop, `E8x` pan, `E9x` retrigger, `EAx`/`EBx` fine
    /// volume slide, `ECx` note cut, `EDx` note delay, `EEx` pattern delay.
    pub const SPECIAL: u8 = 0xE;
    /// `Fxx`: `xx < 0x20` sets speed, otherwise tempo.
    pub const SPEED_TEMPO: u8 = 0xF;
    /// IT `J00`: repeat the arpeggio parameter from memory. Kept distinct
    /// from the default empty command (which has op 0 and param 0).
    pub const IT_ARPEGGIO_MEM: u8 = 0x7E;
    pub const TREMOR: u8 = 0x80;
    pub const RETRIG: u8 = 0x81;
    pub const GLOBAL_VOLUME: u8 = 0x82;
    pub const GLOBAL_VOL_SLIDE: u8 = 0x83;
    pub const CHANNEL_VOLUME: u8 = 0x84;
    pub const CHANNEL_VOL_SLIDE: u8 = 0x85;
    /// IT/S3M `Txx`: sets tempo, or slides tempo when `xx < 0x20`.
    pub const SET_TEMPO: u8 = 0x86;
    /// IT `Yxy`: panbrello speed/depth memory.
    pub const PANBRELLO: u8 = 0x87;
}

/// Canonical opcodes stored in [`VolumeCommand::op`] (XM volume column).
///
/// Parsers normalise the value: `SET_VOLUME` carries 0..=64, `SET_PAN`
/// carries 0..=255, slides carry 0..=15.
pub mod volume {
    pub const NONE: u8 = 0x00;
    pub const SET_VOLUME: u8 = 0x10;
    pub const VOLUME_SLIDE_DOWN: u8 = 0x20;
    pub const VOLUME_SLIDE_UP: u8 = 0x30;
    pub const FINE_VOLUME_SLIDE_DOWN: u8 = 0x40;
    pub const FINE_VOLUME_SLIDE_UP: u8 = 0x50;
    pub const VIBRATO_SPEED: u8 = 0x60;
    pub const VIBRATO_DEPTH: u8 = 0x70;
    pub const SET_PAN: u8 = 0x80;
    pub const PAN_SLIDE_LEFT: u8 = 0x90;
    pub const PAN_SLIDE_RIGHT: u8 = 0xA0;
    pub const TONE_PORTA: u8 = 0xB0;
}
