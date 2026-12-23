//! Owned, inspectable module AST for MOD / S3M / XM / IT / MPTM.
//!
//! [`formats`](crate::formats) builds these types from files, and
//! [`Player`](crate::Player) plays them; you can also build or edit a
//! [`Module`] by hand. Nothing here interprets playback: `EffectCommand` and `VolumeCommand` are raw `(op, param)` pairs
//! whose canonical opcodes are documented in [`effect`] and [`volume`].

use alloc::{string::String, vec::Vec};

/// Top-level representation of a parsed or constructed tracker module.
///
/// New fields may be added in minor releases, so outside this crate a
/// module is built from [`Module::default`] and then filled in:
///
/// ```
/// use mpt::module::{Module, Pattern, OrderEntry};
///
/// let mut module = Module::default();
/// module.title = "untitled".into();
/// module.patterns.push(Pattern::new(64, 4));
/// module.orders.push(OrderEntry::Pattern(0));
/// let player = mpt::Player::new(module, mpt::RenderConfig::default());
/// # let _ = player;
/// ```
///
/// [`Instrument`] and [`Sample`] work the same way.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Module {
    /// Song title.
    pub title: String,
    /// Song message / comment text.
    pub message: String,
    /// Source file format.
    pub format: ModuleFormat,
    /// Format- and tracker-specific playback behaviours to emulate.
    pub quirks: PlaybackQuirks,
    /// Initial speed in ticks per row.
    pub initial_speed: u16,
    /// Initial tempo in BPM.
    pub initial_tempo: u16,
    /// Initial global volume (0..=128).
    pub global_volume: u8,
    /// Mixing volume / sample pre-amp (0..=128).
    pub mix_volume: u8,
    /// Stereo panning separation (0..=128).
    pub panning_separation: u8,
    /// Uses linear frequency slides instead of Amiga period slides.
    pub linear_slides: bool,
    /// Initial per-channel settings, one entry per channel.
    pub channel_settings: Vec<ChannelSetting>,
    /// Order list: the sequence in which patterns are played.
    pub orders: Vec<OrderEntry>,
    /// Pattern data, indexed by [`OrderEntry::Pattern`].
    pub patterns: Vec<Pattern>,
    /// Instruments (XM / IT); empty for formats that use samples directly.
    pub instruments: Vec<Instrument>,
    /// Samples, referenced 1-based from cells or instrument note maps.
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

/// Tracker file format a [`Module`] was loaded from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ModuleFormat {
    /// ProTracker-style MOD.
    Mod,
    /// Scream Tracker 3 S3M.
    S3m,
    /// FastTracker 2 XM.
    Xm,
    /// Impulse Tracker IT.
    It,
}

/// Compatibility flags selecting tracker-specific playback behaviour.
///
/// Parsers set these from the file header and tracker version, mostly
/// mirroring libopenmpt's playback-behaviour flags.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[non_exhaustive]
pub struct PlaybackQuirks {
    /// kFT2PatternLoopWithJumps: FT2's pattern-loop behaviour when combined
    /// with position jumps or pattern breaks (XM).
    pub ft2_pattern_loop_bug: bool,
    /// kFT2Arpeggio: FT2's arpeggio behaviour (XM).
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
    /// ST3 shares one parameter memory between effects.
    pub s3m_shared_effect_memory: bool,
    /// ST3 fast volume slides: slides also apply on the first tick of a row.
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
    /// IT "Old Effects" header flag (0x0010).
    pub it_old_effects: bool,
    /// IT "Compatible Gxx" header flag (0x0020).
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
    /// ProTracker sample swapping: a new instrument without a note takes
    /// effect when the playing sample reaches its loop.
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

/// Initial state of one pattern channel.
#[derive(Debug, Clone, Copy)]
pub struct ChannelSetting {
    /// Initial panning (0..=255, 128 = centre).
    pub initial_pan: u8,
    /// Initial channel volume (0..=64).
    pub initial_volume: u8,
    /// Channel starts muted.
    pub muted: bool,
    /// Channel starts in surround mode.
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

/// One entry of the [`Module::orders`] list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OrderEntry {
    /// Play the pattern at this index in [`Module::patterns`].
    Pattern(u16),
    /// `+++` skip marker (IT / S3M): ignored during playback.
    Skip,
    /// `---` end-of-song marker.
    End,
}

// ---------------------------------------------------------------------------
// Patterns
// ---------------------------------------------------------------------------

/// A grid of [`Cell`]s, `rows` by `channels`.
#[derive(Debug, Clone)]
pub struct Pattern {
    /// Number of rows.
    pub rows: u16,
    /// Number of channels.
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

    /// Returns the cell at `row`/`channel`, or `None` if out of bounds.
    #[inline]
    pub fn cell(&self, row: u16, channel: u16) -> Option<&Cell> {
        let idx = (row as usize) * (self.channels as usize) + (channel as usize);
        self.cells.get(idx)
    }

    /// Returns the cell at `row`/`channel` mutably, or `None` if out of bounds.
    #[inline]
    pub fn cell_mut(&mut self, row: u16, channel: u16) -> Option<&mut Cell> {
        let idx = (row as usize) * (self.channels as usize) + (channel as usize);
        self.cells.get_mut(idx)
    }
}

/// One pattern cell: note, instrument, volume column and effect column.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Cell {
    /// Note event.
    pub note: Note,
    /// Instrument (or sample, for formats without instruments):
    /// 0 = none, 1..=255 = 1-based index.
    pub instrument: u8,
    /// Volume-column command.
    pub volume_cmd: VolumeCommand,
    /// Effect-column command.
    pub effect: EffectCommand,
}

/// Note column of a [`Cell`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Note {
    /// No note.
    #[default]
    None,
    /// MIDI-style note number: 0 = C-0, 60 = C-5, max 119 = B-9
    Pitch(u8),
    /// `===` key off (XM / IT).
    KeyOff,
    /// `^^^` note cut (IT / S3M).
    NoteCut,
    /// `~~~` note fade (IT).
    NoteFade,
}

/// Raw volume-column command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct VolumeCommand {
    /// Opcode, one of the constants in [`volume`].
    pub op: u8,
    /// Parameter value.
    pub param: u8,
}

/// Raw effect-column command.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct EffectCommand {
    /// Opcode: usually one of the constants in [`effect`]. Format-specific
    /// effects without a shared constant (such as XM extended effects, from
    /// 0x10) keep their raw parser code.
    pub op: u8,
    /// Parameter byte.
    pub param: u8,
}

// ---------------------------------------------------------------------------
// Instruments & envelopes
// ---------------------------------------------------------------------------

/// Resonant filter mode set by an instrument.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum InstrumentFilterMode {
    /// Leave the channel's current filter mode unchanged.
    #[default]
    Unchanged,
    /// Low-pass filter.
    LowPass,
    /// High-pass filter.
    HighPass,
}

/// An XM / IT instrument: sample mapping, envelopes and NNA settings.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Instrument {
    /// Instrument name.
    pub name: String,
    /// Volume fade-out speed after key off; 0 means no fade.
    pub fadeout: u16,
    /// Instrument global volume (0..=128).
    pub global_volume: u8,
    /// Default panning (0..=255), or `None` to keep the channel panning.
    pub default_pan: Option<u8>,
    /// IT instrument random pan swing (0..=64).
    pub pan_swing: u8,
    /// IT instrument random volume swing (0..=100).
    pub volume_swing: u8,
    /// New note action (IT).
    pub nna: NewNoteAction,
    /// Duplicate check type (IT).
    pub dct: DuplicateCheckType,
    /// Duplicate check action (IT).
    pub dca: DuplicateCheckAction,
    /// IT pitch-pan separation: how much the note pitch shifts panning.
    pub pitch_pan_separation: i8,
    /// IT pitch-pan centre note.
    pub pitch_pan_center: u8,
    /// Initial filter cutoff (0..=127), or `None` if not set.
    pub filter_cutoff: Option<u8>,
    /// Initial filter resonance (0..=127), or `None` if not set.
    pub filter_resonance: Option<u8>,
    /// Filter mode applied when the instrument plays.
    pub filter_mode: InstrumentFilterMode,
    /// Maps note index (0..120) -> (transposed_note, 1-based sample_index)
    pub note_sample_map: [(u8, u16); 120],
    /// Volume envelope.
    pub volume_envelope: Envelope,
    /// Panning envelope.
    pub panning_envelope: Envelope,
    /// Pitch envelope (or filter envelope when [`Envelope::is_filter`] is set).
    pub pitch_envelope: Envelope,
    /// Instrument auto-vibrato settings.
    pub auto_vibrato: AutoVibrato,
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
            auto_vibrato: AutoVibrato::default(),
        }
    }
}

/// A volume, panning or pitch envelope.
#[derive(Debug, Clone, Default)]
pub struct Envelope {
    /// Envelope is active.
    pub enabled: bool,
    /// Envelope carry (IT): a new note continues from the previous position.
    pub carry: bool,
    /// True when pitch envelope acts as IT filter cutoff envelope.
    pub is_filter: bool,
    /// Envelope points, in increasing tick order.
    pub nodes: Vec<EnvelopeNode>,
    /// Loop as inclusive `(start, end)` node indices.
    pub loop_range: Option<(u8, u8)>,
    /// Sustain loop as inclusive `(start, end)` node indices.
    pub sustain_range: Option<(u8, u8)>,
}

impl Envelope {
    /// Clamps the loop and sustain ranges to existing nodes, as libopenmpt
    /// does when it loads a module: each end is limited to the last node and
    /// each start to its end. An envelope without nodes has no ranges.
    pub fn sanitize(&mut self) {
        let Some(last) = self.nodes.len().checked_sub(1) else {
            self.loop_range = None;
            self.sustain_range = None;
            return;
        };
        let last = last.min(u8::MAX as usize) as u8;
        let clamp = |(start, end): (u8, u8)| {
            let end = end.min(last);
            (start.min(end), end)
        };
        self.loop_range = self.loop_range.map(clamp);
        self.sustain_range = self.sustain_range.map(clamp);
    }
}

/// One point of an [`Envelope`].
#[derive(Debug, Clone, Copy, Default)]
pub struct EnvelopeNode {
    /// Position in ticks from the envelope start.
    pub tick: u16,
    /// Value: 0..=64 for volume, -32..=32 for pan/pitch.
    pub value: i16,
}

/// IT new note action: what happens to the playing note when a new one starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum NewNoteAction {
    /// Cut the old note.
    #[default]
    Cut,
    /// Keep playing the old note in the background.
    Continue,
    /// Send key off to the old note.
    NoteOff,
    /// Fade out the old note.
    NoteFade,
}

/// IT duplicate check type: what makes a background note a duplicate.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DuplicateCheckType {
    /// No duplicate check.
    #[default]
    Off,
    /// Same note.
    Note,
    /// Same sample.
    Sample,
    /// Same instrument.
    Instrument,
}

/// IT duplicate check action: what to do with a duplicate note.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum DuplicateCheckAction {
    /// Cut the duplicate.
    #[default]
    Cut,
    /// Send key off to the duplicate.
    NoteOff,
    /// Fade out the duplicate.
    NoteFade,
}

/// Automatic vibrato applied to every note of a sample or instrument.
#[derive(Debug, Clone, Copy, Default)]
pub struct AutoVibrato {
    /// Waveform selector.
    pub waveform: u8,
    /// Sweep: how fast the depth ramps up after the note starts.
    pub sweep: u8,
    /// Vibrato depth.
    pub depth: u8,
    /// Vibrato speed.
    pub rate: u8,
}

// ---------------------------------------------------------------------------
// Samples
// ---------------------------------------------------------------------------

/// A sample: PCM data plus its playback defaults and loops.
#[derive(Debug, Clone)]
#[non_exhaustive]
pub struct Sample {
    /// Sample name.
    pub name: String,
    /// Original DOS file name (S3M / IT).
    pub filename: String,
    /// Default note volume (0..=64).
    pub default_volume: u8,
    /// Sample global volume (0..=64).
    pub global_volume: u8,
    /// Default panning (0..=255), or `None` to keep the channel panning.
    pub default_pan: Option<u8>,
    /// Base sample rate at C-5 in Hz (e.g. 8363).
    pub c5_speed: u32,
    /// XM semitone transpose.
    pub relative_note: i8,
    /// XM finetune (-128..=127).
    pub finetune: i8,
    /// Regular sample loop.
    pub loop_info: Option<SampleLoop>,
    /// Sustain loop, active until key off (IT).
    pub sustain_loop: Option<SampleLoop>,
    /// Sample auto-vibrato settings.
    pub auto_vibrato: AutoVibrato,
    /// S3M Adlib/OPL instrument patch (12 bytes from the sample header).
    pub adlib: Option<[u8; 12]>,
    /// PCM sample frames.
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

/// A loop region within a [`Sample`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleLoop {
    /// First frame of the loop.
    pub start: u32,
    /// Exclusive end frame of the loop.
    pub end: u32,
    /// Loop direction.
    pub mode: LoopMode,
}

/// Direction of a [`SampleLoop`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopMode {
    /// Jump back to the start at the end.
    Forward,
    /// Alternate forward and backward (bidirectional).
    PingPong,
}

/// Owned, uncompressed sample frames ready for direct inspection, editing, or resampling.
#[derive(Debug, Clone)]
pub enum SampleData {
    /// 8-bit signed mono.
    Mono8(Vec<i8>),
    /// 16-bit signed mono.
    Mono16(Vec<i16>),
    /// 8-bit signed stereo, `[left, right]` frames.
    Stereo8(Vec<[i8; 2]>),
    /// 16-bit signed stereo, `[left, right]` frames.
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
    /// `0xy`: arpeggio.
    pub const ARPEGGIO: u8 = 0x0;
    /// `1xx`: portamento up.
    pub const PORTA_UP: u8 = 0x1;
    /// `2xx`: portamento down.
    pub const PORTA_DOWN: u8 = 0x2;
    /// `3xx`: tone portamento towards the cell's note.
    pub const TONE_PORTA: u8 = 0x3;
    /// `4xy`: vibrato (speed `x`, depth `y`).
    pub const VIBRATO: u8 = 0x4;
    /// `5xy`: tone portamento plus volume slide.
    pub const TONE_PORTA_VOL_SLIDE: u8 = 0x5;
    /// `6xy`: vibrato plus volume slide.
    pub const VIBRATO_VOL_SLIDE: u8 = 0x6;
    /// `7xy`: tremolo (speed `x`, depth `y`).
    pub const TREMOLO: u8 = 0x7;
    /// `8xx`: set panning.
    pub const SET_PAN: u8 = 0x8;
    /// `9xx`: start the sample at offset `xx * 256`.
    pub const SAMPLE_OFFSET: u8 = 0x9;
    /// `Axy`: volume slide (up `x`, down `y`).
    pub const VOLUME_SLIDE: u8 = 0xA;
    /// `Bxx`: jump to order `xx`.
    pub const POSITION_JUMP: u8 = 0xB;
    /// `Cxx`: set volume.
    pub const SET_VOLUME: u8 = 0xC;
    /// `Dxx`: break to row `xx` (BCD) of the next pattern.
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
    /// S3M / IT `Ixy`: tremor.
    pub const TREMOR: u8 = 0x80;
    /// S3M / IT `Qxy`: retrigger with volume change.
    pub const RETRIG: u8 = 0x81;
    /// S3M / IT `Vxx`: set global volume.
    pub const GLOBAL_VOLUME: u8 = 0x82;
    /// S3M / IT `Wxy`: global volume slide.
    pub const GLOBAL_VOL_SLIDE: u8 = 0x83;
    /// S3M / IT `Mxx`: set channel volume.
    pub const CHANNEL_VOLUME: u8 = 0x84;
    /// S3M / IT `Nxy`: channel volume slide.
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
    /// Empty volume column.
    pub const NONE: u8 = 0x00;
    /// Set volume (0..=64).
    pub const SET_VOLUME: u8 = 0x10;
    /// Volume slide down.
    pub const VOLUME_SLIDE_DOWN: u8 = 0x20;
    /// Volume slide up.
    pub const VOLUME_SLIDE_UP: u8 = 0x30;
    /// Fine volume slide down (first tick only).
    pub const FINE_VOLUME_SLIDE_DOWN: u8 = 0x40;
    /// Fine volume slide up (first tick only).
    pub const FINE_VOLUME_SLIDE_UP: u8 = 0x50;
    /// Set vibrato speed.
    pub const VIBRATO_SPEED: u8 = 0x60;
    /// Vibrato with this depth.
    pub const VIBRATO_DEPTH: u8 = 0x70;
    /// Set panning (0..=255).
    pub const SET_PAN: u8 = 0x80;
    /// Panning slide left.
    pub const PAN_SLIDE_LEFT: u8 = 0x90;
    /// Panning slide right.
    pub const PAN_SLIDE_RIGHT: u8 = 0xA0;
    /// Tone portamento.
    pub const TONE_PORTA: u8 = 0xB0;
}
