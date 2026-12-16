use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use openmodplug_core::{
    effect as fx, volume as vol, Cell, ChannelSetting, Module, ModuleFormat, Note, OrderEntry,
    VolumeCommand,
};
use openmodplug_dsp::{interpolate, InterpolationMode, SincTable};

use crate::voice::{pan_gains, Reader, SampleFrames, Voice, VoiceEvent};

/// Portamento / vibrato resolution for non-MOD formats: `1/64` semitone per
/// unit matches XM's linear-period grid.
const PORTA_UNIT: f64 = 1.0 / 64.0;

/// ProTracker clock rate used with the Amiga period tables.
const PAL_CLOCK: f64 = 3_546_895.0;

/// ProTracker tuned periods, one row per finetune nibble (0..15), twelve
/// semitones per row. Octave 4 (C-5 in our numbering) is row entry / 4.
const TUNED_PERIODS: [u16; 192] = [
    1712, 1616, 1524, 1440, 1356, 1280, 1208, 1140, 1076, 1016, 960, 907, 1700, 1604, 1514, 1430,
    1348, 1274, 1202, 1134, 1070, 1010, 954, 900, 1688, 1592, 1504, 1418, 1340, 1264, 1194, 1126,
    1064, 1004, 948, 894, 1676, 1582, 1492, 1408, 1330, 1256, 1184, 1118, 1056, 996, 940, 888,
    1664, 1570, 1482, 1398, 1320, 1246, 1176, 1110, 1048, 990, 934, 882, 1652, 1558, 1472, 1388,
    1310, 1238, 1168, 1102, 1040, 982, 926, 874, 1640, 1548, 1460, 1378, 1302, 1228, 1160, 1094,
    1032, 974, 920, 868, 1628, 1536, 1450, 1368, 1292, 1220, 1150, 1086, 1026, 968, 914, 862, 1814,
    1712, 1616, 1524, 1440, 1356, 1280, 1208, 1140, 1076, 1016, 960, 1800, 1700, 1604, 1514, 1430,
    1350, 1272, 1202, 1134, 1070, 1010, 954, 1788, 1688, 1592, 1504, 1418, 1340, 1264, 1194, 1126,
    1064, 1004, 948, 1774, 1676, 1582, 1492, 1408, 1330, 1256, 1184, 1118, 1056, 996, 940, 1762,
    1664, 1570, 1482, 1398, 1320, 1246, 1176, 1110, 1048, 988, 934, 1750, 1652, 1558, 1472, 1388,
    1310, 1238, 1168, 1102, 1040, 982, 926, 1736, 1640, 1548, 1460, 1378, 1302, 1228, 1160, 1094,
    1032, 974, 920, 1724, 1628, 1536, 1450, 1368, 1292, 1220, 1150, 1086, 1026, 968, 914,
];

/// OpenMPT's plain ProTracker period table (seven octaves). For finetune 0
/// GetPeriodFromNote returns `ProTrackerPeriodTable[note - 24] << 2`.
const PROTRACKER_PERIODS: [u16; 84] = [
    3424, 3232, 3048, 2880, 2712, 2560, 2416, 2280, 2152, 2032, 1920, 1812, 1712, 1616, 1524, 1440,
    1356, 1280, 1208, 1140, 1076, 1016, 960, 907, 856, 808, 762, 720, 678, 640, 604, 570, 538, 508,
    480, 453, 428, 404, 381, 360, 339, 320, 302, 285, 269, 254, 240, 226, 214, 202, 190, 180, 170,
    160, 151, 143, 135, 127, 120, 113, 107, 101, 95, 90, 85, 80, 75, 71, 67, 63, 60, 56, 53, 50,
    47, 45, 42, 40, 37, 35, 33, 31, 30, 28,
];

/// OpenMPT's MOD sine vibrato/tremolo table (64 entries, signed).
const MOD_SINUS: [i8; 64] = [
    0, 12, 25, 37, 49, 60, 71, 81, 90, 98, 106, 112, 117, 122, 125, 126, 127, 126, 125, 122, 117,
    112, 106, 98, 90, 81, 71, 60, 49, 37, 25, 12, 0, -12, -25, -37, -49, -60, -71, -81, -90, -98,
    -106, -112, -117, -122, -125, -126, -127, -126, -125, -122, -117, -112, -106, -98, -90, -81,
    -71, -60, -49, -37, -25, -12,
];

/// ProTracker period in OpenMPT's period-4 units for a MIDI note (C-5 = 60)
/// and finetune nibble 0..15.
fn pt_period_from_note(note: u8, finetune: u8) -> f64 {
    let note_u = note as u32;
    let ft = finetune & 15;
    if ft == 0 && (24..108).contains(&note_u) {
        return (PROTRACKER_PERIODS[(note_u - 24) as usize] as u32 * 4) as f64;
    }
    let semi = (note_u % 12) as usize;
    let table = TUNED_PERIODS[(ft as usize) * 12 + semi] as u32;
    (((table << 5) >> (note_u / 12)) as f64).max(1.0)
}

/// Closest note for a ProTracker period (period-4 units) and finetune.
fn pt_note_from_period(period: f64, finetune: u8) -> u8 {
    let mut best = 48u8;
    let mut best_diff = f64::INFINITY;
    for note in 0..=119u8 {
        let diff = (pt_period_from_note(note, finetune) - period).abs();
        if diff < best_diff {
            best_diff = diff;
            best = note;
        }
    }
    best
}

/// Sample increment for a ProTracker period, using the same fixed-point
/// truncation as libopenmpt (frequency has four fractional bits, then the
/// increment is quantized to 32 fractional bits).
fn pt_step(period: f64, rate: f64) -> f64 {
    if !period.is_finite() || period <= 0.0 || rate <= 0.0 {
        return 0.0;
    }
    let p = period as u64;
    let freq_fixed = ((PAL_CLOCK as u64 * 4 * 16) / p.max(1)).max(1);
    let ratio = (freq_fixed << 32) / ((rate as u64) << 4);
    ratio as f64 / 4_294_967_296.0
}

/// Amiga period limits (period-4 units) for a ProTracker finetune.
fn pt_period_limits(finetune: u8) -> (f64, f64) {
    let offset = (finetune as usize & 15) * 12;
    let low = ((TUNED_PERIODS[offset + 11] as i32 / 2).max(113 * 4)) as f64;
    let high = (TUNED_PERIODS[offset] as i32 * 2) as f64;
    (low, high)
}

fn sample_finetune_nibble(sample: &openmodplug_core::Sample) -> u8 {
    (((sample.finetune as i32) / 16) & 0x0F) as u8
}

#[derive(Debug, Clone, Copy)]
pub struct RenderConfig {
    pub sample_rate: f64,
    pub interpolation: InterpolationMode,
    /// Micro-fade length in output frames for note starts, cuts and abrupt
    /// volume/pan jumps. 0 disables ramping.
    pub ramp_frames: u32,
    /// 0 = mono, 128 = full stereo. `None` keeps the module's
    /// `panning_separation`.
    pub stereo_separation: Option<u8>,
}

impl Default for RenderConfig {
    fn default() -> Self {
        Self {
            sample_rate: 48_000.0,
            interpolation: InterpolationMode::WindowedSinc8,
            ramp_frames: 32,
            stereo_separation: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    pub order: usize,
    pub row: u16,
    pub tick: u16,
}

struct Channel {
    voice: Voice,
    instrument: u8,
    /// Selected sample index (0-based) for MOD playback.
    sample: Option<usize>,
    /// Last pitched note on this channel (MIDI numbering, 0 = none).
    note: u8,
    /// ProTracker period in OpenMPT's period-4 units (base pitch, without
    /// arpeggio or vibrato).
    mod_period: f64,
    /// ProTracker raw finetune nibble (0..15).
    mod_finetune: u8,
    /// Pending sample swap instrument (1-based, 0 = none).
    new_instrument: u8,
    /// Note from an out-of-range note delay, used on the next row.
    carry_note: Option<u8>,
    /// Second-tick tempo change memory (ProTracker).
    deferred_tempo: Option<u16>,
    /// Base pitch in semitones relative to the sample's C-5 rate for non-MOD,
    /// or extra pitch offset.
    pitch: f64,
    volume: u8, // 0..=64
    pan: u8,    // 0..=255
    effect: u8,
    param: u8,
    row_has_note: bool,
    porta_up: u8,
    porta_down: u8,
    porta_speed: u8,
    porta_target: Option<f64>,
    porta_target_period: Option<f64>,
    vol_slide: u8,
    vib_speed: u8,
    vib_depth: u8,
    vib_pos: u8,
    trm_speed: u8,
    trm_depth: u8,
    trm_pos: u8,
    tremolo_delta: i16,
    offset_memory: u32,
    cut_tick: Option<u16>,
    vol_col_op: u8,
    vol_col_param: u8,
    loop_start: u16,
    loop_count: u8,
}

impl Channel {
    fn new(setting: &ChannelSetting) -> Self {
        Self {
            voice: Voice::new(),
            instrument: 0,
            sample: None,
            note: 0,
            mod_period: 0.0,
            mod_finetune: 0,
            new_instrument: 0,
            carry_note: None,
            deferred_tempo: None,
            pitch: 0.0,
            volume: if setting.muted {
                0
            } else {
                setting.initial_volume.min(64)
            },
            pan: setting.initial_pan,
            effect: 0,
            param: 0,
            row_has_note: false,
            porta_up: 0,
            porta_down: 0,
            porta_speed: 0,
            porta_target: None,
            porta_target_period: None,
            vol_slide: 0,
            vib_speed: 0,
            vib_depth: 0,
            vib_pos: 0,
            trm_speed: 0,
            trm_depth: 0,
            trm_pos: 0,
            tremolo_delta: 0,
            offset_memory: 0,
            cut_tick: None,
            vol_col_op: 0,
            vol_col_param: 0,
            loop_start: 0,
            loop_count: 0,
        }
    }
}

pub struct Player {
    module: Module,
    config: RenderConfig,
    table: SincTable,
    bank: Vec<SampleFrames>,
    channels: Vec<Channel>,
    /// Row copy so row processing can borrow `self` mutably.
    scratch: Vec<Cell>,
    speed: u16,
    tempo: u16,
    order: usize,
    row: u16,
    tick: u16,
    row_ticks: u16,
    pattern_index: usize,
    pattern_delay: u8,
    song_ended: bool,
    fade_remaining: f64,
    fade_total: f64,
    pending_jump: Option<u16>,
    pending_break: Option<u16>,
    pending_loop: Option<u16>,
    frames_until_tick: f64,
    started: bool,
    finished: bool,
    master: f32,
    separation: f32,
    visited: BTreeSet<(usize, u16)>,
    loop_states: BTreeMap<(usize, u16), Vec<u32>>,
}

impl Player {
    pub fn new(module: Module, config: RenderConfig) -> Self {
        let one_shot = module.quirks.mod_one_shot_loops;
        let bank: Vec<SampleFrames> = module
            .samples
            .iter()
            .map(|sample| SampleFrames::from_sample(sample, one_shot))
            .collect();

        let nch = module.channel_settings.len().max(
            module
                .patterns
                .iter()
                .map(|p| p.channels as usize)
                .max()
                .unwrap_or(0),
        );
        let mut channels = Vec::with_capacity(nch);
        for i in 0..nch {
            let setting = module.channel_settings.get(i).copied().unwrap_or_default();
            channels.push(Channel::new(&setting));
        }

        // libopenmpt scales by 128 / channels (clamped to 32..128) to leave
        // headroom for all channels. Use the same pre-amp so the mix level
        // matches the reference.
        let preamp = (256 / nch.max(1)).clamp(32, 128) as f32 / 128.0;
        let master =
            preamp * module.global_volume as f32 / 128.0 * module.mix_volume as f32 / 128.0;
        let separation = config
            .stereo_separation
            .unwrap_or(module.panning_separation)
            .min(128) as f32
            / 128.0;

        let fade_total = (config.sample_rate * 0.1).max(1.0);
        let mut player = Self {
            speed: module.initial_speed.max(1),
            tempo: module.initial_tempo.clamp(32, 255),
            module,
            config,
            table: SincTable::new(),
            bank,
            channels,
            scratch: Vec::new(),
            order: 0,
            row: 0,
            tick: 0,
            row_ticks: 0,
            pattern_index: 0,
            pattern_delay: 0,
            song_ended: false,
            fade_remaining: 0.0,
            fade_total,
            pending_jump: None,
            pending_break: None,
            pending_loop: None,
            frames_until_tick: 0.0,
            started: false,
            finished: false,
            master,
            separation,
            visited: BTreeSet::new(),
            loop_states: BTreeMap::new(),
        };
        player.seek_start();
        player
    }

    pub fn module(&self) -> &Module {
        &self.module
    }

    pub fn config(&self) -> RenderConfig {
        self.config
    }

    pub fn position(&self) -> Position {
        Position {
            order: self.order,
            row: self.row,
            tick: self.tick,
        }
    }

    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Renders interleaved stereo `f32` frames into `out`. A trailing odd
    /// sample is left untouched. Silence is written once the song ended.
    pub fn render(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        for i in 0..frames {
            if self.song_ended {
                if self.fade_remaining > 0.0 {
                    let (left, right) = self.mix_frame();
                    let gain = (self.fade_remaining / self.fade_total) as f32;
                    out[i * 2] = left * gain;
                    out[i * 2 + 1] = right * gain;
                    self.fade_remaining -= 1.0;
                } else {
                    self.finished = true;
                    out[i * 2] = 0.0;
                    out[i * 2 + 1] = 0.0;
                }
                continue;
            }
            if self.frames_until_tick <= 0.0 {
                if self.started {
                    self.end_tick();
                }
                if self.song_ended {
                    if self.fade_remaining > 0.0 {
                        let (left, right) = self.mix_frame();
                        let gain = (self.fade_remaining / self.fade_total) as f32;
                        out[i * 2] = left * gain;
                        out[i * 2 + 1] = right * gain;
                        self.fade_remaining -= 1.0;
                    } else {
                        self.finished = true;
                    }
                    continue;
                }
                self.begin_tick();
                self.started = true;
                self.frames_until_tick += self.tick_frames();
            }
            let (left, right) = self.mix_frame();
            out[i * 2] = left;
            out[i * 2 + 1] = right;
            self.frames_until_tick -= 1.0;
        }
    }

    /// Length of one tick in output frames (2.5 seconds per beat / tempo),
    /// truncated to whole frames like libopenmpt's classic tempo mode.
    fn tick_frames(&self) -> f64 {
        (((self.config.sample_rate as u64) * 5 / (2 * self.tempo as u64)).max(1)) as f64
    }

    fn seek_start(&mut self) {
        let mut order = 0;
        loop {
            match self.module.orders.get(order) {
                Some(OrderEntry::Pattern(p)) if (*p as usize) < self.module.patterns.len() => {
                    self.order = order;
                    self.pattern_index = *p as usize;
                    self.check_loop();
                    return;
                }
                Some(OrderEntry::Skip) => order += 1,
                _ => {
                    self.finished = true;
                    return;
                }
            }
        }
    }

    // -- tick loop ----------------------------------------------------------

    fn begin_tick(&mut self) {
        if self.finished {
            return;
        }
        if self.tick == 0 {
            self.process_row();
            self.row_ticks = self.speed * (self.pattern_delay as u16 + 1);
            if self.row_ticks == 0 {
                self.row_ticks = 1;
            }
        } else {
            self.process_tick(self.tick);
        }
    }

    fn end_tick(&mut self) {
        if self.finished {
            return;
        }
        if self.tick + 1 >= self.row_ticks {
            self.tick = 0;
            self.advance_row();
        } else {
            self.tick += 1;
        }
    }

    fn advance_row(&mut self) {
        if self.speed == 1 {
            let mut tempo = None;
            for channel in &mut self.channels {
                if let Some(t) = channel.deferred_tempo.take() {
                    tempo = Some(t);
                }
            }
            if let Some(t) = tempo {
                self.tempo = t;
            }
        }
        for channel in &mut self.channels {
            channel.cut_tick = None;
            channel.deferred_tempo = None;
        }

        let jump = self.pending_jump.take();
        let brk = self.pending_break.take();
        let pattern_loop = self.pending_loop.take();

        let mut order = self.order;
        let mut row = self.row as u32 + 1;
        let mut transition = false;
        if let Some(r) = pattern_loop {
            row = r as u32;
            transition = true;
        } else if let Some(o) = jump {
            order = o as usize;
            row = brk.unwrap_or(0) as u32;
            transition = true;
        } else if let Some(r) = brk {
            order += 1;
            row = r as u32;
            transition = true;
        }
        if transition && self.pattern_delay > 0 {
            row += 1;
        }
        if transition && (jump.is_some() || brk.is_some()) && order >= self.song_len() {
            order = 0;
        }

        loop {
            match self.module.orders.get(order).copied() {
                Some(OrderEntry::Pattern(p)) => {
                    let idx = p as usize;
                    match self.module.patterns.get(idx) {
                        Some(pat) if pat.rows > 0 && row < pat.rows as u32 => {
                            self.order = order;
                            self.row = row as u16;
                            self.pattern_index = idx;
                            self.check_loop();
                            return;
                        }
                        _ => {
                            order += 1;
                            row = 0;
                        }
                    }
                }
                Some(OrderEntry::Skip) => {
                    order += 1;
                    row = 0;
                }
                _ => {
                    self.finish();
                    return;
                }
            }
        }
    }

    /// Number of playable orders, not counting the trailing `End` marker.
    fn song_len(&self) -> usize {
        self.module
            .orders
            .iter()
            .position(|entry| *entry == OrderEntry::End)
            .unwrap_or(self.module.orders.len())
    }

    /// Records the row the sequencer just moved to. A repeat visit with the
    /// same per-channel pattern-loop counters means the song has looped, so
    /// playback ends here instead of running forever.
    fn check_loop(&mut self) {
        let mut hash: u32 = 0x811c_9dc5;
        let mut loops = false;
        for (ch, channel) in self.channels.iter().enumerate() {
            if channel.loop_count != 0 {
                loops = true;
                hash = (hash ^ ch as u32).wrapping_mul(0x0100_0193);
                hash = (hash ^ channel.loop_count as u32).wrapping_mul(0x0100_0193);
            }
        }
        let state = if loops { hash } else { 0 };
        let key = (self.order, self.row);
        let seen = self.loop_states.get(&key);
        let had_loops = seen.is_some_and(|s| !s.is_empty());
        if (had_loops && seen.is_some_and(|s| s.contains(&state)))
            || (!had_loops && !loops && self.visited.contains(&key))
        {
            self.finish();
            return;
        }
        if had_loops || loops {
            let states = self.loop_states.entry(key).or_default();
            if !had_loops && self.visited.contains(&key) {
                states.push(0);
            }
            states.push(state);
        }
        self.visited.insert(key);
    }

    fn finish(&mut self) {
        if self.song_ended {
            return;
        }
        // libopenmpt fades the last channels linearly over 100 ms after the
        // song ends. Match that tail so the comparison sees the same ending.
        self.song_ended = true;
        self.fade_remaining = self.fade_total;
        if self.config.ramp_frames > 0 {
            for channel in &mut self.channels {
                channel.voice.release(self.config.ramp_frames);
            }
        }
    }

    // -- row / tick processing ---------------------------------------------

    fn is_mod(&self) -> bool {
        matches!(self.module.format, ModuleFormat::Mod)
    }

    fn instrument_mode(&self) -> bool {
        !self.module.instruments.is_empty()
            && matches!(self.module.format, ModuleFormat::Xm | ModuleFormat::It)
    }

    fn cycle_tick(&self, tick: u16) -> u16 {
        if self.speed > 0 {
            tick % self.speed
        } else {
            0
        }
    }

    fn process_row(&mut self) {
        self.pattern_delay = 0;

        let (row, channels) = match self.module.patterns.get(self.pattern_index) {
            Some(pattern) => (self.row, pattern.channels.min(self.channels.len() as u16)),
            None => return,
        };

        self.scratch.clear();
        let pattern = &self.module.patterns[self.pattern_index];
        for ch in 0..channels {
            self.scratch
                .push(pattern.cell(row, ch).copied().unwrap_or_default());
        }
        while self.scratch.len() < self.channels.len() {
            self.scratch.push(Cell::default());
        }

        // Carry over notes from out-of-range ProTracker note delays when the
        // new row has no note of its own.
        for ch in 0..self.channels.len() {
            let cell = self.scratch[ch];
            let channel = &mut self.channels[ch];
            channel.tremolo_delta = 0;
            if let Some(note) = channel.carry_note.take() {
                if !matches!(cell.note, Note::Pitch(_)) {
                    let period = pt_period_from_note(note, channel.mod_finetune);
                    channel.mod_period = period;
                    channel.note = note;
                }
            }
        }

        for ch in 0..self.channels.len() {
            let cell = self.scratch[ch];
            self.process_cell(ch, cell);
        }

        for ch in 0..self.channels.len() {
            self.tick_effects(ch, 0);
        }
    }

    fn process_tick(&mut self, tick: u16) {
        let cyc = self.cycle_tick(tick);
        if cyc == 0 && tick > 0 {
            // Pattern delay repetition: fine slides and effect memory run
            // again on each repetition's first tick.
            for ch in 0..self.channels.len() {
                let cell = self.scratch[ch];
                self.repeat_first_tick_effects(ch, cell);
            }
        }

        // Delayed notes fire on their tick (and on every pattern-delay
        // repetition's tick).
        for ch in 0..self.channels.len() {
            let cell = self.scratch[ch];
            if let Note::Pitch(note) = cell.note {
                if cell.effect.op == fx::SPECIAL && (cell.effect.param >> 4) == 0x0D {
                    let delay = (cell.effect.param & 0x0F) as u16;
                    if delay > 0 && delay < self.speed && cyc == delay {
                        self.trigger_delayed_note(ch, note, cell.instrument);
                    }
                }
            }
        }

        for ch in 0..self.channels.len() {
            if self.channels[ch].cut_tick == Some(cyc) {
                self.channels[ch].cut_tick = None;
                let ramp = self.config.ramp_frames;
                self.channels[ch].voice.release(ramp);
            }
        }

        // ProTracker tempo changes take effect on the second tick.
        if self.module.quirks.mod_pt_mode && cyc == 1 {
            for channel in &self.channels {
                if let Some(tempo) = channel.deferred_tempo {
                    self.tempo = tempo;
                }
            }
        }

        for ch in 0..self.channels.len() {
            self.tick_effects(ch, cyc);
        }
    }

    /// Re-applies first-tick-only fine slides on pattern-delay repeats.
    fn repeat_first_tick_effects(&mut self, ch: usize, cell: Cell) {
        if cell.effect.op != fx::SPECIAL {
            return;
        }
        let sub = cell.effect.param >> 4;
        let x = (cell.effect.param & 0x0F) as f64;
        match sub {
            0x1 if x > 0.0 => {
                self.channels[ch].mod_period -= x * 4.0;
            }
            0x2 if x > 0.0 => {
                self.channels[ch].mod_period += x * 4.0;
            }
            0xA => {
                let v = self.channels[ch].volume as u16 + x as u16;
                self.channels[ch].volume = v.min(64) as u8;
            }
            0xB => {
                self.channels[ch].volume = self.channels[ch].volume.saturating_sub(x as u8);
            }
            _ => {}
        }
    }

    fn delay_of(cell: &Cell) -> u16 {
        if cell.effect.op == fx::SPECIAL
            && (cell.effect.param >> 4) == 0x0D
            && (cell.effect.param & 0x0F) > 0
            && matches!(cell.note, Note::Pitch(_))
        {
            (cell.effect.param & 0x0F) as u16
        } else {
            0
        }
    }

    fn process_cell(&mut self, ch: usize, cell: Cell) {
        let delay = Self::delay_of(&cell);
        let has_note = matches!(cell.note, Note::Pitch(_));
        let is_porta = matches!(cell.effect.op, fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE);
        self.channels[ch].row_has_note = has_note;
        self.channels[ch].effect = cell.effect.op;
        self.channels[ch].param = cell.effect.param;

        if has_note && delay > 0 {
            if delay >= self.speed {
                // The delay never arrives within this row; remember the note
                // so it can carry to the next row like ProTracker does.
                if let Note::Pitch(note) = cell.note {
                    self.channels[ch].carry_note = Some(note);
                }
            }
            if cell.instrument != 0 {
                // ProTracker loads instrument settings immediately even when
                // the note itself is delayed.
                self.load_instrument_pt(ch, cell.instrument, true);
            }
        } else if has_note {
            if let Note::Pitch(note) = cell.note {
                if is_porta {
                    self.porta_target_note(ch, note, cell.instrument);
                } else {
                    let offset = if cell.effect.op == fx::SAMPLE_OFFSET {
                        let p = cell.effect.param;
                        let channel = &mut self.channels[ch];
                        if p != 0 {
                            channel.offset_memory = (p as u32) << 8;
                        }
                        if p != 0 {
                            (p as u32) << 8
                        } else {
                            channel.offset_memory
                        }
                    } else {
                        0
                    };
                    self.trigger_note(ch, note, cell.instrument, offset);
                }
            }
        } else if cell.instrument != 0 {
            self.instrument_without_note(ch, cell.instrument);
        }

        self.apply_volume_command(ch, cell.volume_cmd);
        self.apply_effect_tick0(ch, cell);
    }

    fn trigger_delayed_note(&mut self, ch: usize, note: u8, instrument: u8) {
        // Instrument settings (volume, finetune, pending sample pointer) were
        // loaded on tick 0. The delayed note starts the pitch/sample then.
        self.trigger_note(ch, note, instrument, 0);
    }

    fn load_instrument_pt(&mut self, ch: usize, instrument: u8, delayed: bool) {
        let Some(sample) = self.module.samples.get(instrument as usize - 1).cloned() else {
            return;
        };
        let sample_idx = instrument as usize - 1;
        let rate = self.config.sample_rate;
        let swap_on_loop = self.module.quirks.pt_swap_on_loop;
        if !swap_on_loop {
            let channel = &mut self.channels[ch];
            channel.instrument = instrument;
            channel.volume = sample.default_volume.min(64);
            channel.mod_finetune = sample_finetune_nibble(&sample);
            channel.sample = Some(sample_idx);
            channel.new_instrument = 0;
            return;
        }
        if delayed {
            // ProTracker loads volume, finetune and the pending sample
            // pointer on tick 0 when a playing channel gets a delayed note.
            let channel = &mut self.channels[ch];
            channel.instrument = instrument;
            channel.volume = sample.default_volume.min(64);
            channel.mod_finetune = sample_finetune_nibble(&sample);
            channel.new_instrument = instrument;
            return;
        }
        let old_active = self.channels[ch].voice.active;
        let old_has_data = self.channels[ch]
            .sample
            .map(|s| self.bank.get(s).is_some_and(|m| !m.left.is_empty()))
            .unwrap_or(false);
        let keep_instr = !old_active && !old_has_data;
        if keep_instr {
            // OpenMPT's keepInstr path: InstrumentChange runs immediately.
            let channel = &mut self.channels[ch];
            channel.instrument = instrument;
            channel.volume = sample.default_volume.min(64);
            channel.mod_finetune = sample_finetune_nibble(&sample);
            channel.sample = Some(sample_idx);
            channel.new_instrument = 0;
            let has_data = self
                .bank
                .get(sample_idx)
                .is_some_and(|m| !m.left.is_empty());
            let period = channel.mod_period;
            if has_data && period > 0.0 {
                let meta = &self.bank[sample_idx];
                channel.voice.start(sample_idx, meta, 0.0, 0, rate, 1.0);
                channel.voice.step = pt_step(period, rate);
            } else {
                // A lone instrument number only selects the sample; without
                // a note or period the channel stays silent.
                channel.voice.active = false;
            }
        } else {
            // InstrumentChange is skipped for a lone instrument number while
            // a sample is playing (or stopped with data): only the volume is
            // recalled and the sample pointer swap is deferred.
            let channel = &mut self.channels[ch];
            channel.volume = sample.default_volume.min(64);
            if channel.sample != Some(sample_idx) {
                channel.new_instrument = instrument;
            }
        }
    }

    fn instrument_without_note(&mut self, ch: usize, instrument: u8) {
        if self.is_mod() {
            self.load_instrument_pt(ch, instrument, false);
            return;
        }
        self.channels[ch].instrument = instrument;
        if !self.instrument_mode() {
            if let Some(sample) = self.module.samples.get(instrument as usize - 1) {
                self.channels[ch].volume = sample.default_volume.min(64);
            }
        }
    }

    fn trigger_note(&mut self, ch: usize, note: u8, instrument: u8, offset: u32) {
        if self.is_mod() {
            self.trigger_note_mod(ch, note, instrument, offset);
            return;
        }
        let note = note.min(119);
        let inst = if instrument != 0 {
            instrument
        } else {
            self.channels[ch].instrument
        };
        if instrument != 0 {
            self.channels[ch].instrument = instrument;
        }
        let Some((sample, semis, gain_scale)) = self.resolve_note(inst, note) else {
            return;
        };

        if let Some(pan) = self.bank[sample].pan {
            self.channels[ch].pan = pan;
        }
        if instrument != 0 {
            self.channels[ch].volume = self.module.samples[sample].default_volume.min(64);
        }
        let rate = self.config.sample_rate;
        let meta = &self.bank[sample];
        let channel = &mut self.channels[ch];
        channel.pitch = semis;
        channel.porta_target = None;
        channel
            .voice
            .start(sample, meta, semis, offset, rate, gain_scale);
        self.sync_voice(ch);
    }

    fn trigger_note_mod(&mut self, ch: usize, note: u8, instrument: u8, offset: u32) {
        let note = note.min(119);
        if instrument == 0 && self.channels[ch].new_instrument != 0 {
            // A note without an instrument picks up a pending sample swap
            // from an earlier lone instrument number.
            let pending = self.channels[ch].new_instrument;
            if let Some(sample) = self.module.samples.get(pending as usize - 1).cloned() {
                let channel = &mut self.channels[ch];
                channel.instrument = pending;
                channel.sample = Some(pending as usize - 1);
                channel.new_instrument = 0;
                channel.volume = sample.default_volume.min(64);
                channel.mod_finetune = sample_finetune_nibble(&sample);
            }
        }
        if instrument != 0 {
            let Some(sample) = self.module.samples.get(instrument as usize - 1).cloned() else {
                return;
            };
            let sample_idx = instrument as usize - 1;
            let channel = &mut self.channels[ch];
            channel.instrument = instrument;
            channel.sample = Some(sample_idx);
            channel.new_instrument = 0;
            channel.volume = sample.default_volume.min(64);
            channel.mod_finetune = sample_finetune_nibble(&sample);
        }
        let Some(sample_idx) = self.channels[ch].sample else {
            return;
        };
        if sample_idx >= self.module.samples.len() {
            return;
        }
        let rate = self.config.sample_rate;
        let finetune = self.channels[ch].mod_finetune;
        let period = pt_period_from_note(note, finetune);
        let meta = &self.bank[sample_idx];
        {
            let channel = &mut self.channels[ch];
            channel.mod_period = period;
            channel.note = note;
            channel.vib_pos = 0;
            channel.trm_pos = 0;
            channel.tremolo_delta = 0;
            channel
                .voice
                .start(sample_idx, meta, 0.0, offset, rate, 1.0);
            if channel.voice.active {
                channel.voice.step = pt_step(period, rate);
            }
        }
        self.sync_voice(ch);
    }

    fn porta_target_note(&mut self, ch: usize, note: u8, instrument: u8) {
        if self.is_mod() {
            let note = note.min(119);
            let rate = self.config.sample_rate;
            let newly_stopped = !self.channels[ch].voice.active;
            if instrument != 0 {
                let Some(sample) = self.module.samples.get(instrument as usize - 1).cloned() else {
                    return;
                };
                let sample_idx = instrument as usize - 1;
                let swap_on_loop = self.module.quirks.pt_swap_on_loop;
                let restart_period = self.channels[ch].mod_period;
                let mut restart = false;
                {
                    let channel = &mut self.channels[ch];
                    channel.instrument = instrument;
                    channel.volume = sample.default_volume.min(64);
                    channel.mod_finetune = sample_finetune_nibble(&sample);
                    if newly_stopped {
                        // NoteChange switches samples immediately when the
                        // previous sample has already stopped (PortaSwapPT).
                        channel.sample = Some(sample_idx);
                        channel.new_instrument = 0;
                        restart = true;
                    } else if channel.sample != Some(sample_idx) {
                        if swap_on_loop {
                            channel.new_instrument = instrument;
                        } else {
                            channel.sample = Some(sample_idx);
                        }
                    }
                }
                if restart {
                    let has_data = !self.bank[sample_idx].left.is_empty();
                    let period = restart_period;
                    let meta = &self.bank[sample_idx];
                    let channel = &mut self.channels[ch];
                    if has_data && period > 0.0 {
                        channel.voice.start(sample_idx, meta, 0.0, 0, rate, 1.0);
                        channel.voice.step = pt_step(period, rate);
                    } else {
                        channel.voice.active = false;
                    }
                }
            } else if newly_stopped {
                // Tone portamento without instrument on a stopped channel
                // restarts the current sample from position 0.
                let sample_idx = self.channels[ch].sample;
                let period = self.channels[ch].mod_period;
                if let Some(sample_idx) = sample_idx {
                    if sample_idx < self.module.samples.len()
                        && !self.bank[sample_idx].left.is_empty()
                        && period > 0.0
                    {
                        let meta = &self.bank[sample_idx];
                        let channel = &mut self.channels[ch];
                        channel.new_instrument = 0;
                        channel.voice.start(sample_idx, meta, 0.0, 0, rate, 1.0);
                        channel.voice.step = pt_step(period, rate);
                    }
                }
            }
            let finetune = self.channels[ch].mod_finetune;
            let target = pt_period_from_note(note, finetune);
            let channel = &mut self.channels[ch];
            channel.porta_target_period = Some(target);
            channel.note = note;
            return;
        }

        let inst = if instrument != 0 {
            instrument
        } else {
            self.channels[ch].instrument
        };
        if instrument != 0 {
            self.channels[ch].instrument = instrument;
        }
        if let Some((_, semis, _)) = self.resolve_note(inst, note.min(119)) {
            let channel = &mut self.channels[ch];
            channel.porta_target = Some(semis);
        }
    }

    /// Maps a 1-based instrument (or sample, in sample mode) and a note onto a
    /// 0-based sample index plus its pitch offset in semitones.
    fn resolve_note(&self, instrument: u8, note: u8) -> Option<(usize, f64, f32)> {
        if instrument == 0 {
            return None;
        }
        let (sample, mapped, gain_scale) = if self.instrument_mode() {
            let instr = self.module.instruments.get(instrument as usize - 1)?;
            let (mapped, sample) = instr.note_sample_map[(note as usize).min(119)];
            if sample == 0 {
                return None;
            }
            (
                sample as usize - 1,
                mapped,
                instr.global_volume as f32 / 128.0,
            )
        } else {
            (instrument as usize - 1, note, 1.0)
        };
        let meta = self.bank.get(sample)?;
        let semis = (mapped as f64 - 60.0) + meta.relative_note + meta.finetune;
        Some((sample, semis, gain_scale))
    }

    fn apply_volume_command(&mut self, ch: usize, cmd: VolumeCommand) {
        let (op, param) = (cmd.op, cmd.param);
        self.channels[ch].vol_col_op = op;
        self.channels[ch].vol_col_param = param;
        match op {
            vol::SET_VOLUME => self.channels[ch].volume = param.min(64),
            vol::SET_PAN => self.channels[ch].pan = param,
            vol::VIBRATO_SPEED => self.channels[ch].vib_speed = param,
            vol::VIBRATO_DEPTH => self.channels[ch].vib_depth = param,
            vol::FINE_VOLUME_SLIDE_UP => {
                let v = self.channels[ch].volume as u16 + param as u16;
                self.channels[ch].volume = v.min(64) as u8;
            }
            vol::FINE_VOLUME_SLIDE_DOWN => {
                self.channels[ch].volume = self.channels[ch].volume.saturating_sub(param);
            }
            _ => {}
        }
    }

    fn apply_effect_tick0(&mut self, ch: usize, cell: Cell) {
        let op = cell.effect.op;
        let param = cell.effect.param;
        self.channels[ch].effect = op;
        self.channels[ch].param = param;

        match op {
            fx::SET_VOLUME => self.channels[ch].volume = param.min(64),
            fx::SET_PAN => {
                if !self.module.quirks.mod_ignore_panning {
                    self.channels[ch].pan = param;
                }
            }
            fx::SAMPLE_OFFSET => {
                if param != 0 {
                    self.channels[ch].offset_memory = (param as u32) << 8;
                }
            }
            fx::SPEED_TEMPO => {
                if param == 0 {
                    return;
                }
                if param < 0x20 {
                    self.speed = param as u16;
                } else if self.module.quirks.mod_pt_mode {
                    // ProTracker applies tempo changes after the first tick;
                    // speed-1 rows pick this up when advancing to the next row.
                    self.channels[ch].deferred_tempo = Some(param as u16);
                } else {
                    self.tempo = param as u16;
                }
            }
            fx::POSITION_JUMP => {
                self.pending_jump = Some(param as u16);
                if matches!(self.module.format, ModuleFormat::Mod) && self.pending_break.is_some() {
                    self.pending_break = Some(0);
                }
            }
            fx::PATTERN_BREAK => {
                self.pending_break = Some(((param >> 4) as u16) * 10 + (param & 0x0F) as u16);
            }
            fx::TONE_PORTA => {
                if param != 0 {
                    self.channels[ch].porta_speed = param;
                }
            }
            fx::VOLUME_SLIDE | fx::TONE_PORTA_VOL_SLIDE | fx::VIBRATO_VOL_SLIDE => {
                if param != 0 {
                    self.channels[ch].vol_slide = param;
                }
            }
            fx::VIBRATO => {
                let (speed, depth) = (param >> 4, param & 0x0F);
                if speed != 0 {
                    self.channels[ch].vib_speed = speed;
                }
                if depth != 0 {
                    self.channels[ch].vib_depth = depth;
                }
            }
            fx::TREMOLO => {
                let (speed, depth) = (param >> 4, param & 0x0F);
                if speed != 0 {
                    self.channels[ch].trm_speed = speed;
                }
                if depth != 0 {
                    self.channels[ch].trm_depth = depth;
                }
            }
            fx::SPECIAL => self.apply_special_tick0(ch, param, cell_row_has_note(&cell)),
            _ => {}
        }
    }

    fn apply_special_tick0(&mut self, ch: usize, param: u8, has_note: bool) {
        let sub = param >> 4;
        let x = param & 0x0F;
        match sub {
            0x1 => {
                if x != 0 {
                    self.channels[ch].mod_period -= (x as f64) * 4.0;
                }
            }
            0x2 => {
                if x != 0 {
                    self.channels[ch].mod_period += (x as f64) * 4.0;
                }
            }
            0x5 => {
                let channel = &mut self.channels[ch];
                channel.mod_finetune = x;
                if has_note && channel.note != 0 {
                    let note = channel.note;
                    channel.mod_period = pt_period_from_note(note, x);
                }
            }
            0x6 => {
                let (loop_start, loop_count) =
                    (self.channels[ch].loop_start, self.channels[ch].loop_count);
                if x == 0 {
                    self.channels[ch].loop_start = self.row;
                } else if loop_count == 0 {
                    self.channels[ch].loop_count = x;
                    self.pending_loop = Some(loop_start);
                } else {
                    let next = loop_count - 1;
                    self.channels[ch].loop_count = next;
                    if next > 0 {
                        self.pending_loop = Some(loop_start);
                    }
                }
            }
            0x8 => {
                if !self.module.quirks.mod_ignore_panning {
                    let pan = ((x as u16 * 256 + 8) / 15).min(255) as u8;
                    self.channels[ch].pan = pan;
                }
            }
            0xA => {
                let v = self.channels[ch].volume as u16 + x as u16;
                self.channels[ch].volume = v.min(64) as u8;
            }
            0xB => {
                self.channels[ch].volume = self.channels[ch].volume.saturating_sub(x);
            }
            0xC => {
                if x == 0 {
                    let ramp = self.config.ramp_frames;
                    self.channels[ch].voice.release(ramp);
                } else {
                    self.channels[ch].cut_tick = Some(x as u16);
                }
            }
            0xE => {
                // OpenMPT (and ProTracker): the last EEx on a row wins.
                self.pattern_delay = x;
            }
            _ => {}
        }
    }

    fn tick_effects(&mut self, ch: usize, cyc: u16) {
        let moving = cyc > 0;
        if self.is_mod() {
            self.tick_effects_mod(ch, cyc, moving);
            return;
        }

        let mut extra = 0.0f64;
        {
            let channel = &mut self.channels[ch];
            let op = channel.effect;
            let param = channel.param;

            if moving {
                match channel.vol_col_op {
                    vol::VOLUME_SLIDE_UP => {
                        let v = channel.volume as u16 + channel.vol_col_param as u16;
                        channel.volume = v.min(64) as u8;
                    }
                    vol::VOLUME_SLIDE_DOWN => {
                        channel.volume = channel.volume.saturating_sub(channel.vol_col_param);
                    }
                    _ => {}
                }
            }

            if op == fx::SPECIAL && (param >> 4) == 0x9 && moving {
                let rate = (param & 0x0F) as u16;
                if rate > 0 && cyc.is_multiple_of(rate) {
                    channel.voice.retrigger();
                }
            }

            match op {
                fx::ARPEGGIO => {
                    if param != 0 {
                        extra += match cyc % 3 {
                            1 => (param >> 4) as f64,
                            2 => (param & 0x0F) as f64,
                            _ => 0.0,
                        };
                    }
                }
                fx::PORTA_UP => {
                    let p = if param != 0 { param } else { channel.porta_up };
                    channel.porta_up = p;
                    if moving {
                        channel.pitch += p as f64 * PORTA_UNIT;
                    }
                }
                fx::PORTA_DOWN => {
                    let p = if param != 0 {
                        param
                    } else {
                        channel.porta_down
                    };
                    channel.porta_down = p;
                    if moving {
                        channel.pitch -= p as f64 * PORTA_UNIT;
                    }
                }
                fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE => {
                    if let Some(target) = channel.porta_target {
                        let p = if op == fx::TONE_PORTA && param != 0 {
                            param
                        } else {
                            channel.porta_speed
                        };
                        if op == fx::TONE_PORTA && param != 0 {
                            channel.porta_speed = p;
                        }
                        if moving {
                            let step = p as f64 * PORTA_UNIT;
                            if channel.pitch < target {
                                channel.pitch = (channel.pitch + step).min(target);
                            } else {
                                channel.pitch = (channel.pitch - step).max(target);
                            }
                        }
                    }
                }
                fx::VIBRATO | fx::VIBRATO_VOL_SLIDE => {
                    if op == fx::VIBRATO {
                        let (speed, depth) = (param >> 4, param & 0x0F);
                        if speed != 0 {
                            channel.vib_speed = speed;
                        }
                        if depth != 0 {
                            channel.vib_depth = depth;
                        }
                    }
                    if moving {
                        channel.vib_pos += channel.vib_speed * 4;
                        extra += libm::sin(channel.vib_pos as f64 * core::f64::consts::PI / 32.0)
                            * channel.vib_depth as f64
                            * PORTA_UNIT;
                    }
                }
                _ => {}
            }

            if moving
                && matches!(
                    op,
                    fx::VOLUME_SLIDE | fx::TONE_PORTA_VOL_SLIDE | fx::VIBRATO_VOL_SLIDE
                )
            {
                let p = if param != 0 { param } else { channel.vol_slide };
                channel.vol_slide = p;
                let up = (p >> 4) as u16;
                let down = (p & 0x0F) as u16;
                let v = (channel.volume as u16 + up).saturating_sub(down);
                channel.volume = v.min(64) as u8;
            }
        }

        self.update_pitch(ch, extra);
        self.sync_voice(ch);
    }

    fn tick_effects_mod(&mut self, ch: usize, cyc: u16, moving: bool) {
        let op = self.channels[ch].effect;
        let param = self.channels[ch].param;

        {
            let channel = &mut self.channels[ch];

            if moving {
                match op {
                    fx::VOLUME_SLIDE | fx::TONE_PORTA_VOL_SLIDE | fx::VIBRATO_VOL_SLIDE => {
                        let p = if param != 0 { param } else { channel.vol_slide };
                        if p & 0xF0 != 0 {
                            let v = channel.volume as u16 + (p >> 4) as u16;
                            channel.volume = v.min(64) as u8;
                        } else if p & 0x0F != 0 {
                            channel.volume = channel.volume.saturating_sub(p & 0x0F);
                        }
                    }
                    _ => {}
                }

                match op {
                    fx::PORTA_UP => {
                        let p = if param != 0 { param } else { channel.porta_up };
                        channel.mod_period -= (p as f64) * 4.0;
                    }
                    fx::PORTA_DOWN => {
                        let p = if param != 0 {
                            param
                        } else {
                            channel.porta_down
                        };
                        channel.mod_period += (p as f64) * 4.0;
                    }
                    fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE => {
                        if let Some(target) = channel.porta_target_period {
                            let step = (channel.porta_speed as f64) * 4.0;
                            if step > 0.0 {
                                if channel.mod_period < target {
                                    channel.mod_period = (channel.mod_period + step).min(target);
                                } else if channel.mod_period > target {
                                    channel.mod_period = (channel.mod_period - step).max(target);
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            if matches!(op, fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE) {
                if let Some(target) = channel.porta_target_period {
                    if (channel.mod_period - target).abs() < 1e-9 {
                        channel.porta_target_period = None;
                    }
                }
            }

            // ProTracker retrigger.
            if op == fx::SPECIAL && (param >> 4) == 0x9 {
                let x = (param & 0x0F) as u16;
                if x != 0 && !(cyc == 0 && channel.row_has_note) && cyc.is_multiple_of(x) {
                    channel.voice.retrigger();
                }
            }

            // Tremolo (per-tick temporary volume offset).
            channel.tremolo_delta = 0;
            if matches!(op, fx::TREMOLO) && moving && channel.trm_depth > 0 {
                let pos = (channel.trm_pos & 63) as usize;
                let table = MOD_SINUS[pos] as i32;
                let depth4 = channel.trm_depth as i32 * 4;
                let delta = (table * depth4) / 32;
                channel.tremolo_delta = delta as i16;
            }
            if op == fx::TREMOLO && moving {
                channel.trm_pos = channel.trm_pos.wrapping_add(channel.trm_speed) & 63;
            }
        }

        self.update_pitch_mod(ch, cyc);
        self.sync_voice(ch);
    }

    fn update_pitch_mod(&mut self, ch: usize, cyc: u16) {
        let rate = self.config.sample_rate;
        let channel = &mut self.channels[ch];
        if channel.mod_period <= 0.0 {
            return;
        }
        let op = channel.effect;
        let param = channel.param;
        let mut period = channel.mod_period;

        // Arpeggio.
        if op == fx::ARPEGGIO && param != 0 {
            let step = match cyc % 3 {
                1 => param >> 4,
                2 => param & 0x0F,
                _ => 0,
            };
            if step != 0 {
                let note = pt_note_from_period(period, channel.mod_finetune) as i32 + step as i32;
                if note == 84 {
                    period = f64::INFINITY;
                } else {
                    let note = if note > 84 { note - 37 } else { note };
                    period = pt_period_from_note(note.clamp(0, 119) as u8, channel.mod_finetune);
                }
            }
        }

        // Amiga limits apply to both the working period and the channel's
        // base period.
        let (low, high) = pt_period_limits(channel.mod_finetune);
        channel.mod_period = channel.mod_period.clamp(low, high);
        if period.is_finite() {
            period = period.clamp(low, high);
        }

        // Vibrato (does not modify the base period).
        if matches!(op, fx::VIBRATO | fx::VIBRATO_VOL_SLIDE) && cyc > 0 {
            if channel.vib_depth > 0 {
                let pos = (channel.vib_pos & 63) as usize;
                let table = MOD_SINUS[pos] as i32;
                let depth4 = channel.vib_depth as i32 * 4;
                let vdelta = (-table * depth4) / 64;
                if period.is_finite() {
                    period -= vdelta as f64;
                }
            }
            channel.vib_pos = channel.vib_pos.wrapping_add(channel.vib_speed) & 63;
        }

        if channel.voice.active && period > 0.0 {
            channel.voice.step = pt_step(period, rate);
        }
    }

    fn update_pitch(&mut self, ch: usize, extra: f64) {
        let rate = self.config.sample_rate;
        let channel = &mut self.channels[ch];
        if !channel.voice.active {
            return;
        }
        let freq = channel.voice.c5_speed * libm::exp2((channel.pitch + extra) / 12.0);
        channel.voice.step = freq / rate;
    }

    fn sync_voice(&mut self, ch: usize) {
        let ramp = self.config.ramp_frames;
        let channel = &mut self.channels[ch];
        if !channel.voice.released {
            let volume_internal = channel.volume as i32 * 4 + channel.tremolo_delta as i32;
            let volume = volume_internal.clamp(0, 256) as f32 / 256.0 * channel.voice.gain;
            channel.voice.volume.set(volume, ramp);
        }
        channel.voice.pan.set(channel.pan as f32 / 255.0, ramp);
    }

    // -- mixing -------------------------------------------------------------

    fn mix_frame(&mut self) -> (f32, f32) {
        let mode = self.config.interpolation;
        let separation = self.separation;
        let master = self.master;
        let swap_on_loop = self.module.quirks.pt_swap_on_loop;
        let mut left = 0.0f32;
        let mut right = 0.0f32;

        let Self {
            channels,
            bank,
            table,
            ..
        } = self;

        for channel in channels.iter_mut() {
            let voice = &mut channel.voice;
            if !voice.active {
                continue;
            }
            let Some(meta) = bank.get(voice.sample) else {
                continue;
            };
            let volume = voice.volume.tick();
            let pan = voice.pan.tick();

            let src = Reader {
                data: &meta.left,
                start: voice.loop_start,
                end: voice.loop_end,
                mode: voice.loop_mode,
            };
            let sample_left = interpolate(mode, table, &src, voice.pos);
            let sample_right = if meta.stereo {
                let src = Reader {
                    data: &meta.right,
                    start: voice.loop_start,
                    end: voice.loop_end,
                    mode: voice.loop_mode,
                };
                interpolate(mode, table, &src, voice.pos)
            } else {
                sample_left
            };

            let (gain_left, gain_right) = pan_gains(volume, pan, separation);
            left += sample_left * gain_left;
            right += sample_right * gain_right;
            let event = voice.advance();
            if swap_on_loop && matches!(event, VoiceEvent::LoopEnd | VoiceEvent::SampleEnd) {
                maybe_swap_sample(channel, bank);
            }
        }

        (left * master, right * master)
    }
}

fn cell_row_has_note(cell: &Cell) -> bool {
    matches!(cell.note, Note::Pitch(_))
}

/// ProTracker instrument-without-note sample swap, carried out when the
/// playing sample hits its loop end or sample end.
fn maybe_swap_sample(channel: &mut Channel, bank: &[SampleFrames]) {
    if channel.new_instrument == 0 {
        return;
    }
    let new_idx = channel.new_instrument as usize - 1;
    if channel.sample == Some(new_idx) {
        channel.new_instrument = 0;
        return;
    }
    let Some(meta) = bank.get(new_idx) else {
        channel.new_instrument = 0;
        return;
    };
    channel.sample = Some(new_idx);
    channel.new_instrument = 0;
    let voice = &mut channel.voice;
    voice.sample = new_idx;
    voice.len = meta.left.len() as u32;
    voice.c5_speed = meta.c5_speed;
    voice.loop_start = meta.loop_start;
    voice.loop_end = meta.loop_end;
    voice.one_shot_loop_end = meta.one_shot_loop_end;
    voice.loop_mode = meta.loop_mode;
    voice.gain = meta.volume;
    voice.pos = meta.loop_start as f64;
    voice.active =
        !meta.left.is_empty() && meta.loop_mode.is_some() && voice.pos < voice.len as f64;
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use openmodplug_core::{EffectCommand, LoopMode, Pattern, Sample, SampleData, SampleLoop};

    fn config(interpolation: InterpolationMode) -> RenderConfig {
        RenderConfig {
            interpolation,
            ..Default::default()
        }
    }

    /// One channel, one 256-frame constant sample, one pattern.
    fn test_module(rows: u16, cells: &[(u16, Cell)]) -> Module {
        let mut pattern = Pattern::new(rows, 1);
        for (row, cell) in cells {
            *pattern.cell_mut(*row, 0).unwrap() = *cell;
        }
        Module {
            channel_settings: vec![ChannelSetting::default()],
            samples: vec![Sample {
                default_volume: 64,
                global_volume: 64,
                c5_speed: 8363,
                data: SampleData::Mono8(vec![100; 256]),
                ..Default::default()
            }],
            orders: vec![OrderEntry::Pattern(0)],
            patterns: vec![pattern],
            ..Default::default()
        }
    }

    fn note_cell(note: u8) -> Cell {
        Cell {
            note: Note::Pitch(note),
            instrument: 1,
            effect: EffectCommand {
                op: fx::SET_VOLUME,
                param: 64,
            },
            ..Default::default()
        }
    }

    fn effect_cell(op: u8, param: u8) -> Cell {
        Cell {
            effect: EffectCommand { op, param },
            ..Default::default()
        }
    }

    fn render_frames(player: &mut Player, frames: usize) -> Vec<f32> {
        let mut buf = vec![0.0f32; frames * 2];
        player.render(&mut buf);
        buf
    }

    #[test]
    fn one_tick_is_960_frames_at_tempo_125() {
        let mut player = Player::new(
            test_module(1, &[(0, note_cell(60))]),
            config(InterpolationMode::Linear),
        );
        let _ = render_frames(&mut player, 960);
        assert_eq!(
            player.position(),
            Position {
                order: 0,
                row: 0,
                tick: 0
            }
        );
        let _ = render_frames(&mut player, 1);
        assert_eq!(
            player.position(),
            Position {
                order: 0,
                row: 0,
                tick: 1
            }
        );
    }

    #[test]
    fn speed_six_gives_six_ticks_per_row() {
        let mut player = Player::new(
            test_module(1, &[(0, note_cell(60))]),
            config(InterpolationMode::Linear),
        );
        let _ = render_frames(&mut player, 960 * 6);
        assert!(!player.is_finished());
        let _ = render_frames(&mut player, 4800 + 2);
        assert!(player.is_finished());
    }

    #[test]
    fn speed_change_shortens_the_row() {
        let mut player = Player::new(
            test_module(
                2,
                &[(0, effect_cell(fx::SPEED_TEMPO, 0x03)), (1, note_cell(60))],
            ),
            config(InterpolationMode::Linear),
        );
        let _ = render_frames(&mut player, 960 * 3);
        assert_eq!(player.position().row, 0);
        let _ = render_frames(&mut player, 1);
        assert_eq!(player.position().row, 1);
        let _ = render_frames(&mut player, 960 * 3 - 1);
        assert!(!player.is_finished());
        let _ = render_frames(&mut player, 1);
        assert!(!player.is_finished());
        let _ = render_frames(&mut player, 4800 + 2);
        assert!(player.is_finished());
    }

    #[test]
    fn pattern_loop_replays_rows() {
        let mut player = Player::new(
            test_module(
                2,
                &[
                    (0, effect_cell(fx::SPECIAL, 0x60)),
                    (1, effect_cell(fx::SPECIAL, 0x62)),
                ],
            ),
            config(InterpolationMode::Linear),
        );
        let _ = render_frames(&mut player, 960 * 6 * 6);
        assert!(!player.is_finished());
        let _ = render_frames(&mut player, 4800 + 2);
        assert!(player.is_finished());
    }

    #[test]
    fn note_cut_silences_the_voice() {
        let mut player = Player::new(
            test_module(
                2,
                &[
                    (0, note_cell(60)),
                    (
                        1,
                        Cell {
                            note: Note::NoteCut,
                            ..Default::default()
                        },
                    ),
                ],
            ),
            config(InterpolationMode::Linear),
        );
        let first = render_frames(&mut player, 960 * 6);
        assert!(first.iter().any(|s| s.abs() > 0.1));
        let tail = render_frames(&mut player, 960 * 6 + 128);
        assert!(tail[128..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn windowed_sinc_output_is_dc_exact() {
        let mut player = Player::new(
            test_module(1, &[(0, note_cell(60))]),
            config(InterpolationMode::WindowedSinc8),
        );
        let buf = render_frames(&mut player, 960);
        let mut i = 128;
        while i + 1 < buf.len() {
            let sum = buf[i] + buf[i + 1];
            assert!((sum - 0.78125).abs() < 1e-3, "sum {sum}");
            assert!((buf[i] - buf[i + 1]).abs() < 0.01);
            i += 2;
        }
    }

    #[test]
    fn octave_up_doubles_the_frequency() {
        let sine: Vec<i8> = (0..4096)
            .map(|i| (libm::sin(i as f64 * core::f64::consts::TAU / 32.0) * 100.0) as i8)
            .collect();
        let mut module = test_module(2, &[(0, note_cell(60)), (1, note_cell(72))]);
        module.samples[0].data = SampleData::Mono8(sine);
        module.samples[0].loop_info = Some(SampleLoop {
            start: 0,
            end: 4096,
            mode: LoopMode::Forward,
        });

        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let low = render_frames(&mut player, 960 * 6);
        let high = render_frames(&mut player, 960 * 6);

        let crossings = |buf: &[f32]| -> usize {
            let mut count = 0;
            let mut prev = buf[0];
            for &s in buf.iter().step_by(2) {
                if (prev < 0.0) != (s < 0.0) {
                    count += 1;
                }
                prev = s;
            }
            count
        };
        let ratio = crossings(&high[256..]) as f64 / crossings(&low[256..]) as f64;
        assert!((ratio - 2.0).abs() < 0.06, "ratio {ratio}");
    }
}
