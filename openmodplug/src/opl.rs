//! Minimal OPL3 emulator (Opal) and OpenMPT's OPL register wrapper.
//!
//! Ported from libopenmpt's `soundlib/opal.h` and `soundlib/OPL.cpp`.

const OPL3_SAMPLE_RATE: i32 = 49716;
const NUM_CHANNELS: usize = 18;
const NUM_OPERATORS: usize = 36;
const ENV_OFF: i32 = -1;
const ENV_ATT: i32 = 0;
const ENV_DEC: i32 = 1;
const ENV_SUS: i32 = 2;
const ENV_REL: i32 = 3;

const RATE_TABLES: [[u16; 8]; 4] = [
    [1, 0, 1, 0, 1, 0, 1, 0],
    [1, 0, 1, 0, 0, 0, 1, 0],
    [1, 0, 0, 0, 1, 0, 0, 0],
    [1, 0, 0, 0, 0, 0, 0, 0],
];

const LEV_TAB: [u8; 128] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 8, 12, 16, 20, 24,
    28, 32, 0, 0, 0, 0, 0, 12, 20, 28, 32, 40, 44, 48, 52, 56, 60, 64, 0, 0, 0, 20, 32, 44, 52, 60,
    64, 72, 76, 80, 84, 88, 92, 96, 0, 0, 32, 52, 64, 76, 84, 92, 96, 104, 108, 112, 116, 120, 124,
    128, 0, 32, 64, 84, 96, 108, 116, 124, 128, 136, 140, 144, 148, 152, 156, 160, 0, 64, 96, 116,
    128, 140, 148, 156, 160, 168, 172, 176, 180, 184, 188, 192, 0, 96, 128, 148, 160, 172, 180,
    188, 192, 200, 204, 208, 212, 216, 220, 224,
];

const OP_LOOKUP: [i8; 32] = [
    0, 1, 2, 3, 4, 5, -1, -1, 6, 7, 8, 9, 10, 11, -1, -1, 12, 13, 14, 15, 16, 17, -1, -1, -1, -1,
    -1, -1, -1, -1, -1, -1,
];

const MUL_TIMES_2: [u16; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30];

#[derive(Clone, Copy)]
struct Operator {
    master_chan: usize,
    phase: u32,
    waveform: u16,
    freq_mult_times2: u16,
    envelope_stage: i32,
    envelope_level: i16,
    output_level: u16,
    attack_rate: u16,
    decay_rate: u16,
    sustain_level: u16,
    release_rate: u16,
    attack_shift: u16,
    attack_mask: u16,
    attack_add: u16,
    attack_low: usize,
    decay_shift: u16,
    decay_mask: u16,
    decay_add: u16,
    decay_low: usize,
    release_shift: u16,
    release_mask: u16,
    release_add: u16,
    release_low: usize,
    key_scale_shift: u16,
    key_scale_level: u16,
    out: [i16; 2],
    key_on: bool,
    key_scale_rate: bool,
    sustain_mode: bool,
    tremolo_enable: bool,
    vibrato_enable: bool,
}

impl Operator {
    fn new() -> Self {
        Self {
            master_chan: 0,
            phase: 0,
            waveform: 0,
            freq_mult_times2: 1,
            envelope_stage: ENV_OFF,
            envelope_level: 0x1FF,
            output_level: 0,
            attack_rate: 0,
            decay_rate: 0,
            sustain_level: 0,
            release_rate: 0,
            attack_shift: 0,
            attack_mask: 0,
            attack_add: 0,
            attack_low: 0,
            decay_shift: 0,
            decay_mask: 0,
            decay_add: 0,
            decay_low: 0,
            release_shift: 0,
            release_mask: 0,
            release_add: 0,
            release_low: 0,
            key_scale_shift: 0,
            key_scale_level: 0,
            out: [0; 2],
            key_on: false,
            key_scale_rate: false,
            sustain_mode: false,
            tremolo_enable: false,
            vibrato_enable: false,
        }
    }
}

#[derive(Clone, Copy)]
struct Channel {
    ops: [usize; 4],
    freq: u16,
    octave: u16,
    phase_step: u32,
    key_scale_number: u16,
    feedback_shift: u16,
    modulation_type: u16,
    enable: bool,
    left_enable: bool,
    right_enable: bool,
}

impl Channel {
    fn new() -> Self {
        Self {
            ops: [0; 4],
            freq: 0,
            octave: 0,
            phase_step: 0,
            key_scale_number: 0,
            feedback_shift: 0,
            modulation_type: 0,
            enable: true,
            left_enable: true,
            right_enable: true,
        }
    }
}

pub(crate) struct Opal {
    sample_rate: i32,
    sample_accum: i32,
    last_output: [i16; 2],
    curr_output: [i16; 2],
    chan: [Channel; NUM_CHANNELS],
    op: [Operator; NUM_OPERATORS],
    exp_table: [u16; 256],
    log_sin_table: [u16; 256],
    clock: u16,
    tremolo_clock: u16,
    tremolo_level: u16,
    vibrato_tick: u16,
    vibrato_clock: u16,
    note_sel: bool,
    tremolo_depth: bool,
    vibrato_depth: bool,
}

impl Opal {
    pub(crate) fn new(sample_rate: i32) -> Self {
        let mut exp_table = [0u16; 256];
        let mut log_sin_table = [0u16; 256];
        for i in 0..256usize {
            let e = (libm::pow(2.0, (255 - i) as f64 / 256.0) - 1.0) * 1024.0 + 0.5;
            exp_table[i] = e as u16;
            let s = (i as f64 + 0.5) * core::f64::consts::PI / 256.0 / 2.0;
            let v = -libm::log(libm::sin(s)) / libm::log(2.0) * 256.0 + 0.5;
            log_sin_table[i] = v as u16;
        }
        let mut opal = Self {
            sample_rate: 0,
            sample_accum: 0,
            last_output: [0; 2],
            curr_output: [0; 2],
            chan: [Channel::new(); NUM_CHANNELS],
            op: [Operator::new(); NUM_OPERATORS],
            exp_table,
            log_sin_table,
            clock: 0,
            tremolo_clock: 0,
            tremolo_level: 0,
            vibrato_tick: 0,
            vibrato_clock: 0,
            note_sel: false,
            tremolo_depth: false,
            vibrato_depth: false,
        };
        // Opal's LogSinTable formula for the upper half uses sin values > pi/2
        // but the generated table only stores the first half mirrored to zero;
        // its formula actually produces zero for every index outside 0..127.
        let chan_ops = [
            0usize, 1, 2, 6, 7, 8, 12, 13, 14, 18, 19, 20, 24, 25, 26, 30, 31, 32,
        ];
        for i in 0..NUM_CHANNELS {
            let op = chan_ops[i];
            opal.chan[i].ops = [op, op + 3, op + 6, op + 9];
            opal.op[op].master_chan = i;
            opal.op[op + 3].master_chan = i;
        }
        for i in 0..NUM_OPERATORS {
            opal.compute_rates(i);
        }
        opal.set_sample_rate(sample_rate);
        opal
    }

    fn set_sample_rate(&mut self, sample_rate: i32) {
        let rate = if sample_rate == 0 {
            OPL3_SAMPLE_RATE
        } else {
            sample_rate
        };
        self.sample_rate = rate;
        self.sample_accum = 0;
        self.last_output = [0; 2];
        self.curr_output = [0; 2];
    }

    fn port(&mut self, reg_num: u16, val: u8) {
        if reg_num == 0xBD {
            self.tremolo_depth = val & 0x80 != 0;
            self.vibrato_depth = val & 0x40 != 0;
            return;
        }
        let typ = reg_num & 0xE0;
        if typ == 0x00 {
            if reg_num == 0x08 {
                self.note_sel = val & 0x40 != 0;
                for i in 0..NUM_CHANNELS {
                    self.compute_key_scale_number(i);
                }
            }
            // 0x104 / 0x105: 4-op mode is disabled by the wrapper.
        } else if (0xA0..=0xC0).contains(&typ) {
            let mut chan_num = (reg_num & 15) as usize;
            if chan_num >= 9 {
                return;
            }
            if reg_num & 0x100 != 0 {
                chan_num += 9;
            }
            match reg_num & 0xF0 {
                0xA0 => {
                    self.chan[chan_num].freq =
                        (self.chan[chan_num].freq & 0x300) | (val as u16 & 0xFF);
                    self.compute_phase_step(chan_num);
                }
                0xB0 => {
                    self.set_key_on(chan_num, val & 0x20 != 0);
                    self.chan[chan_num].octave = ((val >> 2) & 7) as u16;
                    self.chan[chan_num].freq =
                        (self.chan[chan_num].freq & 0xFF) | (((val & 3) as u16) << 8);
                    self.compute_phase_step(chan_num);
                    self.compute_key_scale_number(chan_num);
                }
                0xC0 => {
                    self.chan[chan_num].right_enable = val & 0x20 != 0;
                    self.chan[chan_num].left_enable = val & 0x10 != 0;
                    let fb = ((val >> 1) & 7) as u16;
                    self.chan[chan_num].feedback_shift = if fb != 0 { 9 - fb } else { 0 };
                    self.chan[chan_num].modulation_type = (val & 1) as u16;
                }
                _ => {}
            }
        } else if (0x20..=0x80).contains(&typ) || typ == 0xE0 {
            let op_num = OP_LOOKUP[(reg_num & 0x1F) as usize];
            if op_num < 0 {
                return;
            }
            let mut idx = op_num as usize;
            if reg_num & 0x100 != 0 {
                idx += 18;
            }
            let mut need_rates = false;
            let mut need_ksl = false;
            {
                let op = &mut self.op[idx];
                match typ {
                    0x20 => {
                        op.tremolo_enable = val & 0x80 != 0;
                        op.vibrato_enable = val & 0x40 != 0;
                        op.sustain_mode = val & 0x20 != 0;
                        let es = val & 0x10 != 0;
                        if op.key_scale_rate != es {
                            op.key_scale_rate = es;
                            need_rates = true;
                        }
                        op.freq_mult_times2 = MUL_TIMES_2[(val & 15) as usize];
                    }
                    0x40 => {
                        let ksl = (val >> 6) as usize;
                        let shift = [8u16, 1, 2, 0][ksl];
                        if op.key_scale_shift != shift {
                            op.key_scale_shift = shift;
                            need_ksl = true;
                        }
                        op.output_level = (val & 0x3F) as u16 * 4;
                    }
                    0x60 => {
                        let ar = (val >> 4) as u16;
                        let dr = (val & 15) as u16;
                        if op.attack_rate != ar || op.decay_rate != dr {
                            op.attack_rate = ar;
                            op.decay_rate = dr;
                            need_rates = true;
                        }
                    }
                    0x80 => {
                        let sl = (val >> 4) as u16;
                        let rr = (val & 15) as u16;
                        op.sustain_level = if sl < 15 { sl } else { 31 } * 16;
                        if op.release_rate != rr {
                            op.release_rate = rr;
                            need_rates = true;
                        }
                    }
                    0xE0 => op.waveform = (val & 7) as u16,
                    _ => {}
                }
            }
            if need_rates {
                self.compute_rates(idx);
            }
            if need_ksl {
                self.compute_key_scale_level(idx);
            }
        }
    }

    fn compute_rates(&mut self, idx: usize) {
        let chan = self.op[idx].master_chan;
        let ksn = self.chan[chan].key_scale_number;
        let op = &mut self.op[idx];
        let ksr_shift = if op.key_scale_rate { 0 } else { 2 };
        let combined = op.attack_rate as i32 * 4 + (ksn as i32 >> ksr_shift);
        let rh = combined >> 2;
        let rl = (combined & 3) as usize;
        op.attack_shift = if rh < 12 { (12 - rh) as u16 } else { 0 };
        op.attack_mask = ((1u32 << op.attack_shift) - 1) as u16;
        op.attack_add = if rh < 12 {
            1
        } else {
            1u16.wrapping_shl((rh - 12) as u32)
        };
        op.attack_low = rl;
        if op.attack_rate == 15 {
            op.attack_add = 0xFFF;
        }
        let combined = op.decay_rate as i32 * 4 + (ksn as i32 >> ksr_shift);
        let rh = combined >> 2;
        let rl = (combined & 3) as usize;
        op.decay_shift = if rh < 12 { (12 - rh) as u16 } else { 0 };
        op.decay_mask = ((1u32 << op.decay_shift) - 1) as u16;
        op.decay_add = if rh < 12 {
            1
        } else {
            1u16.wrapping_shl((rh - 12) as u32)
        };
        op.decay_low = rl;
        let combined = op.release_rate as i32 * 4 + (ksn as i32 >> ksr_shift);
        let rh = combined >> 2;
        let rl = (combined & 3) as usize;
        op.release_shift = if rh < 12 { (12 - rh) as u16 } else { 0 };
        op.release_mask = ((1u32 << op.release_shift) - 1) as u16;
        op.release_add = if rh < 12 {
            1
        } else {
            1u16.wrapping_shl((rh - 12) as u32)
        };
        op.release_low = rl;
    }

    fn compute_key_scale_level(&mut self, idx: usize) {
        let chan = self.op[idx].master_chan;
        let octave = self.chan[chan].octave;
        let freq = self.chan[chan].freq;
        let i = ((octave << 4) | (freq >> 6)) as usize;
        let shift = self.op[idx].key_scale_shift;
        self.op[idx].key_scale_level = (LEV_TAB[i.min(127)] as u16) >> shift;
    }

    fn compute_phase_step(&mut self, ch: usize) {
        let c = &mut self.chan[ch];
        c.phase_step = (c.freq as u32) << c.octave;
    }

    fn compute_key_scale_number(&mut self, ch: usize) {
        let lsb = if self.note_sel {
            self.chan[ch].freq >> 9
        } else {
            (self.chan[ch].freq >> 8) & 1
        };
        self.chan[ch].key_scale_number = (self.chan[ch].octave << 1) | lsb;
        let ops = self.chan[ch].ops;
        for &idx in ops.iter().take(2) {
            self.compute_rates(idx);
            self.compute_key_scale_level(idx);
        }
    }

    fn set_key_on(&mut self, ch: usize, on: bool) {
        let a = self.chan[ch].ops[0];
        let b = self.chan[ch].ops[1];
        self.op_set_key_on(a, on);
        self.op_set_key_on(b, on);
    }

    fn op_set_key_on(&mut self, idx: usize, on: bool) {
        let op = &mut self.op[idx];
        if op.key_on == on {
            return;
        }
        op.key_on = on;
        if on {
            if op.attack_rate == 15 {
                op.envelope_stage = ENV_DEC;
                op.envelope_level = 0;
            } else {
                op.envelope_stage = ENV_ATT;
            }
            op.phase = 0;
        } else if op.envelope_stage != ENV_OFF && op.envelope_stage != ENV_REL {
            op.envelope_stage = ENV_REL;
        }
    }

    fn op_output(
        &mut self,
        idx: usize,
        phase_step: u32,
        vibrato: i16,
        mut mod_: i16,
        fbshift: u16,
    ) -> i16 {
        let clock = self.clock;
        let tremolo_level = self.tremolo_level;
        let op = &mut self.op[idx];
        let mut step = phase_step;
        if op.vibrato_enable {
            step = step.wrapping_add(vibrato as i32 as u32);
        }
        op.phase = op
            .phase
            .wrapping_add((step.wrapping_mul(op.freq_mult_times2 as u32)) / 2);
        let trem = if op.tremolo_enable { tremolo_level } else { 0 };
        let level = ((op.envelope_level as i32
            + op.output_level as i32
            + op.key_scale_level as i32
            + trem as i32) as u16)
            << 3;
        match op.envelope_stage {
            ENV_ATT => {
                let tab = RATE_TABLES[op.attack_low][((clock >> op.attack_shift) & 7) as usize];
                let mut add_i = ((op.attack_add as i32 >> tab) * !(op.envelope_level as i32)) >> 3;
                let mut add = add_i as u16;
                if op.attack_rate == 0 {
                    add = 0;
                }
                if op.attack_mask != 0 && (clock & op.attack_mask) != 0 {
                    add = 0;
                }
                add_i = add as i32;
                op.envelope_level = (op.envelope_level as i32 + add_i) as i16;
                if op.envelope_level <= 0 {
                    op.envelope_level = 0;
                    op.envelope_stage = ENV_DEC;
                }
            }
            ENV_DEC => {
                let tab = RATE_TABLES[op.decay_low][((clock >> op.decay_shift) & 7) as usize];
                let mut add = op.decay_add >> tab;
                if op.decay_rate == 0 {
                    add = 0;
                }
                if op.decay_mask != 0 && (clock & op.decay_mask) != 0 {
                    add = 0;
                }
                op.envelope_level = (op.envelope_level as i32 + add as i32) as i16;
                if op.envelope_level >= op.sustain_level as i16 {
                    op.envelope_level = op.sustain_level as i16;
                    op.envelope_stage = ENV_SUS;
                }
            }
            ENV_SUS if op.sustain_mode => {}
            ENV_SUS | ENV_REL => {
                let tab = RATE_TABLES[op.release_low][((clock >> op.release_shift) & 7) as usize];
                let mut add = op.release_add >> tab;
                if op.release_rate == 0 {
                    add = 0;
                }
                if op.release_mask != 0 && (clock & op.release_mask) != 0 {
                    add = 0;
                }
                op.envelope_level = (op.envelope_level as i32 + add as i32) as i16;
                if op.envelope_level >= 0x1FF {
                    op.envelope_level = 0x1FF;
                    op.envelope_stage = ENV_OFF;
                    op.out = [0; 2];
                    return 0;
                }
            }
            _ => {
                op.out = [0; 2];
                return 0;
            }
        }
        if fbshift != 0 {
            let fb = ((op.out[0] as i32 + op.out[1] as i32) >> fbshift) as i16;
            mod_ = mod_.wrapping_add(fb);
        }
        let phase = ((op.phase >> 10) as u16).wrapping_add(mod_ as u16);
        let mut offset = (phase & 0xFF) as usize;
        let mut logsin: u16;
        let mut negate = false;
        match op.waveform {
            0 => {
                if phase & 0x100 != 0 {
                    offset ^= 0xFF;
                }
                logsin = self.log_sin_table[offset];
                negate = phase & 0x200 != 0;
            }
            1 => {
                if phase & 0x200 != 0 {
                    offset = 0;
                } else if phase & 0x100 != 0 {
                    offset ^= 0xFF;
                }
                logsin = self.log_sin_table[offset];
            }
            2 => {
                if phase & 0x100 != 0 {
                    offset ^= 0xFF;
                }
                logsin = self.log_sin_table[offset];
            }
            3 => {
                if phase & 0x100 != 0 {
                    offset = 0;
                }
                logsin = self.log_sin_table[offset];
            }
            4 => {
                if phase & 0x200 != 0 {
                    offset = 0;
                } else {
                    if phase & 0x80 != 0 {
                        offset ^= 0xFF;
                    }
                    offset = (offset + offset) & 0xFF;
                    negate = phase & 0x100 != 0;
                }
                logsin = self.log_sin_table[offset];
            }
            5 => {
                if phase & 0x200 != 0 {
                    offset = 0;
                } else {
                    offset = (offset + offset) & 0xFF;
                    if phase & 0x80 != 0 {
                        offset ^= 0xFF;
                    }
                }
                logsin = self.log_sin_table[offset];
            }
            6 => {
                logsin = 0;
                negate = phase & 0x200 != 0;
            }
            _ => {
                logsin = phase & 0x1FF;
                if phase & 0x200 != 0 {
                    logsin ^= 0x1FF;
                    negate = true;
                }
                logsin <<= 3;
            }
        }
        let mut mix = logsin.wrapping_add(level);
        if mix > 0x1FFF {
            mix = 0x1FFF;
        }
        let mut v = ((self.exp_table[(mix & 0xFF) as usize] as u32 + 1024) >> (mix >> 8)) as i16;
        v = v.wrapping_add(v);
        if negate {
            v = !v;
        }
        op.out[1] = op.out[0];
        op.out[0] = v;
        v
    }

    fn channel_output(&mut self, ch: usize) -> (i16, i16) {
        let c = self.chan[ch];
        if !c.enable {
            return (0, 0);
        }
        let mut vibrato = ((c.freq >> 7) & 7) as i32;
        if !self.vibrato_depth {
            vibrato >>= 1;
        }
        let clk = self.vibrato_clock;
        if clk & 3 == 0 {
            vibrato = 0;
        } else {
            if clk & 1 != 0 {
                vibrato >>= 1;
            }
            vibrato <<= c.octave;
            if clk & 4 != 0 {
                vibrato = -vibrato;
            }
        }
        let vibrato = vibrato as i16;
        let out: i16 = if c.modulation_type == 0 {
            let a = self.op_output(c.ops[0], c.phase_step, vibrato, 0, c.feedback_shift);
            self.op_output(c.ops[1], c.phase_step, vibrato, a, 0)
        } else {
            let a = self.op_output(c.ops[0], c.phase_step, vibrato, 0, c.feedback_shift);
            let b = self.op_output(c.ops[1], c.phase_step, vibrato, 0, 0);
            a.wrapping_add(b)
        };
        (
            if c.left_enable { out } else { 0 },
            if c.right_enable { out } else { 0 },
        )
    }

    fn output(&mut self) -> (i16, i16) {
        let mut leftmix: i32 = 0;
        let mut rightmix: i32 = 0;
        for i in 0..NUM_CHANNELS {
            let (l, r) = self.channel_output(i);
            leftmix += l as i32;
            rightmix += r as i32;
        }
        let left = leftmix.clamp(-0x8000, 0x7FFF) as i16;
        let right = rightmix.clamp(-0x8000, 0x7FFF) as i16;
        self.clock = self.clock.wrapping_add(1);
        self.tremolo_clock = (self.tremolo_clock + 1) % 13440;
        let tri = if self.tremolo_clock < 13440 / 2 {
            self.tremolo_clock
        } else {
            13440 - self.tremolo_clock
        };
        self.tremolo_level = tri / 256;
        if !self.tremolo_depth {
            self.tremolo_level >>= 2;
        }
        self.vibrato_tick = self.vibrato_tick.wrapping_add(1);
        if self.vibrato_tick >= 1024 {
            self.vibrato_tick = 0;
            self.vibrato_clock = (self.vibrato_clock + 1) & 7;
        }
        (left, right)
    }

    pub(crate) fn sample(&mut self) -> (i16, i16) {
        while self.sample_accum >= self.sample_rate {
            self.last_output = self.curr_output;
            let (l, r) = self.output();
            self.curr_output = [l, r];
            self.sample_accum -= self.sample_rate;
        }
        let omblend = self.sample_rate - self.sample_accum;
        let left = ((self.last_output[0] as i32 * omblend
            + self.curr_output[0] as i32 * self.sample_accum)
            / self.sample_rate) as i16;
        let right = ((self.last_output[1] as i32 * omblend
            + self.curr_output[1] as i32 * self.sample_accum)
            / self.sample_rate) as i16;
        self.sample_accum += OPL3_SAMPLE_RATE;
        (left, right)
    }
}

const OPL_CHANNELS: usize = 18;
const OPL_CHANNEL_CUT: u8 = 0x80;
const OPL_CHANNEL_MASK: u8 = 0x7F;
const OPL_CHANNEL_INVALID: u8 = 0xFF;
const KEYON_BIT: u8 = 0x20;
const CONNECTION_BIT: u8 = 0x01;
const VOICE_TO_LEFT: u8 = 0x10;
const VOICE_TO_RIGHT: u8 = 0x20;
const STEREO_BITS: u8 = VOICE_TO_LEFT | VOICE_TO_RIGHT;

const CHAN_TO_REG_OP: [u8; 9] = [0, 1, 2, 8, 9, 10, 16, 17, 18];

pub(crate) struct Opl {
    opal: Opal,
    key_on_block: [u8; OPL_CHANNELS],
    opl_to_chan: [u8; 256],
    chan_to_opl: [u8; 256],
    patches: [[u8; 12]; OPL_CHANNELS],
    active: bool,
}

impl Opl {
    pub(crate) fn new(sample_rate: i32) -> Self {
        let mut opl = Self {
            opal: Opal::new(sample_rate),
            key_on_block: [0; OPL_CHANNELS],
            opl_to_chan: [255; 256],
            chan_to_opl: [255; 256],
            patches: [[0; 12]; OPL_CHANNELS],
            active: false,
        };
        opl.port(0x105, 1);
        opl.port(0x104, 0);
        opl
    }

    fn port(&mut self, reg: u16, val: u8) {
        self.opal.port(reg, val);
    }

    fn channel_to_register(opl_ch: u8) -> u16 {
        if opl_ch < 9 {
            opl_ch as u16
        } else {
            ((opl_ch - 9) as u16) | 0x100
        }
    }

    fn operator_to_register(opl_ch: u8) -> u16 {
        if opl_ch < 9 {
            CHAN_TO_REG_OP[opl_ch as usize] as u16
        } else {
            CHAN_TO_REG_OP[(opl_ch - 9) as usize] as u16 | 0x100
        }
    }

    fn get_voice(&self, c: usize) -> u8 {
        if c >= 256 {
            return OPL_CHANNEL_INVALID;
        }
        let v = self.chan_to_opl[c];
        if v & OPL_CHANNEL_CUT != 0 || v == OPL_CHANNEL_INVALID {
            OPL_CHANNEL_INVALID
        } else {
            v & OPL_CHANNEL_MASK
        }
    }

    #[allow(dead_code)]
    pub(crate) fn is_active(&self, c: usize) -> bool {
        self.get_voice(c) != OPL_CHANNEL_INVALID
    }

    fn allocate_voice(&mut self, c: usize) -> u8 {
        if c >= 256 {
            return OPL_CHANNEL_INVALID;
        }
        let existing = self.chan_to_opl[c];
        if existing != OPL_CHANNEL_INVALID {
            if existing & OPL_CHANNEL_CUT == 0 {
                return existing;
            }
            let v = existing & OPL_CHANNEL_MASK;
            if self.opl_to_chan[v as usize] == OPL_CHANNEL_INVALID
                || self.opl_to_chan[v as usize] as usize == c
            {
                self.opl_to_chan[v as usize] = c as u8;
                self.chan_to_opl[c] = v;
                return v;
            }
        }
        let mut released = OPL_CHANNEL_INVALID;
        let mut released_cut = OPL_CHANNEL_INVALID;
        for opl_ch in 0..OPL_CHANNELS {
            if self.opl_to_chan[opl_ch] == OPL_CHANNEL_INVALID {
                self.opl_to_chan[opl_ch] = c as u8;
                self.chan_to_opl[c] = opl_ch as u8;
                return opl_ch as u8;
            } else if self.key_on_block[opl_ch] & KEYON_BIT == 0 {
                released = opl_ch as u8;
                let owner = self.opl_to_chan[opl_ch] as usize;
                if owner < 256 && self.chan_to_opl[owner] & OPL_CHANNEL_CUT != 0 {
                    released_cut = opl_ch as u8;
                }
            }
        }
        if released != OPL_CHANNEL_INVALID {
            if released_cut != OPL_CHANNEL_INVALID {
                released = released_cut;
            }
            let old_owner = self.opl_to_chan[released as usize] as usize;
            if old_owner < 256 {
                self.chan_to_opl[old_owner] = OPL_CHANNEL_INVALID;
            }
            self.opl_to_chan[released as usize] = c as u8;
            self.chan_to_opl[c] = released;
        }
        self.get_voice(c)
    }

    pub(crate) fn note_off(&mut self, c: usize) {
        let opl_ch = self.get_voice(c);
        if opl_ch == OPL_CHANNEL_INVALID {
            return;
        }
        self.key_on_block[opl_ch as usize] &= !KEYON_BIT;
        let value = self.key_on_block[opl_ch as usize];
        self.port(0xB0 | Self::channel_to_register(opl_ch), value);
    }

    #[allow(dead_code)]
    pub(crate) fn note_cut(&mut self, c: usize, unassign: bool) {
        let opl_ch = self.get_voice(c);
        if opl_ch == OPL_CHANNEL_INVALID {
            return;
        }
        self.note_off(c);
        self.volume(c, 0, false);
        if unassign && c < 256 {
            self.opl_to_chan[opl_ch as usize] = OPL_CHANNEL_INVALID;
            self.chan_to_opl[c] |= OPL_CHANNEL_CUT;
        }
    }

    pub(crate) fn frequency(
        &mut self,
        c: usize,
        milli_hertz: u32,
        key_off: bool,
        beating_oscillators: bool,
    ) {
        let opl_ch = self.get_voice(c);
        if opl_ch == OPL_CHANNEL_INVALID {
            return;
        }
        let mut fnum: u16 = 1023;
        let mut block: u8 = 7;
        if milli_hertz <= 6_208_431 {
            block = if milli_hertz > 3_104_215 {
                7
            } else if milli_hertz > 1_552_107 {
                6
            } else if milli_hertz > 776_053 {
                5
            } else if milli_hertz > 388_026 {
                4
            } else if milli_hertz > 194_013 {
                3
            } else if milli_hertz > 97_006 {
                2
            } else if milli_hertz > 48_503 {
                1
            } else {
                0
            };
            fnum = muldivr_unsigned(
                milli_hertz,
                1u32 << (20 - block),
                OPL3_SAMPLE_RATE as u32 * 1000,
            ) as u16;
        }
        if beating_oscillators {
            fnum = (fnum + (c as u16 & 3)).min(1023);
        }
        fnum |= (block as u16) << 10;
        let channel = Self::channel_to_register(opl_ch);
        self.key_on_block[opl_ch as usize] =
            (if key_off { 0 } else { KEYON_BIT }) | (fnum >> 8) as u8;
        self.port(0xA0 | channel, fnum as u8);
        let kb = self.key_on_block[opl_ch as usize];
        self.port(0xB0 | channel, kb);
        self.active = true;
    }

    fn calc_volume(tracker_vol: u8, ksl_volume: u8) -> u8 {
        if tracker_vol >= 63 {
            return ksl_volume;
        }
        let mut tv = tracker_vol;
        if tv > 0 {
            tv += 1;
        }
        let total = (ksl_volume & 0x3F) as u32;
        let level = 63u32 - ((63u32 - total) * tv as u32) / 64u32;
        (ksl_volume & 0xC0) | level as u8
    }

    pub(crate) fn volume(&mut self, c: usize, vol: u8, apply_to_modulator: bool) {
        let opl_ch = self.get_voice(c);
        if opl_ch == OPL_CHANNEL_INVALID {
            return;
        }
        let patch = self.patches[opl_ch as usize];
        let modulator = Self::operator_to_register(opl_ch);
        let carrier = modulator + 3;
        if patch[10] & CONNECTION_BIT != 0 || apply_to_modulator {
            let value = Self::calc_volume(vol, patch[2]);
            self.port(0x40 | modulator, value);
        }
        if !apply_to_modulator {
            let value = Self::calc_volume(vol, patch[3]);
            self.port(0x40 | carrier, value);
        }
    }

    pub(crate) fn pan(&mut self, c: usize, pan: i32) -> i8 {
        let opl_ch = self.get_voice(c);
        if opl_ch == OPL_CHANNEL_INVALID {
            return 0;
        }
        let patch = self.patches[opl_ch as usize];
        let mut fb_conn = patch[10] & !STEREO_BITS;
        if pan <= 170 {
            fb_conn |= VOICE_TO_LEFT;
        }
        if pan >= 85 {
            fb_conn |= VOICE_TO_RIGHT;
        }
        self.port(0xC0 | Self::channel_to_register(opl_ch), fb_conn);
        (if fb_conn & VOICE_TO_LEFT != 0 { -1 } else { 0 })
            + (if fb_conn & VOICE_TO_RIGHT != 0 { 1 } else { 0 })
    }

    pub(crate) fn patch(&mut self, c: usize, patch: &[u8; 12]) {
        let opl_ch = self.allocate_voice(c);
        if opl_ch == OPL_CHANNEL_INVALID {
            return;
        }
        self.patches[opl_ch as usize] = *patch;
        let modulator = Self::operator_to_register(opl_ch);
        let carrier = modulator + 3;
        for op in 0..2usize {
            let op_reg = if op != 0 { carrier } else { modulator };
            self.port(0x20 | op_reg, patch[op]);
            self.port(0x40 | op_reg, patch[2 + op]);
            self.port(0x60 | op_reg, patch[4 + op]);
            self.port(0x80 | op_reg, patch[6 + op]);
            self.port(0xE0 | op_reg, patch[8 + op]);
        }
        self.port(0xC0 | Self::channel_to_register(opl_ch), patch[10]);
    }

    pub(crate) fn sample(&mut self) -> (i16, i16) {
        self.opal.sample()
    }

    #[allow(dead_code)]
    pub(crate) fn reset(&mut self) {
        if self.active {
            for ch in 0..256 {
                self.note_cut(ch, true);
            }
            self.active = false;
        }
        self.key_on_block = [0; OPL_CHANNELS];
        self.opl_to_chan = [255; 256];
        self.chan_to_opl = [255; 256];
        self.port(0x105, 1);
        self.port(0x104, 0);
    }
}

fn muldivr_unsigned(a: u32, b: u32, c: u32) -> u32 {
    if c == 0 {
        return u32::MAX;
    }
    let v = ((a as u64) * (b as u64) + (c as u64) / 2) / (c as u64);
    v.min(u32::MAX as u64) as u32
}
