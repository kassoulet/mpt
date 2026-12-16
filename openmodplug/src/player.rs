use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;
use openmodplug_core::{
    effect as fx, volume as vol, Cell, ChannelSetting, EffectCommand, Module, ModuleFormat, Note,
    OrderEntry, VolumeCommand,
};
use openmodplug_dsp::{interpolate, InterpolationMode, SincTable};

use crate::voice::{pan_gains, Reader, SampleFrames, Voice};

/// Portamento / vibrato resolution. `1/64` semitone per unit matches XM's
/// linear-period grid (64 period units per semitone).
const PORTA_UNIT: f64 = 1.0 / 64.0;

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
    /// Base pitch in semitones relative to the sample's C-5 rate, excluding
    /// arpeggio and vibrato.
    pitch: f64,
    volume: u8, // 0..=64
    pan: u8,    // 0..=255
    effect: u8,
    param: u8,
    porta_up: u8,
    porta_down: u8,
    porta_speed: u8,
    porta_target: Option<f64>,
    vol_slide: u8,
    vib_speed: u8,
    vib_depth: u8,
    vib_pos: f64,
    offset: u32,
    cut_tick: Option<u16>,
    pending_note: Option<(Cell, u16)>,
    vol_col_op: u8,
    vol_col_param: u8,
    loop_start: u16,
    loop_count: u8,
}

impl Channel {
    fn new(setting: &ChannelSetting) -> Self {
        Self {
            voice: Voice::new(),
            // No sample is selected until a pattern cell names one, so a
            // note without an instrument before that stays silent.
            instrument: 0,
            pitch: 0.0,
            volume: if setting.muted {
                0
            } else {
                setting.initial_volume.min(64)
            },
            pan: setting.initial_pan,
            effect: 0,
            param: 0,
            porta_up: 0,
            porta_down: 0,
            porta_speed: 0,
            porta_target: None,
            vol_slide: 0,
            vib_speed: 0,
            vib_depth: 0,
            vib_pos: 0.0,
            offset: 0,
            cut_tick: None,
            pending_note: None,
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
    pending_jump: Option<u16>,
    pending_break: Option<u16>,
    pending_loop: Option<u16>,
    frames_until_tick: f64,
    started: bool,
    finished: bool,
    master: f32,
    separation: f32,
    /// Rows already played, and the pattern-loop counter state each was
    /// played with. Reaching a row again in the same state means the song
    /// loops, which is where playback ends (like libopenmpt's row visitor).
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

        let master = module.global_volume as f32 / 128.0 * module.mix_volume as f32 / 128.0;
        let separation = config
            .stereo_separation
            .unwrap_or(module.panning_separation)
            .min(128) as f32
            / 128.0;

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
            if self.frames_until_tick <= 0.0 {
                if self.started {
                    self.end_tick();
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

    /// Length of one tick in output frames (2.5 seconds per beat / tempo).
    fn tick_frames(&self) -> f64 {
        self.config.sample_rate * 2.5 / self.tempo as f64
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
        // Delayed notes and note cuts only belong to the row that scheduled
        // them. A tick index that never arrives (e.g. `EDx` with x >= speed)
        // must not fire in a later row.
        for channel in &mut self.channels {
            channel.pending_note = None;
            channel.cut_tick = None;
        }

        let jump = self.pending_jump.take();
        let brk = self.pending_break.take();
        let pattern_loop = self.pending_loop.take();

        let mut order = self.order;
        let mut row = self.row as u32 + 1;
        let mut transition = false;
        if let Some(r) = pattern_loop {
            // A running pattern loop wins: OpenMPT ignores a Bxx/Dxx on the
            // same row while the loop is still active.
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
            // OpenMPT quirk: a jump, break or pattern loop on a row with a
            // pattern delay (EEx) lands one row later than usual. In
            // particular B00 on row 0 then goes to row 1 instead of looping
            // back to the first row.
            row += 1;
        }
        if transition && (jump.is_some() || brk.is_some()) && order >= self.song_len() {
            // A jump or break past the end of the order list goes to the
            // restart position (the start of the song).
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
        let key = (self.order, self.row);
        let seen = self.loop_states.get(&key);
        let had_loops = seen.is_some_and(|s| !s.is_empty());
        if (had_loops && seen.is_some_and(|s| s.contains(&hash)))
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
            states.push(hash);
        }
        self.visited.insert(key);
    }

    fn finish(&mut self) {
        self.finished = true;
        let ramp = self.config.ramp_frames;
        for channel in &mut self.channels {
            channel.voice.release(ramp);
        }
    }

    // -- row / tick processing ---------------------------------------------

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
        for ch in 0..self.scratch.len() {
            let cell = self.scratch[ch];
            self.process_cell(ch, cell);
        }

        for ch in 0..self.channels.len() {
            self.update_pitch(ch, 0.0);
            self.sync_voice(ch);
        }
    }

    fn process_tick(&mut self, tick: u16) {
        for ch in 0..self.channels.len() {
            if let Some((cell, at)) = self.channels[ch].pending_note {
                if at == tick {
                    self.channels[ch].pending_note = None;
                    self.apply_note(ch, cell.note, cell.instrument);
                }
            }
        }
        for ch in 0..self.channels.len() {
            if self.channels[ch].cut_tick == Some(tick) {
                self.channels[ch].cut_tick = None;
                self.channels[ch].voice.release(self.config.ramp_frames);
            }
        }
        for ch in 0..self.channels.len() {
            self.tick_effects(ch, tick);
        }
    }

    fn process_cell(&mut self, ch: usize, cell: Cell) {
        let delay = if cell.effect.op == fx::SPECIAL
            && (cell.effect.param >> 4) == 0x0D
            && (cell.effect.param & 0x0F) > 0
            && cell.note != Note::None
        {
            Some((cell.effect.param & 0x0F) as u16)
        } else {
            None
        };

        let tone_porta = matches!(cell.effect.op, fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE);
        if let Some(at) = delay {
            self.channels[ch].pending_note = Some((cell, at));
        } else if tone_porta && matches!(cell.note, Note::Pitch(_)) {
            if let Note::Pitch(note) = cell.note {
                self.porta_target_note(ch, note, cell.instrument);
            }
        } else {
            self.apply_note(ch, cell.note, cell.instrument);
        }

        self.apply_volume_command(ch, cell.volume_cmd);
        self.apply_effect(ch, cell.effect);
    }

    fn apply_note(&mut self, ch: usize, note: Note, instrument: u8) {
        match note {
            Note::None => {
                if instrument != 0 {
                    self.channels[ch].instrument = instrument;
                    // In sample mode, an instrument number without a note
                    // resets the channel volume to that sample's default
                    // volume (OpenMPT does this for MOD instruments too).
                    if !self.instrument_mode() {
                        if let Some(sample) = self.module.samples.get(instrument as usize - 1) {
                            self.channels[ch].volume = sample.default_volume.min(64);
                        }
                    }
                }
            }
            Note::KeyOff | Note::NoteFade => {
                let ramp = self.config.ramp_frames.saturating_mul(8).max(1);
                self.channels[ch].voice.release(ramp);
            }
            Note::NoteCut => self.channels[ch].voice.release(self.config.ramp_frames),
            Note::Pitch(note) => self.trigger_note(ch, note, instrument),
        }
    }

    fn trigger_note(&mut self, ch: usize, note: u8, instrument: u8) {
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
            // A new instrument resets the channel to the sample's own volume;
            // a note without one keeps whatever the channel had.
            self.channels[ch].volume = self.module.samples[sample].default_volume.min(64);
        }
        let offset = self.channels[ch].offset;
        self.channels[ch].offset = 0;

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

    fn porta_target_note(&mut self, ch: usize, note: u8, instrument: u8) {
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
            channel.offset = 0;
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

    fn instrument_mode(&self) -> bool {
        !self.module.instruments.is_empty()
            && matches!(self.module.format, ModuleFormat::Xm | ModuleFormat::It)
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

    fn apply_effect(&mut self, ch: usize, effect: EffectCommand) {
        let (op, param) = (effect.op, effect.param);
        self.channels[ch].effect = op;
        self.channels[ch].param = param;

        match op {
            fx::SET_VOLUME => self.channels[ch].volume = param.min(64),
            fx::SET_PAN => self.channels[ch].pan = param,
            fx::SAMPLE_OFFSET => self.channels[ch].offset = (param as u32) << 8,
            fx::SPEED_TEMPO => {
                if param == 0 {
                    return;
                }
                if param < 0x20 {
                    self.speed = param as u16;
                } else {
                    self.tempo = param as u16;
                }
            }
            fx::POSITION_JUMP => {
                self.pending_jump = Some(param as u16);
                // MOD quirk: a position jump to the right of a pattern break
                // on the same row resets that break's target row to 0.
                if matches!(self.module.format, ModuleFormat::Mod) && self.pending_break.is_some() {
                    self.pending_break = Some(0);
                }
            }
            fx::PATTERN_BREAK => {
                self.pending_break = Some(((param >> 4) as u16) * 10 + (param & 0x0F) as u16);
            }
            fx::SPECIAL => self.apply_special(ch, param),
            _ => {}
        }
    }

    fn apply_special(&mut self, ch: usize, param: u8) {
        let sub = param >> 4;
        let x = param & 0x0F;
        match sub {
            0x1 => self.channels[ch].pitch += x as f64 / 16.0,
            0x2 => self.channels[ch].pitch -= x as f64 / 16.0,
            // MOD/XM finetune: -8..+7 in eighths of a semitone.
            0x5 => self.channels[ch].pitch += (x as f64 - 8.0) / 8.0,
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
            0x8 => self.channels[ch].pan = x * 0x11,
            0xA => {
                let v = self.channels[ch].volume as u16 + x as u16;
                self.channels[ch].volume = v.min(64) as u8;
            }
            0xB => self.channels[ch].volume = self.channels[ch].volume.saturating_sub(x),
            0xC => {
                if x == 0 {
                    self.channels[ch].voice.release(self.config.ramp_frames);
                } else {
                    self.channels[ch].cut_tick = Some(x as u16);
                }
            }
            0xE if self.pattern_delay == 0 => self.pattern_delay = x,
            _ => {}
        }
    }

    fn tick_effects(&mut self, ch: usize, tick: u16) {
        let mut extra = 0.0f64;
        let moving = tick > 0;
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
                if rate > 0 && tick.is_multiple_of(rate) {
                    channel.voice.retrigger();
                }
            }

            match op {
                fx::ARPEGGIO => {
                    if param != 0 {
                        extra += match tick % 3 {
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
                        let p = if param != 0 {
                            param
                        } else {
                            channel.porta_speed
                        };
                        channel.porta_speed = p;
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
                    let (speed, depth) = (param >> 4, param & 0x0F);
                    if speed != 0 {
                        channel.vib_speed = speed;
                    }
                    if depth != 0 {
                        channel.vib_depth = depth;
                    }
                    if moving {
                        channel.vib_pos += channel.vib_speed as f64 * 4.0;
                        extra += libm::sin(channel.vib_pos * core::f64::consts::PI / 32.0)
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
        let volume = channel.volume as f32 / 64.0 * channel.voice.gain;
        channel.voice.volume.set(volume, ramp);
        channel.voice.pan.set(channel.pan as f32 / 255.0, ramp);
    }

    // -- mixing -------------------------------------------------------------

    fn mix_frame(&mut self) -> (f32, f32) {
        let mode = self.config.interpolation;
        let separation = self.separation;
        let master = self.master;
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
            voice.advance();
        }

        (left * master, right * master)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec;
    use openmodplug_core::{LoopMode, Pattern, Sample, SampleData, SampleLoop};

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
        let _ = render_frames(&mut player, 1);
        assert!(player.is_finished());
    }

    #[test]
    fn speed_change_shortens_the_row() {
        // F03 on row 0 sets speed 3, so two rows last 6 ticks = 5760 frames.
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
        assert!(player.is_finished());
    }

    #[test]
    fn pattern_loop_replays_rows() {
        // E60 / E62: rows 0 and 1 play three times, then the song ends.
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
        let _ = render_frames(&mut player, 1);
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
        // Row 0 is audible.
        let first = render_frames(&mut player, 960 * 6);
        assert!(first.iter().any(|s| s.abs() > 0.1));
        // Row 1 starts with a 32-frame fade to silence.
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
        // 100/128 = 0.78125 sample level, full volume, centre pan.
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
        // 32-frame sine, looped: one octave up must double the zero-crossing rate.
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
