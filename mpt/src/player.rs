use crate::dsp::{gain_units, interpolate, InterpolationMode, SincTable};
use crate::module::{
    effect as fx, volume as vol, Cell, ChannelSetting, DuplicateCheckAction, DuplicateCheckType,
    Instrument, InstrumentFilterMode, Module, ModuleFormat, NewNoteAction, Note, OrderEntry,
    VolumeCommand,
};
use alloc::collections::{BTreeMap, BTreeSet};
use alloc::vec::Vec;

use crate::opl::Opl;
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

/// OpenMPT's XM period table for the non-linear (Amiga-like) period model.
const XM_PERIOD_TABLE: [u16; 104] = [
    907, 900, 894, 887, 881, 875, 868, 862, 856, 850, 844, 838, 832, 826, 820, 814, 808, 802, 796,
    791, 785, 779, 774, 768, 762, 757, 752, 746, 741, 736, 730, 725, 720, 715, 709, 704, 699, 694,
    689, 684, 678, 675, 670, 665, 660, 655, 651, 646, 640, 636, 632, 628, 623, 619, 614, 610, 604,
    601, 597, 592, 588, 584, 580, 575, 570, 567, 563, 559, 555, 551, 547, 543, 538, 535, 532, 528,
    524, 520, 516, 513, 508, 505, 502, 498, 494, 491, 487, 484, 480, 477, 474, 470, 467, 463, 460,
    457, 453, 450, 447, 443, 440, 437, 434, 431,
];

const XM_RETRIG_TABLE1: [i8; 16] = [0, 0, 0, 0, 0, 0, 10, 8, 0, 0, 0, 0, 0, 0, 24, 32];
const XM_RETRIG_TABLE2: [i8; 16] = [0, -1, -2, -4, -8, -16, 0, 0, 0, 1, 2, 4, 8, 16, 0, 0];

fn env_value(env: &crate::module::Envelope, position: i32, range_out: i32) -> i32 {
    let nodes = &env.nodes;
    if nodes.is_empty() {
        return 0;
    }
    const PREC: i32 = 1 << 16;
    let mut pt = nodes.len() - 1;
    for (i, node) in nodes.iter().enumerate().take(nodes.len() - 1) {
        if position <= node.tick as i32 {
            pt = i;
            break;
        }
    }
    let x2 = nodes[pt].tick as i32;
    let mut value;
    if position >= x2 {
        value = nodes[pt].value as i32 * PREC / 64;
    } else {
        value = 0;
        let mut x1 = 0;
        if pt > 0 {
            value = nodes[pt - 1].value as i32 * PREC / 64;
            x1 = nodes[pt - 1].tick as i32;
        }
        if x2 > x1 && position > x1 {
            let v2 = nodes[pt].value as i32 * PREC / 64;
            value += (position - x1) * (v2 - value) / (x2 - x1);
        }
    }
    value = value.clamp(0, PREC);
    (value * range_out + PREC / 2) / PREC
}

fn xm_linear_table(i: usize) -> u32 {
    libm::floor(535_232.0 * libm::exp2(-(i as f64) / 768.0)) as u32
}

fn xm_pan_table(pan: i32) -> i32 {
    if pan <= 0 {
        return 0;
    }
    let pan = pan.min(256);
    let v = libm::sqrt(pan as f64 / 256.0) * 65_536.0;
    libm::floor(v + 0.5) as i32
}

/// IT's GetVibratoDelta() with IT-compatible tables. Random waveforms use
/// the player PRNG rather than a fixed table.
fn it_vibrato_delta(kind: u8, position: u8, rng: &mut u32) -> i32 {
    match kind & 3 {
        0 => IT_SINUS[position as usize] as i32,
        1 => 64 - (position as i32 + 1) / 2,
        2 => {
            if position < 128 {
                64
            } else {
                0
            }
        }
        _ => random_bits(rng, 7) - 0x40,
    }
}

fn next_random(state: &mut u32) -> u32 {
    let mut x = *state;
    x ^= x << 13;
    x ^= x >> 17;
    x ^= x << 5;
    *state = x;
    x
}

fn random_bits(state: &mut u32, bits: u32) -> i32 {
    (next_random(state) >> (32 - bits)) as i32
}

fn random_i8(state: &mut u32) -> i8 {
    (next_random(state) >> 24) as u8 as i8
}

fn effective_pan(channel: &Channel, is_it: bool) -> i32 {
    if is_it && channel.surround {
        return 128;
    }
    let mut pan = channel.pan as i32;
    if is_it {
        pan = (pan + channel.pan_swing as i32).clamp(0, 256);
        let delta = ((channel.panbrello_offset as i32 * channel.panbrello_depth as i32) + 2) / 8;
        pan = (pan + delta).clamp(0, 256);
    }
    pan
}

fn get_vib_delta(kind: u8, position: u8) -> i32 {
    // Used by XM vibrato/tremolo. Only 64 entries are visible to FT2.
    let pos = (position & 0x3F) as i32;
    match kind & 3 {
        0 => MOD_SINUS[pos as usize] as i32,
        1 => (if pos < 32 { 0 } else { 255 }) - pos * 4,
        2 => {
            if pos < 32 {
                127
            } else {
                -127
            }
        }
        _ => {
            // OpenMPT's fixed 64-entry random waveform table.
            const RANDOM_TABLE: [i8; 64] = [
                98, -127, -43, 88, 102, 41, -65, -94, 125, 20, -71, -86, -70, -32, -16, -96, 17,
                72, 107, -5, 116, -69, -62, -40, 10, -61, 65, 109, -18, -38, -13, -76, -23, 88, 21,
                -94, 8, 106, 21, -112, 6, 109, 20, -88, -30, 9, -127, 118, 42, -34, 89, -4, -51,
                -72, 21, -29, 112, 123, 84, -101, -92, 98, -54, -95,
            ];
            RANDOM_TABLE[pos as usize] as i32
        }
    }
}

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

/// Note for a ProTracker period (period-4 units) and finetune, using
/// OpenMPT's truncating `GetNoteFromPeriod` lookup (the first note whose
/// period is not above the given period).
fn pt_note_from_period(period: f64, finetune: u8) -> u8 {
    for note in 0..=119u8 {
        if pt_period_from_note(note, finetune) <= period {
            return note;
        }
    }
    119
}

/// S3M C-4 periods for each semitone in an octave.
const FREQ_S3M_TABLE: [u16; 12] = [
    1712, 1616, 1524, 1440, 1356, 1280, 1208, 1140, 1076, 1016, 960, 907,
];

fn muldiv_unsigned(a: u32, b: u32, c: u32) -> u32 {
    if c == 0 {
        return u32::MAX;
    }
    (((a as u64) * (b as u64)) / (c as u64)).min(u32::MAX as u64) as u32
}

/// OpenMPT's GetPeriodFromNote() for tracker formats that use periods.
fn s3m_period_from_note(note: u8, c5_speed: u32, linear_slides: bool) -> u32 {
    let note = note.min(119) as u32;
    let base = FREQ_S3M_TABLE[(note % 12) as usize] as u32;
    if linear_slides {
        (base << 5) >> (note / 12)
    } else {
        let c5 = c5_speed.max(1).min(u32::MAX >> (note / 12));
        muldiv_unsigned(8363, base << 5, c5 << (note / 12))
    }
}

const IT_SINUS: [i8; 256] = [
    0, 2, 3, 5, 6, 8, 9, 11, 12, 14, 16, 17, 19, 20, 22, 23, 24, 26, 27, 29, 30, 32, 33, 34, 36,
    37, 38, 39, 41, 42, 43, 44, 45, 46, 47, 48, 49, 50, 51, 52, 53, 54, 55, 56, 56, 57, 58, 59, 59,
    60, 60, 61, 61, 62, 62, 62, 63, 63, 63, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 64, 63, 63, 63,
    62, 62, 62, 61, 61, 60, 60, 59, 59, 58, 57, 56, 56, 55, 54, 53, 52, 51, 50, 49, 48, 47, 46, 45,
    44, 43, 42, 41, 39, 38, 37, 36, 34, 33, 32, 30, 29, 27, 26, 24, 23, 22, 20, 19, 17, 16, 14, 12,
    11, 9, 8, 6, 5, 3, 2, 0, -2, -3, -5, -6, -8, -9, -11, -12, -14, -16, -17, -19, -20, -22, -23,
    -24, -26, -27, -29, -30, -32, -33, -34, -36, -37, -38, -39, -41, -42, -43, -44, -45, -46, -47,
    -48, -49, -50, -51, -52, -53, -54, -55, -56, -56, -57, -58, -59, -59, -60, -60, -61, -61, -62,
    -62, -62, -63, -63, -63, -64, -64, -64, -64, -64, -64, -64, -64, -64, -64, -64, -63, -63, -63,
    -62, -62, -62, -61, -61, -60, -60, -59, -59, -58, -57, -56, -56, -55, -54, -53, -52, -51, -50,
    -49, -48, -47, -46, -45, -44, -43, -42, -41, -39, -38, -37, -36, -34, -33, -32, -30, -29, -27,
    -26, -24, -23, -22, -20, -19, -17, -16, -14, -12, -11, -9, -8, -6, -5, -3, -2,
];
const IT_FINE_UP: [u32; 16] = [
    65536, 65595, 65654, 65714, 65773, 65832, 65892, 65951, 66011, 66071, 66130, 66190, 66250,
    66309, 66369, 66429,
];
const IT_FINE_DOWN: [u32; 16] = [
    65535, 65477, 65418, 65359, 65300, 65241, 65182, 65123, 65065, 65006, 64947, 64888, 64830,
    64772, 64713, 64645,
];
const IT_LINEAR_UP: [u32; 256] = [
    65536, 65773, 66011, 66250, 66489, 66730, 66971, 67213, 67456, 67700, 67945, 68191, 68438,
    68685, 68933, 69183, 69433, 69684, 69936, 70189, 70443, 70698, 70953, 71210, 71468, 71726,
    71985, 72246, 72507, 72769, 73032, 73297, 73562, 73828, 74095, 74363, 74632, 74902, 75172,
    75444, 75717, 75991, 76266, 76542, 76819, 77096, 77375, 77655, 77936, 78218, 78501, 78785,
    79069, 79355, 79642, 79930, 80220, 80510, 80801, 81093, 81386, 81681, 81976, 82273, 82570,
    82869, 83169, 83469, 83771, 84074, 84378, 84683, 84990, 85297, 85606, 85915, 86226, 86538,
    86851, 87165, 87480, 87796, 88114, 88433, 88752, 89073, 89396, 89719, 90043, 90369, 90696,
    91024, 91353, 91684, 92015, 92348, 92682, 93017, 93354, 93691, 94030, 94370, 94711, 95054,
    95398, 95743, 96089, 96436, 96785, 97135, 97487, 97839, 98193, 98548, 98905, 99262, 99621,
    99982, 100343, 100706, 101070, 101436, 101803, 102171, 102540, 102911, 103283, 103657, 104032,
    104408, 104786, 105165, 105545, 105927, 106310, 106694, 107080, 107468, 107856, 108246, 108638,
    109031, 109425, 109821, 110218, 110617, 111017, 111418, 111821, 112226, 112631, 113039, 113448,
    113858, 114270, 114683, 115098, 115514, 115932, 116351, 116772, 117194, 117618, 118043, 118470,
    118899, 119329, 119760, 120194, 120628, 121065, 121502, 121942, 122383, 122825, 123270, 123715,
    124163, 124612, 125063, 125515, 125969, 126425, 126882, 127341, 127801, 128263, 128727, 129193,
    129660, 130129, 130600, 131072, 131546, 132022, 132499, 132978, 133459, 133942, 134427, 134913,
    135401, 135890, 136382, 136875, 137370, 137867, 138366, 138866, 139368, 139872, 140378, 140886,
    141395, 141907, 142420, 142935, 143452, 143971, 144491, 145014, 145539, 146065, 146593, 147123,
    147655, 148189, 148725, 149263, 149803, 150345, 150889, 151434, 151982, 152532, 153083, 153637,
    154193, 154750, 155310, 155872, 156435, 157001, 157569, 158139, 158711, 159285, 159861, 160439,
    161019, 161602, 162186, 162773, 163361, 163952, 164545,
];
const IT_LINEAR_DOWN: [u32; 256] = [
    65536, 65300, 65065, 64830, 64596, 64364, 64132, 63901, 63670, 63441, 63212, 62984, 62757,
    62531, 62306, 62081, 61858, 61635, 61413, 61191, 60971, 60751, 60532, 60314, 60097, 59880,
    59664, 59449, 59235, 59022, 58809, 58597, 58386, 58176, 57966, 57757, 57549, 57341, 57135,
    56929, 56724, 56519, 56316, 56113, 55911, 55709, 55508, 55308, 55109, 54910, 54713, 54515,
    54319, 54123, 53928, 53734, 53540, 53347, 53155, 52963, 52773, 52582, 52393, 52204, 52016,
    51829, 51642, 51456, 51270, 51085, 50901, 50718, 50535, 50353, 50172, 49991, 49811, 49631,
    49452, 49274, 49097, 48920, 48743, 48568, 48393, 48218, 48044, 47871, 47699, 47527, 47356,
    47185, 47015, 46846, 46677, 46509, 46341, 46174, 46008, 45842, 45677, 45512, 45348, 45185,
    45022, 44859, 44698, 44537, 44376, 44216, 44057, 43898, 43740, 43582, 43425, 43269, 43113,
    42958, 42803, 42649, 42495, 42342, 42189, 42037, 41886, 41735, 41584, 41434, 41285, 41136,
    40988, 40840, 40693, 40547, 40400, 40255, 40110, 39965, 39821, 39678, 39535, 39392, 39250,
    39109, 38968, 38828, 38688, 38548, 38409, 38271, 38133, 37996, 37859, 37722, 37586, 37451,
    37316, 37181, 37047, 36914, 36781, 36648, 36516, 36385, 36254, 36123, 35993, 35863, 35734,
    35605, 35477, 35349, 35221, 35095, 34968, 34842, 34716, 34591, 34467, 34343, 34219, 34095,
    33973, 33850, 33728, 33607, 33486, 33365, 33245, 33125, 33005, 32887, 32768, 32650, 32532,
    32415, 32298, 32182, 32066, 31950, 31835, 31720, 31606, 31492, 31379, 31266, 31153, 31041,
    30929, 30817, 30706, 30596, 30485, 30376, 30266, 30157, 30048, 29940, 29832, 29725, 29618,
    29511, 29405, 29299, 29193, 29088, 28983, 28879, 28774, 28671, 28567, 28464, 28362, 28260,
    28158, 28056, 27955, 27855, 27754, 27654, 27554, 27455, 27356, 27258, 27159, 27062, 26964,
    26867, 26770, 26674, 26577, 26482, 26386, 26291, 26196, 26102,
];

/// OpenMPT's GetPeriodFromNote() for IT, where periods are Hertz.
fn it_note_frequency(note: u8, c5_speed: u32) -> u32 {
    let note = note.min(119) as u32;
    let c5 = c5_speed.max(1);
    let octave = note / 12;
    let ratio = IT_LINEAR_UP[((note % 12) * 16) as usize] as u64;
    let freq = ((c5 as u64) * (ratio << octave.min(20))) / ((65536u64) << 5);
    freq.min(i32::MAX as u64) as u32
}

fn muldivr64(a: u32, b: u32, c: u32) -> u32 {
    if c == 0 {
        return 0;
    }
    let v = ((a as u64) * (b as u64) + (c as u64) / 2) / (c as u64);
    v.min(u32::MAX as u64) as u32
}

fn it_tone_porta_call(
    channel: &mut Channel,
    mut param: u8,
    moving: bool,
    is_it: bool,
    it_hertz: bool,
    linear_slides: bool,
    shared_memory: bool,
) {
    if is_it && shared_memory {
        if param == 0 {
            param = channel.porta_up;
        }
        channel.porta_up = param;
        channel.porta_down = param;
    }
    if param != 0 {
        channel.porta_speed = param;
    }
    if !moving {
        return;
    }
    let p = channel.porta_speed;
    let Some(target) = channel.s3m_target else {
        return;
    };
    if channel.s3m_period <= 0.0 || p == 0 {
        return;
    }
    if it_hertz {
        let mut f = channel.s3m_period as u32;
        let target_u = target as u32;
        if f < target_u {
            it_freq_slide(&mut f, (p as i32) * 4, linear_slides, true);
            if f > target_u {
                f = target_u;
            }
        } else if f > target_u {
            it_freq_slide(&mut f, -(p as i32) * 4, linear_slides, true);
            if f < target_u {
                f = target_u;
            }
        }
        channel.s3m_period = f.max(1) as f64;
        if f == target_u {
            channel.s3m_target = None;
        }
    } else if is_it {
        let target_u = target as u32;
        let mut period = channel.s3m_period as u32;
        let amount = (p as i32) * 4;
        if period < target_u {
            it_period_slide(&mut period, -amount, linear_slides);
            if period > target_u {
                period = target_u;
            }
        } else if period > target_u {
            it_period_slide(&mut period, amount, linear_slides);
            if period < target_u {
                period = target_u;
            }
        }
        channel.s3m_period = period.max(1) as f64;
        if period == target_u {
            channel.s3m_target = None;
        }
    } else {
        let step = p as f64 * 4.0;
        if channel.s3m_period < target {
            channel.s3m_period = (channel.s3m_period + step).min(target);
        } else if channel.s3m_period > target {
            channel.s3m_period = (channel.s3m_period - step).max(target);
        }
    }
}

/// IT's DoFreqSlide() in frequency domain (kPeriodsAreHertz). Returns true
/// when a non-tone-porta slide drove the frequency to zero (note fade).
fn it_freq_slide(freq: &mut u32, amount: i32, linear_slides: bool, tone_porta: bool) -> bool {
    if *freq == 0 || amount == 0 {
        return false;
    }
    let old = *freq;
    if linear_slides {
        let n = amount.unsigned_abs().min(255 * 4) as usize;
        let table = if amount > 0 {
            if n < 16 {
                IT_FINE_UP[n]
            } else {
                IT_LINEAR_UP[n / 4]
            }
        } else if n < 16 {
            IT_FINE_DOWN[n]
        } else {
            IT_LINEAR_DOWN[n / 4]
        };
        *freq = muldivr64(*freq, table, 65536);
        if *freq == old {
            // kPeriodsAreHertz == (amount > 0)
            if amount > 0 {
                *freq = freq.saturating_add(1);
            } else if *freq > 1 {
                *freq -= 1;
            }
        }
        if *freq == 0 {
            *freq = 1;
            return false;
        }
        return false;
    }
    const C: u64 = 1712 * 8363;
    if amount < 0 {
        let denom = (*freq as u64) * amount.unsigned_abs() as u64 + C;
        *freq = ((C * *freq as u64) / denom).min(i32::MAX as u64) as u32;
    } else {
        let div = C as i64 - *freq as i64 * amount as i64;
        if div <= 0 {
            if tone_porta {
                *freq = i32::MAX as u32;
                return false;
            }
            *freq = 0;
            return true;
        }
        *freq = ((C * *freq as u64) / div as u64).min(i32::MAX as u64) as u32;
    }
    if *freq < 1 {
        *freq = 1;
    }
    false
}

/// IT period-domain DoFreqSlide (kPeriodsAreHertz == false).
fn it_period_slide(period: &mut u32, amount: i32, linear_slides: bool) {
    if *period == 0 || amount == 0 {
        return;
    }
    if linear_slides {
        let old = *period;
        let n = amount.unsigned_abs().min(255 * 4) as usize;
        let table = if amount > 0 {
            if n < 16 {
                IT_FINE_DOWN[n]
            } else {
                IT_LINEAR_DOWN[n / 4]
            }
        } else if n < 16 {
            IT_FINE_UP[n]
        } else {
            IT_LINEAR_UP[n / 4]
        };
        *period = muldivr64(*period, table, 65536).max(1);
        if *period == old {
            if amount < 0 {
                *period = period.saturating_add(1);
            } else if *period > 1 {
                *period -= 1;
            }
        }
    } else {
        let next = *period as i64 - amount as i64;
        *period = next.max(1) as u32;
    }
}

fn note_period_for(
    note: u8,
    c5_speed: u32,
    format: ModuleFormat,
    linear_slides: bool,
    it_hertz: bool,
) -> u32 {
    if matches!(format, ModuleFormat::It | ModuleFormat::S3m) && it_hertz {
        it_note_frequency(note, c5_speed)
    } else {
        s3m_period_from_note(note, c5_speed, linear_slides)
    }
}

/// Frequency in 1/16 Hz units for S3M/IT notes, matching OpenMPT's
/// GetFreqFromPeriod() truncation.
fn s3m_frequency_fixed(note: u8, c5_speed: u32, linear_slides: bool) -> u32 {
    let period = s3m_period_from_note(note, c5_speed, linear_slides);
    if period == 0 {
        return 0;
    }
    let c5 = if linear_slides { c5_speed.max(1) } else { 8363 };
    muldiv_unsigned(c5, 1712u32 << 12, period << 8)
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

fn sample_finetune_nibble(sample: &crate::module::Sample) -> u8 {
    (((sample.finetune as i32) / 16) & 0x0F) as u8
}

/// Output settings for a [`Player`].
///
/// The struct is `#[non_exhaustive]`: start from [`RenderConfig::default`] and
/// change the fields you need.
#[derive(Debug, Clone, Copy)]
#[non_exhaustive]
pub struct RenderConfig {
    /// Output sample rate in Hz. Defaults to 48000.
    pub sample_rate: f64,
    /// Resampling interpolation. Defaults to [`InterpolationMode::WindowedSinc8`].
    pub interpolation: InterpolationMode,
    /// Micro-fade length in output frames for note starts, cuts and abrupt
    /// volume/pan jumps. 0 disables ramping. Defaults to 32.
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

/// Current playback position, as returned by [`Player::position`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Position {
    /// Index into the module's order list.
    pub order: usize,
    /// Row within the current pattern.
    pub row: u16,
    /// Tick within the current row.
    pub tick: u16,
}

#[derive(Clone)]
struct Channel {
    voice: Voice,
    /// Pattern channel that owns this NNA background voice (usize::MAX for main channels).
    master_ch: usize,
    instrument: u8,
    /// Last IT instrument number stored by a pattern cell (including invalid ones).
    old_instrument: u8,
    /// Shared IT volume-column fine/slide parameter memory.
    old_vol_param: u8,
    /// IT sample increment was zeroed by a note cut / SCx.
    it_stopped: bool,
    /// Last triggered IT note (raw 0..119); survives note cuts.
    it_last_note: u8,
    /// Last Zxx value seen by a MIDI macro.
    it_last_zxx_param: u8,
    /// Current IT combined sample * instrument global volume (0..64).
    it_ins_vol: u8,
    /// IT new-note action copied from the last instrument that changed the channel.
    it_nna: NewNoteAction,
    muted: bool,
    /// The last note trigger or retrigger was muted, so the channel stays
    /// silent until an unmuted trigger.
    muted_note: bool,
    surround: bool,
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
    /// Force an immediate volume/pan change for this tick (MOD quirk).
    fast_ramp: bool,
    /// Note from an out-of-range note delay, used on the next row.
    carry_note: Option<u8>,
    /// Second-tick tempo change memory (ProTracker).
    deferred_tempo: Option<u16>,
    /// Base pitch in semitones relative to the sample's C-5 rate for non-MOD,
    /// or extra pitch offset.
    pitch: f64,
    volume: u8,         // 0..=64
    channel_volume: u8, // IT MIDI/channel volume scale (0..=64)
    chn_vol_slide: u8,
    restore_pan: Option<(u8, bool)>,
    pan: u8, // 0..=255
    effect: u8,
    param: u8,
    row_has_note: bool,
    porta_up: u8,
    porta_down: u8,
    porta_speed: u8,
    porta_target: Option<f64>,
    porta_target_period: Option<f64>,
    s3m_period: f64,
    s3m_target: Option<f64>,
    s3m_paused: bool,
    adlib_keyoff: bool,
    last_freq_fixed: u32,
    s3m_arpeggio: u8,
    s3m_arp_last_note: i16,
    s3m_arp_active: bool,
    vol_slide: u8,
    fine_vol: u8,
    vib_speed: u8,
    vib_depth: u8,
    vib_pos: u8,
    it_vib_amount: i32,
    it_vib_amount2: i32,
    vib_active: bool,
    it_vol_env_disabled: bool,
    auto_vib_pos: u32,
    auto_vib_depth: i32,
    trm_speed: u8,
    trm_depth: u8,
    trm_pos: u8,
    panbrello_type: u8,
    panbrello_speed: u8,
    panbrello_depth: u8,
    panbrello_pos: u8,
    panbrello_offset: i8,
    panbrello_random_memory: i8,
    pan_swing: i16,
    tremor_param: u8,
    tremor_count: u8,
    it_env_pos: [i32; 3],
    it_env_vol: u16,
    it_env_pan: i32,
    it_pitch_env_val: i32,
    it_keyoff: bool,
    it_notefade: bool,
    it_old_keyoff: bool,
    it_fadeout_vol: i32,
    it_fadeout_gain: i32,
    tremor_off: bool,
    retrig_param: u8,
    retrig_count: u8,
    old_cmd_ex: u8,
    tempo_memory: u8,
    tempo_slide_step: i16,
    global_vol_slide: u8,
    tremolo_delta: i16,
    offset_memory: u32,
    hi_offset: u8,
    /// Stacked ProTracker sample offset used by notes without an instrument.
    prev_note_offset: u32,
    cut_tick: Option<u16>,
    vol_col_op: u8,
    vol_col_param: u8,
    loop_start: u16,
    loop_count: u8,

    // -- IT filter / MIDI macro state ---------------------------------------
    active_macro: u8,
    it_cutoff: u8,
    it_resonance: u8,
    it_filter_hp: bool,
    it_filter_enabled: bool,
    it_filter_a0: i64,
    it_filter_b0: i64,
    it_filter_b1: i64,
    it_filter_y: [[i64; 2]; 2],
    it_filter_env_mod: i32,
    it_trigger_note: bool,

    // -- XM / FT2 state -----------------------------------------------------
    xm_instrument: Option<usize>,
    /// Last valid pattern note (AST numbering, 12 = C-5).
    xm_new_note: Option<u8>,
    xm_new_ins: u8,
    xm_note: i32,
    xm_transpose: i32,
    xm_finetune: i32,
    xm_period: i32,
    xm_target: i32,
    xm_porta_reached: bool,
    xm_porta_slide: u16,
    xm_old_porta_up: u8,
    xm_old_porta_down: u8,
    xm_old_fine_porta: u8,
    xm_old_extra_fine: u8,
    xm_old_fine_vol: u8,
    xm_old_volume_slide: u8,
    xm_old_pan_slide: u8,
    xm_volume: i32,
    xm_pan: i32,
    xm_vol_env_pos: i32,
    xm_pan_env_pos: i32,
    xm_vol_env_enabled: bool,
    xm_pan_env_enabled: bool,
    xm_vol_env_sustain: bool,
    xm_keyoff: bool,
    xm_notefade: bool,
    xm_fadeout: i32,
    xm_stop_countdown: i32,
    xm_tremor_count: u8,
    xm_tremor_param: u8,
    xm_retrig_count: u8,
    xm_retrig_param: u8,
    xm_command: u8,
    xm_arpeggio: u8,
    xm_vib_enabled: bool,
    xm_trem_enabled: bool,
    xm_vib_type: u8,
    xm_trem_type: u8,
    xm_tremolo_delta: i32,
    xm_glissando: bool,
    xm_porta_active: bool,
    xm_fast_ramp: bool,
    xm_filter_enabled: bool,
    xm_cutoff: u8,
    xm_resonance: u8,
    xm_filter_a0: i64,
    xm_filter_b0: i64,
    xm_filter_b1: i64,
    xm_filter_y: [[i64; 2]; 2],
}

impl Channel {
    fn reset_it_fadeout(&mut self) {
        self.it_fadeout_vol = 65_536;
        self.it_fadeout_gain = 65_536;
    }

    fn reset_it_envelopes(&mut self) {
        self.it_env_pos = [0; 3];
        self.reset_it_fadeout();
    }

    fn reset_it_env_positions(&mut self) {
        self.it_env_pos = [0; 3];
    }

    fn new(setting: &ChannelSetting) -> Self {
        Self {
            voice: Voice::new(),
            master_ch: usize::MAX,
            instrument: 0,
            old_instrument: 0,
            old_vol_param: 0,
            it_stopped: false,
            it_last_note: 0,
            it_last_zxx_param: 0xFF,
            it_ins_vol: 64,
            it_nna: NewNoteAction::Cut,
            muted: setting.muted,
            muted_note: false,
            surround: setting.surround,
            sample: None,
            note: 0,
            mod_period: 0.0,
            mod_finetune: 0,
            new_instrument: 0,
            fast_ramp: false,
            carry_note: None,
            deferred_tempo: None,
            pitch: 0.0,
            volume: if setting.muted {
                0
            } else {
                setting.initial_volume.min(64)
            },
            channel_volume: if setting.muted {
                0
            } else {
                setting.initial_volume.min(64)
            },
            chn_vol_slide: 0,
            restore_pan: None,
            pan: setting.initial_pan,
            effect: 0,
            param: 0,
            row_has_note: false,
            porta_up: 0,
            porta_down: 0,
            porta_speed: 0,
            porta_target: None,
            porta_target_period: None,
            s3m_period: 0.0,
            s3m_target: None,
            s3m_paused: false,
            adlib_keyoff: false,
            last_freq_fixed: 0,
            s3m_arpeggio: 0,
            s3m_arp_last_note: 0,
            s3m_arp_active: false,
            vol_slide: 0,
            fine_vol: 0,
            vib_speed: 0,
            vib_depth: 0,
            vib_pos: 0,
            it_vib_amount: 0,
            it_vib_amount2: 0,
            vib_active: false,
            it_vol_env_disabled: false,
            auto_vib_pos: 0,
            auto_vib_depth: 0,
            trm_speed: 0,
            trm_depth: 0,
            trm_pos: 0,
            panbrello_type: 0,
            panbrello_speed: 0,
            panbrello_depth: 0,
            panbrello_pos: 0,
            panbrello_offset: 0,
            panbrello_random_memory: 0,
            pan_swing: 0,
            tremor_param: 0,
            tremor_count: 0,
            it_env_pos: [0; 3],
            it_env_vol: 256,
            it_env_pan: -1,
            it_pitch_env_val: 0,
            it_keyoff: false,
            it_notefade: false,
            it_old_keyoff: false,
            it_fadeout_vol: 65_536,
            it_fadeout_gain: 65_536,
            tremor_off: false,
            retrig_param: 0,
            retrig_count: 0,
            old_cmd_ex: 0,
            tempo_memory: 0,
            tempo_slide_step: 0,
            global_vol_slide: 0,
            tremolo_delta: 0,
            offset_memory: 0,
            hi_offset: 0,
            prev_note_offset: 0,
            cut_tick: None,
            vol_col_op: 0,
            vol_col_param: 0,
            loop_start: 0,
            loop_count: 0,
            active_macro: 0,
            it_cutoff: 127,
            it_resonance: 0,
            it_filter_hp: false,
            it_filter_enabled: false,
            it_filter_a0: 0,
            it_filter_b0: 0,
            it_filter_b1: 0,
            it_filter_y: [[0; 2]; 2],
            it_filter_env_mod: 256,
            it_trigger_note: false,
            xm_instrument: None,
            xm_new_note: None,
            xm_new_ins: 0,
            xm_note: -1,
            xm_transpose: 0,
            xm_finetune: 0,
            xm_period: 0,
            xm_target: 0,
            xm_porta_reached: false,
            xm_porta_slide: 0,
            xm_old_porta_up: 0,
            xm_old_porta_down: 0,
            xm_old_fine_porta: 0,
            xm_old_extra_fine: 0,
            xm_old_fine_vol: 0,
            xm_old_volume_slide: 0,
            xm_old_pan_slide: 0,
            xm_volume: if setting.muted {
                0
            } else {
                setting.initial_volume.min(64) as i32 * 4
            },
            xm_pan: setting.initial_pan as i32,
            xm_vol_env_pos: 0,
            xm_pan_env_pos: 0,
            xm_vol_env_enabled: false,
            xm_pan_env_enabled: false,
            xm_vol_env_sustain: false,
            xm_keyoff: false,
            xm_notefade: false,
            xm_fadeout: 65_536,
            xm_stop_countdown: -1,
            xm_tremor_count: 0,
            xm_tremor_param: 0,
            xm_retrig_count: 0,
            xm_retrig_param: 0,
            xm_command: 0,
            xm_arpeggio: 0,
            xm_vib_enabled: false,
            xm_trem_enabled: false,
            xm_vib_type: 0,
            xm_trem_type: 0,
            xm_tremolo_delta: 0,
            xm_glissando: false,
            xm_porta_active: false,
            xm_fast_ramp: false,
            xm_filter_enabled: false,
            xm_cutoff: 127,
            xm_resonance: 0,
            xm_filter_a0: 0,
            xm_filter_b0: 0,
            xm_filter_b1: 0,
            xm_filter_y: [[0; 2]; 2],
        }
    }
}

fn smooth_param(current: f32, target: u8, is_smooth: bool, ticks_left: u32) -> u8 {
    if !is_smooth || ticks_left <= 1 {
        return target;
    }
    let step = (target as f32 - current) / ticks_left as f32;
    libm::roundf(current + step).clamp(0.0, 255.0) as u8
}

struct ItMacroCtx {
    channel: usize,
    num_channels: usize,
    last_note: u8,
    last_zxx: u8,
    smooth: bool,
    ticks_left: u32,
    volume: i32,
    calc_volume: i32,
    channel_volume: i32,
    ins_vol: i32,
    global_volume: i32,
    pan: i32,
    real_pan: i32,
    old_offset: u32,
}

impl Default for ItMacroCtx {
    fn default() -> Self {
        Self {
            channel: 0,
            num_channels: 0,
            last_note: 0,
            last_zxx: 0xFF,
            smooth: false,
            ticks_left: 1,
            volume: 64 * 4,
            calc_volume: 64 * 256,
            channel_volume: 64,
            ins_vol: 64,
            global_volume: 256,
            pan: 128,
            real_pan: 128,
            old_offset: 0,
        }
    }
}

struct ItMacroOut {
    bytes: Vec<u8>,
    last_zxx: Option<u8>,
}

fn expand_it_macro_ctx(m: &[u8], param: u8, ctx: &ItMacroCtx) -> ItMacroOut {
    let mut out: Vec<u8> = Vec::new();
    let mut first_nibble = true;
    let mut update_zxx: Option<u8> = None;
    let mut smooth_update: Option<u8> = None;
    for &ch in m {
        let mut is_nibble;
        let mut data: u8;
        if ch.is_ascii_digit() {
            is_nibble = true;
            data = ch - b'0';
        } else if (b'A'..=b'F').contains(&ch) {
            is_nibble = true;
            data = ch - b'A' + 10;
        } else {
            is_nibble = false;
            match ch {
                b'c' => {
                    is_nibble = true;
                    data = 0;
                }
                b'n' => data = ctx.last_note.min(119),
                b'v' => {
                    let vol = (ctx.volume.clamp(0, 256) as i64
                        * ctx.global_volume as i64
                        * ctx.channel_volume as i64
                        * ctx.ins_vol as i64)
                        / (1 << 20);
                    data = (vol / 2).clamp(1, 127) as u8;
                }
                b'u' => {
                    let vol = (ctx.calc_volume as i64
                        * ctx.global_volume as i64
                        * ctx.channel_volume as i64
                        * ctx.ins_vol as i64)
                        / (1 << 26);
                    data = (vol / 2).clamp(1, 127) as u8;
                }
                b'x' => data = (ctx.pan / 2).clamp(0, 127) as u8,
                b'y' => data = (ctx.real_pan / 2).clamp(0, 127) as u8,
                b'a' | b'b' | b'p' => data = 0,
                b'o' => data = ((ctx.old_offset >> 8) & 0xFF) as u8,
                b'h' => {
                    let h = if ctx.channel >= ctx.num_channels {
                        0
                    } else {
                        ctx.channel
                    };
                    data = (h & 0x7F) as u8;
                }
                b'm' => data = 0,
                b'z' => {
                    data = param;
                    let internal =
                        out.len() >= 3 && out[out.len() - 3] == 0xF0 && out[out.len() - 2] >= 0xF0;
                    if ctx.smooth && ctx.last_zxx < 0x80 && !internal {
                        data = smooth_param(ctx.last_zxx as f32, data, true, ctx.ticks_left);
                        smooth_update = Some(data);
                        update_zxx = Some(0x80);
                    } else if update_zxx.is_none() {
                        update_zxx = Some(data);
                    }
                }
                b's' => {
                    let mut start = out.len();
                    while start > 0 {
                        start -= 1;
                        if out[start] == 0xF0 {
                            break;
                        }
                    }
                    if out.len() >= start + 5 && out.get(start) == Some(&0xF0) {
                        let mut sum = 0u8;
                        for &b in &out[start + 5..out.len()] {
                            sum = sum.wrapping_add(b);
                        }
                        data = ((!sum).wrapping_add(1)) & 0x7F;
                    } else {
                        continue;
                    }
                }
                _ => continue,
            }
        }
        if is_nibble {
            if first_nibble {
                out.push(data);
            } else {
                if let Some(last) = out.last_mut() {
                    *last = (*last << 4) | data;
                }
            }
            first_nibble = !first_nibble;
        } else {
            if !first_nibble {
                first_nibble = true;
            }
            out.push(data);
        }
    }
    let last_zxx = match update_zxx {
        Some(0x80) => smooth_update,
        Some(v) if v < 0x80 => Some(v),
        _ => None,
    };
    ItMacroOut {
        bytes: out,
        last_zxx,
    }
}

#[cfg(test)]
fn expand_it_macro(m: &[u8], z: u8) -> Vec<u8> {
    expand_it_macro_ctx(m, z, &ItMacroCtx::default()).bytes
}

fn filter_sample(
    y: &mut [[i64; 2]; 2],
    channel: usize,
    a0: i64,
    b0: i64,
    b1: i64,
    hp: bool,
    sample: f32,
) -> f32 {
    let input = (sample as f64 * 32768.0) as i64 * 256;
    let clip = |v: i64| v.clamp(-16_777_216, 16_776_704);
    let y0 = clip(y[channel][0]);
    let y1 = clip(y[channel][1]);
    let sum = input * a0 + y0 * b0 + y1 * b1 + (1 << 23);
    let val = sum >> 24;
    y[channel][1] = y[channel][0];
    y[channel][0] = if hp { val - input } else { val };
    let out = val / 256;
    out as f32 / 32768.0
}

fn it_apply_auto_vibrato(
    period: &mut u32,
    state_pos: &mut u32,
    state_depth: &mut i32,
    vib: crate::module::AutoVibrato,
    use_freq: bool,
    rng: &mut u32,
) -> i32 {
    if vib.depth == 0 || vib.rate == 0 {
        return 0;
    }
    let vibpos = (*state_pos & 0xFF) as usize;
    let mut adepth = *state_depth + vib.sweep as i32;
    adepth = adepth.min(vib.depth as i32 * 256);
    *state_depth = adepth;
    adepth /= 256;
    *state_pos = state_pos.wrapping_add(vib.rate as u32);
    let mut vdelta: i32 = match vib.waveform {
        1 => {
            if vibpos < 128 {
                64
            } else {
                0
            }
        }
        2 => ((vibpos as i32 + 1) / 2) - 64,
        3 => 64 - (vibpos as i32 + 1) / 2,
        4 => random_bits(rng, 7) - 0x40,
        _ => IT_SINUS[vibpos] as i32,
    };
    vdelta = (vdelta * adepth) / 64;
    let l = vdelta.unsigned_abs() as usize;
    let (up, down, fine_up, fine_down) = if use_freq {
        (&IT_LINEAR_UP, &IT_LINEAR_DOWN, &IT_FINE_UP, &IT_FINE_DOWN)
    } else {
        (&IT_LINEAR_DOWN, &IT_LINEAR_UP, &IT_FINE_DOWN, &IT_FINE_UP)
    };
    let mut p = (*period).min(u32::MAX / 256) * 256;
    let table_main = if vdelta < 0 { down } else { up };
    let table_fine = if vdelta < 0 { fine_down } else { fine_up };
    let mut delta = ((p as u64 * table_main[l / 4] as u64) / 0x10000) as i64 - p as i64;
    if l & 3 != 0 {
        delta += ((p as u64 * table_fine[l & 3] as u64) / 0x10000) as i64 - p as i64;
    }
    p = ((p as i64 + delta) / 256).max(1) as u32;
    *period = p;
    (delta & 0xFF) as i32
}

fn apply_it_filter_mode(c: &mut Channel, mode: InstrumentFilterMode) {
    match mode {
        InstrumentFilterMode::Unchanged => {}
        InstrumentFilterMode::LowPass => c.it_filter_hp = false,
        InstrumentFilterMode::HighPass => c.it_filter_hp = true,
    }
}

fn it_setup_filter(
    c: &mut Channel,
    rate: u32,
    env_modifier: i32,
    reset: bool,
    trigger: bool,
    it_filter_behaviour: bool,
    extended_range: bool,
) {
    let cutoff = (c.it_cutoff as i32).clamp(0, 127);
    let resonance = (c.it_resonance as i32).clamp(0, 127);
    c.it_cutoff = cutoff as u8;
    c.it_resonance = resonance as u8;
    let computed = cutoff * (env_modifier + 256) / 256;
    if it_filter_behaviour && resonance == 0 && computed >= 254 {
        if trigger {
            c.it_filter_enabled = false;
        }
        return;
    }
    let computed_f = cutoff as f32 * (env_modifier + 256) as f32;
    let denom = if extended_range { 20.0f32 } else { 24.0f32 } * 512.0f32;
    let fc_hz = 110.0f32 * libm::powf(2.0f32, 0.25f32 + computed_f / denom);
    let mut freq = libm::roundf(fc_hz) as i32;
    freq = freq.clamp(120, 20000);
    if freq * 2 > rate as i32 {
        freq = rate as i32 / 2;
    }
    let dmpfac = libm::powf(
        10.0f32,
        -resonance as f32 * ((24.0f32 / 128.0f32) / 20.0f32),
    );
    let fc = freq as f32 * (2.0f32 * core::f32::consts::PI);
    let (d, e) = if it_filter_behaviour && !extended_range {
        let r = rate as f32 / fc;
        (dmpfac * r + dmpfac - 1.0f32, r * r)
    } else {
        let r = fc / rate as f32;
        let mut d = (1.0f32 - 2.0f32 * dmpfac) * r;
        if d > 2.0f32 {
            d = 2.0f32;
        }
        d = (2.0f32 * dmpfac - d) / r;
        (d, 1.0f32 / (r * r))
    };
    let den = 1.0f32 + d + e;
    let fg = 1.0f32 / den;
    let fb0 = (d + e + e) / den;
    let fb1 = -e / den;
    let scale = (1 << 24) as f32;
    let mut a0 = libm::roundf((if c.it_filter_hp { 1.0f32 - fg } else { fg }) * scale) as i64;
    if !c.it_filter_hp && a0 == 0 {
        a0 = 1;
    }
    c.it_filter_enabled = true;
    c.it_filter_a0 = a0;
    c.it_filter_b0 = libm::roundf(fb0 * scale) as i64;
    c.it_filter_b1 = libm::roundf(fb1 * scale) as i64;
    if reset {
        c.it_filter_y = [[0; 2]; 2];
    }
}

fn xm_setup_filter(c: &mut Channel, rate: f64, reset: bool) {
    let cutoff = c.xm_cutoff.min(127) as f64;
    let resonance = c.xm_resonance.min(127) as f32;
    let exponent = 0.25 + cutoff * 512.0 / (24.0 * 512.0);
    let mut freq = libm::round(110.0 * libm::pow(2.0, exponent)) as i32;
    freq = freq.clamp(120, 20000);
    if freq * 2 > rate as i32 {
        freq = rate as i32 / 2;
    }
    let dmpfac = libm::powf(10.0, -resonance * ((24.0 / 128.0) / 20.0));
    let fc = freq as f32 * (2.0 * core::f32::consts::PI);
    let r = fc / rate as f32;
    let mut d = (1.0 - 2.0 * dmpfac) * r;
    if d > 2.0 {
        d = 2.0;
    }
    d = (2.0 * dmpfac - d) / r;
    let e = 1.0 / (r * r);
    let den = 1.0 + d + e;
    let fg = 1.0 / den;
    let fb0 = (d + e + e) / den;
    let fb1 = -e / den;
    let scale = (1 << 24) as f32;
    c.xm_filter_enabled = true;
    c.xm_filter_a0 = libm::roundf(fg * scale) as i64;
    c.xm_filter_b0 = libm::roundf(fb0 * scale) as i64;
    c.xm_filter_b1 = libm::roundf(fb1 * scale) as i64;
    if reset {
        c.xm_filter_y = [[0; 2]; 2];
    }
}

/// Plays a parsed [`Module`] and renders it to interleaved stereo `f32` audio.
pub struct Player {
    module: Module,
    config: RenderConfig,
    /// Mute flags for instruments (instrument mode) or samples (sample mode).
    muted: Vec<bool>,
    table: SincTable,
    bank: Vec<SampleFrames>,
    channels: Vec<Channel>,
    background: Vec<Channel>,
    /// Row copy so row processing can borrow `self` mutably.
    scratch: Vec<Cell>,
    speed: u16,
    tempo: u16,
    order: usize,
    row: u16,
    tick: u16,
    row_ticks: u16,
    pattern_index: usize,
    /// Row repeats (SEx / EEx), stored as the repeat count minus one.
    pattern_delay: u8,
    /// Extra ticks appended to each speed cycle (S6x / X6x).
    frame_delay: u16,
    pattern_delay_seen: bool,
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
    xm_next_pat_start: u16,
    xm_global_volume: i32,
    xm_old_global_slide: u8,
    initial_global_volume: u8,
    song_global_volume: u8,
    rng: u32,
    visited: BTreeSet<(usize, u16)>,
    loop_states: BTreeMap<(usize, u16), Vec<u32>>,
    opl: Option<Opl>,
}

impl Player {
    /// Creates a player positioned at the start of the song.
    pub fn new(mut module: Module, config: RenderConfig) -> Self {
        for instrument in &mut module.instruments {
            instrument.volume_envelope.sanitize();
            instrument.panning_envelope.sanitize();
            instrument.pitch_envelope.sanitize();
        }
        let one_shot = module.quirks.mod_one_shot_loops;
        let mut bank: Vec<SampleFrames> = module
            .samples
            .iter()
            .map(|sample| SampleFrames::from_sample(sample, one_shot))
            .collect();
        if module.format == ModuleFormat::It {
            let diff = if module.quirks.it_pingpong_mode { 1 } else { 0 };
            for sample in &mut bank {
                sample.pingpong_diff = diff;
            }
        }
        for sample in &mut bank {
            sample.imprecise_pingpong = module.quirks.imprecise_pingpong_loops;
        }
        let has_adlib = module.samples.iter().any(|s| s.adlib.is_some());
        for (i, sample) in module.samples.iter().enumerate() {
            if sample.adlib.is_some() {
                let meta = &mut bank[i];
                meta.left = alloc::vec![0.0; 4];
                meta.right.clear();
                meta.stereo = false;
                meta.loop_start = 0;
                meta.loop_end = 4;
                meta.loop_mode = Some(crate::module::LoopMode::Forward);
            }
        }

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
        let master = match module.format {
            // XM keeps libopenmpt's default sample pre-amp of 48.
            ModuleFormat::Xm => {
                0.375 * module.global_volume as f32 / 128.0 * module.mix_volume as f32 / 128.0
            }
            // S3M / IT store libopenmpt's sample pre-amp in `mix_volume`.
            // Old ModPlug IT exports use the original 2/3 mix level.
            ModuleFormat::S3m => {
                module.global_volume as f32 / 128.0 * module.mix_volume as f32 / 128.0
            }
            ModuleFormat::It => {
                let base = module.global_volume as f32 / 128.0 * module.mix_volume as f32 / 128.0;
                // IT lowers the master gain for modules with many channels.
                const PREAMP_TABLE: [u8; 16] = [
                    0x60, 0x60, 0x60, 0x70, 0x80, 0x88, 0x90, 0x98, 0xA0, 0xA4, 0xA8, 0xAC, 0xB0,
                    0xB4, 0xB8, 0xBC,
                ];
                if module.quirks.it_original_mix {
                    // MixLevels::Original uses the channel-count pre-amp
                    // attenuation table and the 2/3 original mix level.
                    let nchn32 = nch.clamp(1, 31);
                    let attenuation = PREAMP_TABLE[nchn32 / 2] as f32;
                    base * 2.0 / 3.0 * 0x60 as f32 / attenuation
                } else {
                    base
                }
            }
            ModuleFormat::Mod => {
                preamp * module.global_volume as f32 / 128.0 * module.mix_volume as f32 / 128.0
            }
        };
        let separation = config
            .stereo_separation
            .unwrap_or(module.panning_separation)
            .min(128) as f32
            / 128.0;

        let fade_total = (config.sample_rate * 0.1).max(1.0);
        let initial_global_volume = module.global_volume;
        let instrument_mode = !module.instruments.is_empty()
            && matches!(module.format, ModuleFormat::Xm | ModuleFormat::It);
        let mute_len = if instrument_mode {
            module.instruments.len()
        } else {
            module.samples.len()
        };
        let mut player = Self {
            speed: module.initial_speed.max(1),
            tempo: module.initial_tempo.clamp(1, 255),
            module,
            config,
            muted: alloc::vec![false; mute_len],
            table: SincTable::new(),
            bank,
            channels,
            background: Vec::new(),
            scratch: Vec::new(),
            order: 0,
            row: 0,
            tick: 0,
            row_ticks: 0,
            pattern_index: 0,
            pattern_delay: 0,
            frame_delay: 0,
            pattern_delay_seen: false,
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
            xm_next_pat_start: 0,
            xm_global_volume: 256,
            xm_old_global_slide: 0,
            initial_global_volume,
            song_global_volume: initial_global_volume,
            rng: 0x6D2B_79F5,
            visited: BTreeSet::new(),
            loop_states: BTreeMap::new(),
            opl: if has_adlib {
                Some(Opl::new(config.sample_rate as i32))
            } else {
                None
            },
        };
        player.seek_start();
        player
    }

    /// Returns the module being played.
    pub fn module(&self) -> &Module {
        &self.module
    }

    /// Returns the render configuration this player was created with.
    pub fn config(&self) -> RenderConfig {
        self.config
    }

    /// Mutes or unmutes an instrument or sample during playback.
    ///
    /// For XM or IT with instruments, `instrument` is a 0-based instrument
    /// index and notes played by that instrument become silent. Otherwise it
    /// is a 0-based sample index and notes that play that sample become
    /// silent.
    ///
    /// Like libopenmpt's instrument mute, the change takes effect when a note
    /// is triggered or retriggered; a note that is already playing keeps
    /// playing until then. Returns `false` and changes nothing when
    /// `instrument` is out of range.
    pub fn set_instrument_mute_status(&mut self, instrument: usize, mute: bool) -> bool {
        match self.muted.get_mut(instrument) {
            Some(slot) => {
                *slot = mute;
                true
            }
            None => false,
        }
    }

    /// Returns the mute status set by [`Player::set_instrument_mute_status`],
    /// or `None` if `instrument` is out of range.
    pub fn get_instrument_mute_status(&self, instrument: usize) -> Option<bool> {
        self.muted.get(instrument).copied()
    }

    /// Returns the current order, row and tick.
    pub fn position(&self) -> Position {
        Position {
            order: self.order,
            row: self.row,
            tick: self.tick,
        }
    }

    /// Returns `true` once the song has ended and its fade-out has been
    /// rendered, or if the module has no playable pattern. [`Player::render`]
    /// then only writes silence.
    pub fn is_finished(&self) -> bool {
        self.finished
    }

    /// Renders interleaved stereo `f32` frames into `out`. A trailing odd
    /// sample is left untouched. Silence is written once the song ended.
    pub fn render(&mut self, out: &mut [f32]) {
        let frames = out.len() / 2;
        let mut chunk_left = 0u32;
        for i in 0..frames {
            if !self.song_ended && self.frames_until_tick <= 0.0 {
                if self.started {
                    self.end_tick();
                }
                if !self.song_ended {
                    self.begin_tick();
                    self.update_background_voices();
                    self.started = true;
                    self.frames_until_tick += self.tick_frames();
                }
                chunk_left = 0;
            }
            let chunk_start = chunk_left == 0;
            if chunk_start {
                let available = if self.song_ended {
                    self.fade_remaining as u32
                } else {
                    self.frames_until_tick as u32
                };
                chunk_left = available.clamp(1, 512).min((frames - i) as u32);
            }
            let (left, right) = if self.song_ended {
                if self.fade_remaining > 0.0 {
                    self.fade_remaining -= 1.0;
                    self.mix_frame(chunk_start)
                } else {
                    self.finished = true;
                    (0.0, 0.0)
                }
            } else {
                let out = self.mix_frame(chunk_start);
                self.frames_until_tick -= 1.0;
                out
            };
            out[i * 2] = left;
            out[i * 2 + 1] = right;
            chunk_left = chunk_left.saturating_sub(1);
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
            let period = self.speed.saturating_add(self.frame_delay).max(1);
            self.row_ticks = period.saturating_mul(self.pattern_delay as u16 + 1).max(1);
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
        let mut brk = self.pending_break.take();
        // OpenMPT MOD: a pattern break combined with an active pattern delay
        // advances the break row by one. This makes D00 skip row 0 of the
        // next pattern and Dxy land on row xy + 1.
        if self.module.format == ModuleFormat::Mod
            && self.pattern_delay > 0
            && (jump.is_some() || brk.is_some())
        {
            brk = Some(brk.unwrap_or(0).saturating_add(1));
        }
        let pattern_loop = self.pending_loop.take();

        let mut order = self.order;
        let mut row = self.row as u32 + 1;
        let mut transition = false;
        let modplug_old = self.module.quirks.it_modplug_old;
        let is_it = self.module.format == ModuleFormat::It;
        let is_xm = self.module.format == ModuleFormat::Xm;
        // IT lets a position jump override the loop, but a break alone
        // keeps it. Old ModPlug exports keep the loop. XM executes an active
        // pattern loop before a jump or break on the same row.
        let xm_loop_jump =
            is_xm && self.module.quirks.ft2_pattern_loop_bug && (jump.is_some() || brk.is_some());
        let jump_overrides_loop = (is_it && !modplug_old && jump.is_some()) || xm_loop_jump;
        let explicit_break =
            (jump.is_some() || brk.is_some()) && (pattern_loop.is_none() || jump_overrides_loop);
        if explicit_break {
            if let Some(o) = jump {
                order = o as usize;
                row = brk.unwrap_or(0) as u32;
            } else {
                order += 1;
                row = brk.unwrap_or(0) as u32;
            }
            transition = true;
        } else if let Some(r) = pattern_loop {
            row = r as u32;
            transition = true;
            if self.pattern_delay > 0
                && !matches!(self.module.format, ModuleFormat::S3m)
                && !(is_it && !modplug_old)
            {
                row += 1;
            }
        } else if let Some(o) = jump {
            order = o as usize;
            row = brk.unwrap_or(0) as u32;
            transition = true;
        } else if let Some(r) = brk {
            order += 1;
            row = r as u32;
            transition = true;
        }
        if transition && explicit_break && order >= self.song_len() {
            order = 0;
        }
        if explicit_break
            && order != self.order
            && (self.module.format == ModuleFormat::S3m || (is_it && modplug_old))
        {
            for channel in &mut self.channels {
                channel.loop_count = 0;
            }
        }

        // FT2's E60 bug: a naturally ending pattern restarts at the last E6x
        // loop start row unless a jump or break overrides it.
        if !transition && is_xm {
            let cur_rows = self
                .module
                .patterns
                .get(self.pattern_index)
                .map(|pat| pat.rows as u32)
                .unwrap_or(0);
            if cur_rows > 0 && row >= cur_rows {
                order += 1;
                row = 0;
                if self.module.quirks.ft2_pattern_loop_bug && self.xm_next_pat_start != 0 {
                    row = self.xm_next_pat_start as u32;
                    self.xm_next_pat_start = 0;
                }
            }
        }
        let natural_boundary = !transition;
        loop {
            match self.module.orders.get(order).copied() {
                Some(OrderEntry::Pattern(p)) => {
                    let idx = p as usize;
                    let pat_rows = self
                        .module
                        .patterns
                        .get(idx)
                        .map(|pat| pat.rows)
                        .unwrap_or(0);
                    if natural_boundary
                        && is_xm
                        && pat_rows > 0
                        && row >= pat_rows as u32
                        && !explicit_break
                    {
                        row = 0;
                    }
                    match self.module.patterns.get(idx) {
                        Some(pat) if pat.rows > 0 && (row < pat.rows as u32 || explicit_break) => {
                            // Invalid break/jump row wraps to the first row of
                            // the target pattern like libopenmpt does.
                            if row >= pat.rows as u32 {
                                row = 0;
                            }
                            // ST3 resets its shared pattern-loop start when the
                            // pattern changes or is left by a jump or break.
                            if matches!(self.module.format, ModuleFormat::S3m)
                                && (row == 0 || explicit_break)
                            {
                                for channel in &mut self.channels {
                                    channel.loop_start = 0;
                                }
                            }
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
                    // End of the order list: wrap to the restart position
                    // while keeping the target row of an E60 loop restart.
                    if order != 0 && self.song_len() > 0 {
                        order = 0;
                        continue;
                    }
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
        // libopenmpt ramps every channel's gain to zero over 100 ms after the
        // song ends. Match that per-channel integer ramp.
        self.song_ended = true;
        self.fade_remaining = self.fade_total;
        let frames = self.fade_total as u32;
        for channel in self.channels.iter_mut().chain(self.background.iter_mut()) {
            channel.voice.left.fade_to_zero(frames);
            channel.voice.right.fade_to_zero(frames);
        }
    }

    fn is_xm(&self) -> bool {
        matches!(self.module.format, ModuleFormat::Xm)
    }

    fn xm_period_from_note(&self, ast_note: i32, finetune: i32) -> i32 {
        let mut note = ast_note;
        if note < 12 {
            note = 12;
        }
        // FT2 compatibility: the lower three finetune bits are truncated.
        let mut ft = if self.module.quirks.xm_finetune_precision {
            finetune & !7
        } else {
            finetune
        };
        if self.module.linear_slides {
            let l = ((120 - (note - 12)) << 6) - ft / 2;
            l.max(1)
        } else {
            let rel = note - 12;
            let rnote = ((rel % 12) << 3) as u32;
            let roct = (rel / 12) as u32;
            let rfine = ft / 16;
            let mut i = rnote as i32 + rfine + 8;
            i = i.clamp(0, 103);
            let per1 = XM_PERIOD_TABLE[i as usize] as u32;
            if ft < 0 {
                ft = -ft;
            }
            let i2 =
                (rnote as i32 + if finetune < 0 { rfine - 1 } else { rfine + 1 } + 8).clamp(0, 103);
            let per2 = XM_PERIOD_TABLE[i2 as usize] as u32;
            let r = (ft & 15) as u32;
            ((((per1 * (16 - r) + per2 * r) as u64) << 1) >> roct) as i32
        }
    }

    fn xm_note_from_period(&self, period: i32, finetune: i32) -> i32 {
        if period <= 0 {
            return 0;
        }
        let ft = if self.module.quirks.xm_ft2_periods {
            finetune + 64
        } else {
            finetune
        };
        let mut min = 1i32;
        let max = 120i32;
        let mut count = max - min + 1;
        while count > 0 {
            let step = count / 2;
            let mid = min + step;
            let n = self.xm_period_from_note(mid - 1, ft);
            if n > period || n == 0 {
                min = mid + 1;
                count -= step + 1;
            } else {
                count = step;
            }
        }
        min - 1
    }

    fn xm_freq(&self, period: i32) -> u32 {
        if period <= 0 {
            return 0;
        }
        let masked = (period as u32) & 0xFFFF;
        if self.module.linear_slides {
            let div = (9216u32 + 767u32).wrapping_sub(masked) / 768;
            let octave = (14u32.wrapping_sub(div)) & 0x1F;
            (xm_linear_table((masked % 768) as usize) << 6) >> octave
        } else {
            let p = if masked == 0 { 1 } else { masked };
            ((8363u64 * 1712u64) << 4) as u32 / p
        }
    }

    fn xm_step(&self, period: i32) -> f64 {
        let freq = self.xm_freq(period) as u64;
        if freq == 0 {
            return 0.0;
        }
        let rate = self.config.sample_rate.max(1.0) as u64;
        let ratio = (freq << 32) / (rate << 4);
        ratio as f64 / 4_294_967_296.0
    }

    // -- XM row / tick processing -------------------------------------------

    fn process_row_xm(&mut self) {
        self.pattern_delay = 0;
        self.frame_delay = 0;
        self.pending_jump = None;
        self.pending_break = None;
        self.pending_loop = None;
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
        for channel in &mut self.channels {
            channel.xm_command = 0xFF;
            channel.xm_vib_enabled = false;
            channel.xm_trem_enabled = false;
            channel.xm_tremolo_delta = 0;
        }
        // Pre-scan speed and pattern delay, like OpenMPT's ProcessRow.
        for ch in 0..self.channels.len() {
            let cell = self.scratch[ch];
            let op = cell.effect.op;
            let param = cell.effect.param;
            if op == 0x0F && param != 0 {
                if param < 0x20 {
                    self.speed = param as u16;
                } else {
                    self.tempo = (param as u16).clamp(32, 255);
                }
            } else if op == 0x0E && (param >> 4) == 0x0E {
                self.pattern_delay = param & 0x0F;
            }
        }
        // Global volume commands on the row apply to the whole tick, in
        // channel order, before any channel is mixed.
        for ch in 0..self.channels.len() {
            let cell = self.scratch[ch];
            if cell.effect.op == 0x10 {
                let mut p = cell.effect.param as i32;
                if p < 128 {
                    p *= 2;
                }
                self.xm_global_volume = if p <= 128 { p * 2 } else { 256 };
            }
        }
        for ch in 0..self.channels.len() {
            self.process_effects_xm(ch, 0);
        }
    }

    fn process_effects_xm(&mut self, ch: usize, tick: u16) {
        let cell = self.scratch[ch];
        let cell_empty = matches!(cell.note, Note::None)
            && cell.instrument == 0
            && cell.volume_cmd.op == vol::NONE
            && cell.effect.op == 0
            && cell.effect.param == 0;
        if cell_empty {
            self.xm_sync_and_advance(ch, tick);
            return;
        }
        let is_first_tick = tick == 0;
        let mut cmd = cell.effect.op;
        let mut param = cell.effect.param;
        let mut volcmd = cell.volume_cmd.op;
        let vol_param = cell.volume_cmd.param;
        let note_is_keyoff = matches!(cell.note, Note::KeyOff);
        let note_base: Option<i32> = match cell.note {
            Note::Pitch(n) => Some(n as i32),
            _ => None,
        };
        let mut instr = cell.instrument;
        let start_tick = if cmd == 0x0E && (param >> 4) == 0x0D {
            (param & 0x0F) as u16
        } else {
            0
        };
        let period = self.speed.saturating_add(self.frame_delay).max(1);
        let cycle_tick = tick % period;
        let mut porta = cmd == 0x03 || cmd == 0x05 || volcmd == vol::TONE_PORTA;
        if start_tick != 0 && note_is_keyoff && volcmd == vol::SET_PAN {
            volcmd = vol::NONE;
        }
        // FT2 ignores EDx at or above the song speed. Delayed notes repeat on
        // each row-delay cycle, while tick-0 notes only trigger once.
        let trigger_note = if start_tick >= self.speed {
            false
        } else if start_tick == 0 {
            tick == 0
        } else {
            cycle_tick == start_tick
        };
        if start_tick != 0 {
            porta = false;
        }

        if trigger_note {
            let mut note = note_base;
            let mut is_keyoff = note_is_keyoff;
            let mut reload_settings = instr != 0;
            let mut keep_instr = false;
            if instr != 0 {
                self.channels[ch].xm_new_ins = instr;
            }
            let was_fading = self.channels[ch].xm_notefade || self.channels[ch].xm_keyoff;

            if cmd == 0x14 && param == 0 {
                // FT2 K00 ignores the note and instrument number on the row.
                note = None;
                is_keyoff = false;
                instr = 0;
                reload_settings = false;
            }
            if let Some(ast) = note {
                if !porta && self.module.format == ModuleFormat::Xm {
                    self.check_nna_xm(ch);
                }
                // FT2 transpose note limit.
                let mut transpose = self.channels[ch].xm_transpose;
                if instr != 0 && !porta {
                    if let Some(t) = self.xm_sample_transpose(ast as u8, instr) {
                        transpose = t;
                    }
                }
                let computed = ast + transpose;
                if !(11..=130).contains(&computed) {
                    note = None;
                }
            }
            let mut retrig_env = note.is_none() && !is_keyoff && instr != 0;
            if is_keyoff
                && instr == 0
                && volcmd != vol::SET_VOLUME
                && cmd != 0x0C
                && !self.xm_has_enabled_vol_env(ch)
            {
                self.channels[ch].xm_fast_ramp = true;
                self.channels[ch].xm_volume = 0;
                note = None;
                is_keyoff = false;
                instr = 0;
                retrig_env = false;
                reload_settings = false;
                if is_first_tick && self.module.quirks.xm_ft2_noteoff_flags {
                    self.channels[ch].xm_notefade = true;
                }
            } else if tick != 0 {
                retrig_env = true;
                porta = false;
                if note.is_none() && !is_keyoff {
                    let base = self.channels[ch].xm_note - self.channels[ch].xm_transpose;
                    note = Some(base);
                } else if is_keyoff {
                    note = None;
                    is_keyoff = false;
                    keep_instr = false;
                    reload_settings = true;
                } else if instr != 0 {
                    keep_instr = true;
                    reload_settings = true;
                }
            }

            // XM always behaves like FT2's kFT2ReloadSampleSettings: sample
            // volume and pan are reloaded only when an instrument number is
            // present, not on a plain envelope retrigger.
            if reload_settings {
                if let Some(sample) = self.channels[ch].sample {
                    if let Some(smp) = self.module.samples.get(sample) {
                        self.channels[ch].xm_volume = smp.default_volume.min(64) as i32 * 4;
                        if let Some(pan) = smp.default_pan {
                            self.channels[ch].xm_pan = pan as i32;
                        }
                    }
                }
            }
            // FT2 resets the tremor count when the row has an instrument
            // number, even if a key-off clears the instrument for this row.
            if instr != 0 {
                self.channels[ch].xm_tremor_count = 0x20;
            }
            if is_keyoff {
                // Key Off ignores the instrument number on this row.
                instr = 0;
            }
            if retrig_env {
                self.xm_reset_envelopes(ch);
                let c = &mut self.channels[ch];
                c.xm_fast_ramp = true;
                c.xm_notefade = false;
                c.xm_fadeout = 65_536;
                if self.module.quirks.xm_ft2_noteoff_flags {
                    c.xm_keyoff = false;
                }
                if !keep_instr {
                    instr = 0;
                }
            }
            if let Some(ast) = note {
                self.channels[ch].xm_new_note = Some(ast as u8);
            }
            if instr != 0 {
                self.xm_instrument_change(ch, instr, porta, true, true);
            }
            if let Some(ast) = note {
                if instr == 0 && self.channels[ch].xm_new_ins != 0 {
                    let pending = self.channels[ch].xm_new_ins;
                    let upd_vol = self.channels[ch].sample.is_none()
                        && self.channels[ch].xm_instrument.is_none();
                    self.xm_instrument_change(ch, pending, porta, upd_vol, false);
                    self.channels[ch].xm_new_ins = 0;
                }
                let empty_target = self
                    .xm_note_sample_for(ch, ast)
                    .filter(|&s| self.bank[s].left.is_empty());
                if let Some(s) = empty_target {
                    let c = &mut self.channels[ch];
                    c.sample = Some(s);
                    c.xm_volume = 0;
                    c.xm_fast_ramp = true;
                    if was_fading {
                        c.voice.active = false;
                        c.xm_stop_countdown = -1;
                    } else {
                        c.xm_stop_countdown = 1;
                    }
                } else {
                    self.xm_note_change(ch, ast, porta, false, cell.instrument != 0);
                }
                if porta && instr != 0 {
                    self.xm_reset_envelopes(ch);
                    self.channels[ch].xm_fast_ramp = true;
                }
            } else if is_keyoff {
                self.xm_key_off(ch);
            }
            if volcmd == vol::SET_VOLUME {
                let c = &mut self.channels[ch];
                c.xm_volume = vol_param.min(64) as i32 * 4;
                c.xm_fast_ramp = true;
            } else if volcmd == vol::SET_PAN {
                self.xm_panning(ch, vol_param.min(64) as i32 * 4, true);
            }
        }

        // Volume column effects (except volume and panning).
        let mut do_volume_column = tick >= start_tick;
        if start_tick != 0 {
            do_volume_column = tick != 0
                && (tick != start_tick || (cell.instrument == 0 && volcmd != vol::TONE_PORTA));
        }
        if volcmd != vol::NONE
            && volcmd != vol::SET_VOLUME
            && volcmd != vol::SET_PAN
            && do_volume_column
        {
            if volcmd == vol::TONE_PORTA {
                let mut p = vol_param as u16;
                if cmd == 0x03 {
                    if self.module.quirks.xm_toneporta_additive {
                        if vol_param == 0 {
                            // M0 suppresses the effect column entirely.
                            cmd = 0;
                            param = 0;
                        } else if param == 0 {
                            // With 300 the volume-column command is doubled.
                            cmd = 0;
                            p *= 2;
                        }
                        // Otherwise both commands apply additively.
                    } else {
                        // Non-FT2 XM files double Mx and ignore 3xx.
                        cmd = 0;
                        param = 0;
                        p *= 2;
                    }
                }
                if start_tick != 0 {
                    p = 0;
                }
                self.xm_tone_porta(ch, p * 16);
            } else {
                let mut ignore = false;
                if vol_param == 0 {
                    match volcmd {
                        vol::VIBRATO_DEPTH => {}
                        vol::PAN_SLIDE_LEFT => {
                            if tick != 0 {
                                self.channels[ch].xm_pan = 0;
                            }
                            ignore = true;
                        }
                        _ => ignore = true,
                    }
                }
                if ignore {
                    volcmd = vol::NONE;
                } else {
                    match volcmd {
                        vol::VOLUME_SLIDE_UP => {
                            self.xm_volume_slide(ch, vol_param << 4);
                        }
                        vol::VOLUME_SLIDE_DOWN => {
                            self.xm_volume_slide(ch, vol_param);
                        }
                        vol::FINE_VOLUME_SLIDE_UP => {
                            self.xm_fine_volume(ch, vol_param, true);
                        }
                        vol::FINE_VOLUME_SLIDE_DOWN => {
                            self.xm_fine_volume(ch, vol_param, false);
                        }
                        vol::VIBRATO_SPEED => {
                            self.channels[ch].vib_speed = vol_param & 0x0F;
                        }
                        vol::VIBRATO_DEPTH => {
                            self.xm_vibrato(ch, vol_param);
                        }
                        vol::PAN_SLIDE_LEFT => {
                            self.xm_pan_slide(ch, vol_param, false);
                        }
                        vol::PAN_SLIDE_RIGHT => {
                            self.xm_pan_slide(ch, vol_param << 4, false);
                        }
                        _ => {}
                    }
                }
            }
        }

        // Effect column.
        let mut clear_special_delay = false;
        if cmd == 0x0E {
            let sub = param >> 4;
            let x = param & 0x0F;
            match sub {
                0x0D => clear_special_delay = true,
                0x0E if is_first_tick => self.pattern_delay = x,
                _ => {}
            }
        }
        if (cmd != 0 || param != 0) && !(cmd == 0x0E && clear_special_delay) {
            match cmd {
                0x00 => {
                    if tick == 0 && param != 0 {
                        let c = &mut self.channels[ch];
                        c.xm_command = 0;
                        c.xm_arpeggio = param;
                    }
                }
                0x01 => {
                    let p = {
                        let c = &mut self.channels[ch];
                        if param != 0 {
                            c.xm_old_porta_up = param;
                        }
                        if param != 0 {
                            param
                        } else {
                            c.xm_old_porta_up
                        }
                    };
                    if tick != 0 && p != 0 {
                        let c = &mut self.channels[ch];
                        if c.xm_period != 0 {
                            c.xm_period = (c.xm_period - p as i32 * 4).max(1);
                        }
                    }
                }
                0x02 => {
                    let p = {
                        let c = &mut self.channels[ch];
                        if param != 0 {
                            c.xm_old_porta_down = param;
                        }
                        if param != 0 {
                            param
                        } else {
                            c.xm_old_porta_down
                        }
                    };
                    if tick != 0 && p != 0 {
                        let c = &mut self.channels[ch];
                        if c.xm_period != 0 {
                            c.xm_period += p as i32 * 4;
                        }
                    }
                }
                0x03 => self.xm_tone_porta(ch, param as u16),
                0x05 => {
                    self.xm_volume_slide(ch, param);
                    self.xm_tone_porta(ch, 0);
                }
                0x04 => self.xm_vibrato(ch, param),
                0x06 => {
                    self.xm_volume_slide(ch, param);
                    self.xm_vibrato(ch, 0);
                }
                0x0A => self.xm_volume_slide(ch, param),
                0x07 => self.xm_tremolo(ch, param),
                0x0F => {
                    if param != 0 {
                        if param < 0x20 {
                            if is_first_tick {
                                self.speed = param as u16;
                            }
                        } else {
                            self.tempo = (param as u16).clamp(32, 255);
                        }
                    }
                }
                0x0B => {
                    if is_first_tick {
                        self.xm_next_pat_start = 0;
                        self.pending_jump = Some(param as u16);
                        if self.pending_break.is_some() {
                            self.pending_break = Some(0);
                        }
                    }
                }
                0x0D => {
                    if is_first_tick {
                        self.xm_next_pat_start = 0;
                        self.pending_break =
                            Some(((param >> 4) as u16) * 10 + (param & 0x0F) as u16);
                    }
                }
                0x0C => {
                    if is_first_tick {
                        let c = &mut self.channels[ch];
                        c.xm_volume = if param < 64 { param as i32 * 4 } else { 256 };
                        c.xm_fast_ramp = true;
                    }
                }
                0x08 => {
                    if is_first_tick {
                        self.xm_panning(ch, param as i32, true);
                    }
                }
                0x09 => {
                    if trigger_note && !porta && matches!(cell.note, Note::Pitch(_)) {
                        if param != 0 {
                            self.channels[ch].offset_memory = (param as u32) << 8;
                        }
                        let offset = self.channels[ch].offset_memory as i32;
                        if let Some(s) = self.channels[ch].sample {
                            let meta = &self.bank[s];
                            let len = meta.left.len() as u32;
                            let bad = offset >= len as i32
                                || (meta.loop_mode.is_some() && offset >= meta.loop_end as i32);
                            if bad {
                                let c = &mut self.channels[ch];
                                c.xm_fast_ramp = true;
                                c.xm_period = 0;
                            } else if self.channels[ch].voice.active {
                                self.channels[ch].voice.pos = offset as f64;
                            }
                        }
                    }
                }
                0x0E => self.xm_extended_effect(ch, param, tick, cell),
                0x10 => {
                    if is_first_tick {
                        let mut p = param as i32;
                        if p < 128 {
                            p *= 2;
                        }
                        self.xm_global_volume = if p <= 128 { p * 2 } else { 256 };
                    }
                }
                0x11 => self.xm_global_volume_slide(param, is_first_tick),
                0x14 => {
                    if tick == param as u16 {
                        if !self.xm_has_enabled_vol_env(ch) {
                            if param == 0 && (cell.instrument != 0 || volcmd != vol::NONE) {
                                self.channels[ch].xm_notefade = true;
                            } else {
                                let c = &mut self.channels[ch];
                                c.xm_fast_ramp = true;
                                c.xm_volume = 0;
                            }
                        }
                        self.xm_key_off(ch);
                    }
                }
                0x15 => {
                    if is_first_tick {
                        let sustain = self.channels[ch].xm_vol_env_sustain;
                        let c = &mut self.channels[ch];
                        c.xm_vol_env_pos = param as i32;
                        if sustain {
                            c.xm_pan_env_pos = param as i32;
                        }
                    }
                }
                0x19 => self.xm_pan_slide(ch, param, true),
                0x1B => {
                    let mut p = param;
                    {
                        let c = &mut self.channels[ch];
                        if p & 0xF0 == 0 {
                            p |= c.xm_retrig_param & 0xF0;
                        }
                        if p & 0x0F == 0 {
                            p |= c.xm_retrig_param & 0x0F;
                        }
                        c.xm_retrig_param = p;
                    }
                    self.xm_retrig(ch, p as u16 | 0x100, cell, tick);
                }
                0x1D => {
                    if is_first_tick {
                        let c = &mut self.channels[ch];
                        c.xm_tremor_count |= 0x80;
                        c.xm_command = 0x1D;
                        if param != 0 {
                            c.xm_tremor_param = param;
                        }
                    }
                }
                0x23 => {
                    if tick == 0 && !self.module.quirks.xm_zxx_disabled {
                        let rate = self.config.sample_rate;
                        let c = &mut self.channels[ch];
                        let reset = !c.xm_filter_enabled;
                        c.xm_cutoff = param & 0x7F;
                        xm_setup_filter(c, rate, reset);
                    }
                }
                0x21 => {
                    let sub = param >> 4;
                    let x = param & 0x0F;
                    if sub == 0x01 || sub == 0x02 {
                        let p = {
                            let c = &mut self.channels[ch];
                            if sub == 0x01 {
                                if x != 0 {
                                    c.xm_old_extra_fine = (c.xm_old_extra_fine & 0x0F) | (x << 4);
                                } else {
                                    let _ = x;
                                }
                                if x != 0 {
                                    x
                                } else {
                                    c.xm_old_extra_fine >> 4
                                }
                            } else {
                                if x != 0 {
                                    c.xm_old_extra_fine = (c.xm_old_extra_fine & 0xF0) | x;
                                }
                                if x != 0 {
                                    x
                                } else {
                                    c.xm_old_extra_fine & 0x0F
                                }
                            }
                        };
                        if tick == 0 && p != 0 {
                            let c = &mut self.channels[ch];
                            if c.xm_period != 0 {
                                if sub == 0x01 {
                                    c.xm_period = (c.xm_period - p as i32).max(1);
                                } else {
                                    c.xm_period += p as i32;
                                }
                            }
                        }
                    } else if sub == 0x06 && tick == 0 {
                        // X6x: fine pattern delay (MPT extension).
                        self.frame_delay = self.frame_delay.saturating_add(x as u16);
                    } else if sub == 0x09 && tick == 0 {
                        match x {
                            0x0E => self.channels[ch].voice.reverse = false,
                            0x0F => {
                                let c = &mut self.channels[ch];
                                if c.voice.pos == 0.0
                                    && c.voice.len > 0
                                    && (cell_row_has_note(&cell) || c.voice.loop_mode.is_none())
                                {
                                    c.voice.pos = c.voice.len as f64 - 1e-7;
                                }
                                c.voice.reverse = true;
                            }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
        }
        self.xm_sync_and_advance(ch, tick);
    }

    fn xm_has_enabled_vol_env(&self, ch: usize) -> bool {
        if let Some(ins) = self.channels[ch].xm_instrument {
            if let Some(instr) = self.module.instruments.get(ins) {
                return instr.volume_envelope.enabled && !instr.volume_envelope.nodes.is_empty();
            }
        }
        false
    }

    fn xm_note_sample_for(&self, ch: usize, ast: i32) -> Option<usize> {
        if !self.module.instruments.is_empty() {
            if let Some(ins_idx) = self.channels[ch].xm_instrument {
                if let Some(ins) = self.module.instruments.get(ins_idx) {
                    let (_, sample) = ins
                        .note_sample_map
                        .get(ast as usize)
                        .copied()
                        .unwrap_or((0, 0));
                    return if sample > 0 {
                        Some(sample as usize - 1)
                    } else {
                        None
                    };
                }
            }
            None
        } else {
            self.channels[ch].sample
        }
    }

    fn xm_sample_transpose(&self, ast: u8, instr: u8) -> Option<i32> {
        if self.module.instruments.is_empty() {
            return self
                .module
                .samples
                .get(instr as usize - 1)
                .map(|s| s.relative_note as i32);
        }
        let ins = self.module.instruments.get(instr as usize - 1)?;
        let (_, sample) = ins.note_sample_map.get(ast as usize).copied()?;
        if sample == 0 {
            return None;
        }
        self.module
            .samples
            .get(sample as usize - 1)
            .map(|s| s.relative_note as i32)
    }

    fn xm_reset_envelopes(&mut self, ch: usize) {
        let c = &mut self.channels[ch];
        c.xm_vol_env_pos = 0;
        c.xm_pan_env_pos = 0;
        c.auto_vib_pos = 0;
        c.auto_vib_depth = 0;
    }

    fn xm_key_off(&mut self, ch: usize) {
        let has_ins = self.channels[ch].xm_instrument.is_some();
        let fade = self.channels[ch]
            .xm_instrument
            .and_then(|i| self.module.instruments.get(i))
            .map(|ins| ins.fadeout)
            .unwrap_or(0);
        let active = self.channels[ch].voice.active;
        let c = &mut self.channels[ch];
        c.xm_keyoff = true;
        if has_ins && !c.xm_vol_env_enabled {
            c.xm_notefade = true;
        }
        if !active {
            return;
        }
        if has_ins && fade != 0 {
            c.xm_notefade = true;
        }
    }

    fn xm_panning(&mut self, ch: usize, param: i32, is_8bit: bool) {
        let c = &mut self.channels[ch];
        if is_8bit {
            c.xm_pan = param.clamp(0, 256);
        } else {
            c.xm_pan = ((param * 256 + 8) / 15).clamp(0, 256);
        }
        c.xm_fast_ramp = true;
    }

    fn xm_tone_porta(&mut self, ch: usize, param: u16) {
        let tick = self.tick;
        let c = &mut self.channels[ch];
        c.xm_porta_active = true;
        if param != 0 {
            c.xm_porta_slide = param;
        }
        if tick == 0 {
            return;
        }
        if c.xm_period != 0 && c.xm_target != 0 {
            let slide = c.xm_porta_slide as i32 * 4;
            if c.xm_period < c.xm_target || c.xm_porta_reached {
                let mut p = c.xm_period + slide;
                if p > c.xm_target {
                    p = c.xm_target;
                }
                c.xm_period = p.max(1);
            } else if c.xm_period > c.xm_target {
                let mut p = c.xm_period - slide;
                if p < c.xm_target {
                    p = c.xm_target;
                }
                c.xm_period = p.max(1);
                if c.xm_period == c.xm_target {
                    c.xm_porta_reached = true;
                }
            }
        }
    }

    fn xm_volume_slide(&mut self, ch: usize, param: u8) {
        let c = &mut self.channels[ch];
        let mut param = param;
        if param != 0 {
            c.xm_old_volume_slide = param;
        } else {
            param = c.xm_old_volume_slide;
        }
        if param & 0xF0 != 0 {
            param &= 0xF0;
        } else {
            param &= 0x0F;
        }
        if self.tick != 0 {
            if param & 0x0F != 0 {
                c.xm_volume -= (param & 0x0F) as i32 * 4;
            } else {
                c.xm_volume += ((param & 0xF0) >> 2) as i32;
            }
            c.xm_volume = c.xm_volume.clamp(0, 256);
        }
    }

    fn xm_fine_volume(&mut self, ch: usize, param: u8, up: bool) {
        let tick = self.tick;
        let c = &mut self.channels[ch];
        let mut p = param;
        if up {
            if p != 0 {
                c.xm_old_fine_vol = (p << 4) | (c.xm_old_fine_vol & 0x0F);
            } else {
                p = c.xm_old_fine_vol >> 4;
            }
        } else if p != 0 {
            c.xm_old_fine_vol = (c.xm_old_fine_vol & 0xF0) | p;
        } else {
            p = c.xm_old_fine_vol & 0x0F;
        }
        if tick == 0 {
            if up {
                c.xm_volume += p as i32 * 4;
            } else {
                c.xm_volume -= p as i32 * 4;
            }
            c.xm_volume = c.xm_volume.clamp(0, 256);
        }
    }

    fn xm_pan_slide(&mut self, ch: usize, param: u8, memory: bool) {
        let tick = self.tick;
        let c = &mut self.channels[ch];
        let mut param = param;
        if memory {
            if param != 0 {
                c.xm_old_pan_slide = param;
            } else {
                param = c.xm_old_pan_slide;
            }
        }
        if param & 0xF0 != 0 {
            param &= 0xF0;
        } else {
            param &= 0x0F;
        }
        let mut slide = 0;
        if tick != 0 {
            if param & 0xF0 != 0 {
                slide = ((param & 0xF0) / 4) as i32 / 4;
            } else {
                slide = -((param & 0x0F) as i32 * 4) / 4;
            }
        }
        if slide != 0 {
            c.xm_pan = (c.xm_pan + slide).clamp(0, 256);
        }
    }

    fn xm_vibrato(&mut self, ch: usize, param: u8) {
        let c = &mut self.channels[ch];
        if param & 0x0F != 0 {
            c.vib_depth = (param & 0x0F) * 4;
        }
        if param & 0xF0 != 0 {
            c.vib_speed = (param >> 4) & 0x0F;
        }
        c.xm_vib_enabled = true;
    }

    fn xm_tremolo(&mut self, ch: usize, param: u8) {
        let c = &mut self.channels[ch];
        if param & 0x0F != 0 {
            c.trm_depth = (param & 0x0F) * 4;
        }
        if param & 0xF0 != 0 {
            c.trm_speed = (param >> 4) & 0x0F;
        }
        c.xm_trem_enabled = true;
    }

    fn xm_global_volume_slide(&mut self, mut param: u8, is_first_tick: bool) {
        if param != 0 {
            self.xm_old_global_slide = param;
        } else {
            param = self.xm_old_global_slide;
        }
        if param & 0xF0 != 0 {
            param &= 0xF0;
        } else {
            param &= 0x0F;
        }
        let mut slide = 0i32;
        if param & 0x0F == 0x0F && param & 0xF0 != 0 {
            if is_first_tick {
                slide = (param >> 4) as i32 * 4;
            }
        } else if param & 0xF0 == 0xF0 && param & 0x0F != 0 {
            if is_first_tick {
                slide = -((param & 0x0F) as i32) * 4;
            }
        } else if !is_first_tick {
            if param & 0xF0 != 0 {
                slide = (param >> 4) as i32 * 4;
            } else {
                slide = -((param & 0x0F) as i32) * 4;
            }
        }
        if slide != 0 {
            self.xm_global_volume = (self.xm_global_volume + slide).clamp(0, 256);
        }
    }

    fn xm_pattern_loop(&mut self, ch: usize, x: u8) {
        if x == 0 {
            self.channels[ch].loop_start = self.row;
            return;
        }
        if self.channels[ch].loop_count != 0 {
            let next = self.channels[ch].loop_count - 1;
            self.channels[ch].loop_count = next;
            if next == 0 {
                return;
            }
        } else {
            if !self.module.quirks.ft2_pattern_loop_bug
                && self
                    .channels
                    .iter()
                    .enumerate()
                    .any(|(i, c)| i != ch && c.loop_count != 0)
            {
                return;
            }
            self.channels[ch].loop_count = x;
        }
        let loop_target = self.channels[ch].loop_start;
        if self.module.quirks.ft2_pattern_loop_bug {
            self.xm_next_pat_start = loop_target;
            if self.pending_break.is_some() {
                self.pending_break = Some(loop_target);
            }
        }
        self.pending_loop = Some(loop_target);
    }

    fn xm_extended_effect(&mut self, ch: usize, param: u8, tick: u16, cell: Cell) {
        let sub = param >> 4;
        let x = param & 0x0F;
        match sub {
            0x01 => {
                let p = {
                    let c = &mut self.channels[ch];
                    if x != 0 {
                        c.xm_old_fine_porta = (c.xm_old_fine_porta & 0x0F) | (x << 4);
                        x
                    } else {
                        c.xm_old_fine_porta >> 4
                    }
                };
                if tick == 0 && p != 0 {
                    let c = &mut self.channels[ch];
                    if c.xm_period != 0 {
                        c.xm_period = (c.xm_period - p as i32 * 4).max(1);
                    }
                }
            }
            0x02 => {
                let p = {
                    let c = &mut self.channels[ch];
                    if x != 0 {
                        c.xm_old_fine_porta = (c.xm_old_fine_porta & 0xF0) | x;
                        x
                    } else {
                        c.xm_old_fine_porta & 0x0F
                    }
                };
                if tick == 0 && p != 0 {
                    let c = &mut self.channels[ch];
                    if c.xm_period != 0 {
                        c.xm_period += p as i32 * 4;
                    }
                }
            }
            0x03 => self.channels[ch].xm_glissando = x != 0,
            0x04 => self.channels[ch].xm_vib_type = x & 7,
            0x05 => {
                if tick == 0 && matches!(cell.note, Note::Pitch(_)) {
                    let ft = (((x as i8).wrapping_sub(8)).wrapping_mul(16)) as i32;
                    let note = self.channels[ch].xm_note;
                    let np = if self.channels[ch].xm_period != 0 {
                        Some(self.xm_period_from_note(note, ft))
                    } else {
                        None
                    };
                    let c = &mut self.channels[ch];
                    c.xm_finetune = ft;
                    if let Some(p) = np {
                        c.xm_period = p;
                    }
                }
            }
            0x06 => {
                if tick == 0 {
                    self.xm_pattern_loop(ch, x);
                }
            }
            0x07 => self.channels[ch].xm_trem_type = x & 7,
            0x08 => {
                if tick == 0 {
                    self.xm_panning(ch, x as i32, false);
                }
            }
            0x09 => self.xm_retrig(ch, x as u16, cell, tick),
            0x0A => self.xm_fine_volume(ch, x, true),
            0x0B => self.xm_fine_volume(ch, x, false),
            0x0C if tick == x as u16 => {
                let c = &mut self.channels[ch];
                c.xm_volume = 0;
                c.xm_fast_ramp = true;
            }
            _ => {}
        }
    }

    fn xm_retrig(&mut self, ch: usize, param: u16, cell: Cell, tick: u16) {
        let retrig_speed = (param & 0x0F) as u8;
        let mut retrig_count = self.channels[ch].xm_retrig_count;
        let mut do_retrig = false;
        if param & 0x100 != 0 {
            if tick == 0 {
                if cell.instrument > 0 && matches!(cell.note, Note::Pitch(_) | Note::None) {
                    retrig_count = 1;
                }
                if cell.volume_cmd.op == vol::SET_VOLUME && cell.volume_cmd.param != 0 {
                    self.channels[ch].xm_retrig_count = retrig_count;
                    return;
                }
            }
            if retrig_count >= retrig_speed && (tick != 0 || !matches!(cell.note, Note::Pitch(_))) {
                do_retrig = true;
                retrig_count = 0;
            }
        } else {
            let mut realspeed = retrig_speed as u16;
            if tick != 0 {
                if realspeed == 0 {
                    realspeed = 1;
                }
                if self.speed > 0 && tick.is_multiple_of(realspeed) {
                    do_retrig = true;
                }
                retrig_count = retrig_count.wrapping_add(1);
            } else {
                retrig_count = 0;
            }
            if retrig_count as u16 >= realspeed && tick != 0 {
                do_retrig = true;
            }
            if param == 0 {
                do_retrig = tick == 0;
            }
        }
        if do_retrig {
            let dv = ((param >> 4) & 0x0F) as usize;
            let mut volume = self.channels[ch].xm_volume;
            if dv != 0 {
                if cell.volume_cmd.op != vol::SET_VOLUME {
                    let t1 = XM_RETRIG_TABLE1[dv] as i32;
                    if t1 != 0 {
                        volume = volume * t1 / 16;
                    } else {
                        volume += XM_RETRIG_TABLE2[dv] as i32 * 4;
                    }
                }
                volume = volume.clamp(0, 256);
                self.channels[ch].xm_fast_ramp = true;
            }
            let fading = self.channels[ch].xm_notefade;
            if param < 0x100 && cell.instrument != 0 {
                self.xm_instrument_change(ch, cell.instrument, false, false, true);
            }
            if let Some(ast) = self.channels[ch].xm_new_note {
                let reset_env = param < 0x100;
                self.xm_note_change(ch, ast as i32, false, reset_env, cell.instrument != 0);
            }
            if fading {
                self.channels[ch].xm_notefade = true;
            }
            self.channels[ch].xm_volume = volume;
            retrig_count = 0;
        }
        if param & 0x100 != 0 {
            retrig_count = retrig_count.wrapping_add(1);
        }
        self.channels[ch].xm_retrig_count = retrig_count;
    }

    fn check_nna_xm(&mut self, ch: usize) {
        if !self.channels[ch].voice.active || self.channels[ch].voice.len == 0 {
            return;
        }
        let mut bg = self.channels[ch].clone();
        bg.master_ch = ch;
        bg.effect = 0;
        bg.param = 0;
        bg.vol_col_op = 0;
        bg.vol_col_param = 0;
        bg.row_has_note = false;
        bg.new_instrument = 0;
        bg.fast_ramp = false;
        bg.xm_fast_ramp = false;
        bg.tremor_off = false;
        bg.tremor_count = 0;
        bg.tremolo_delta = 0;
        bg.xm_tremolo_delta = 0;
        bg.xm_notefade = true;
        bg.xm_fadeout = 0;
        bg.voice.step = self.xm_step_for(self.channels[ch].xm_period.clamp(1, 31999));
        bg.s3m_paused = false;
        let mut slot = None;
        for (i, b) in self.background.iter().enumerate() {
            if b.master_ch == ch && !b.voice.active {
                slot = Some(i);
                break;
            }
        }
        if let Some(i) = slot {
            self.background[i] = bg;
        } else {
            self.background.push(bg);
        }
    }

    fn xm_instrument_change(
        &mut self,
        ch: usize,
        instr: u8,
        porta: bool,
        upd_vol: bool,
        reset_env: bool,
    ) {
        let has_instruments = !self.module.instruments.is_empty();
        let old_ins = self.channels[ch].xm_instrument;
        let old_smp = self.channels[ch].sample;
        let last_note = self.channels[ch].xm_new_note;
        let p_ins = if instr >= 1 && instr as usize <= self.module.instruments.len() {
            Some(instr as usize - 1)
        } else {
            None
        };
        let mut p_smp: Option<usize> = None;
        if let Some(ins_idx) = p_ins {
            if let Some(ast) = last_note {
                let (_, sample) = self.module.instruments[ins_idx]
                    .note_sample_map
                    .get(ast as usize)
                    .copied()
                    .unwrap_or((0, 0));
                if sample > 0 && (sample as usize) <= self.module.samples.len() {
                    p_smp = Some(sample as usize - 1);
                }
            }
        } else if !has_instruments && instr >= 1 && instr as usize <= self.module.samples.len() {
            p_smp = Some(instr as usize - 1);
        }
        let mut p_ins = p_ins;
        let orig_ins_changed = p_ins != old_ins;
        let orig_smp_changed = old_smp.is_some() && p_smp != old_smp;
        let return_after_volume = porta && orig_smp_changed && !orig_ins_changed && p_ins.is_some();
        if porta
            && (orig_ins_changed || orig_smp_changed)
            && (old_ins.is_some() || old_smp.is_some())
        {
            p_ins = old_ins;
            p_smp = old_smp;
        }
        if upd_vol {
            if let Some(s) = p_smp {
                let c = &mut self.channels[ch];
                c.xm_volume = self.module.samples[s].default_volume.min(64) as i32 * 4;
            } else {
                self.channels[ch].xm_volume = 0;
            }
        }
        if return_after_volume {
            return;
        }
        if p_smp.is_some() {
            self.channels[ch].xm_new_ins = 0;
        }
        self.channels[ch].xm_instrument = p_ins;
        let c = &mut self.channels[ch];
        let keep_noteoff = self.module.quirks.xm_ft2_dont_reset_noteoff_porta
            && porta
            && p_smp.is_some()
            && p_smp == old_smp
            && self
                .scratch
                .get(ch)
                .map(|cell| cell.instrument == 0)
                .unwrap_or(false);
        if !keep_noteoff {
            c.xm_keyoff = false;
            c.xm_notefade = false;
        }
        if let Some(ins_idx) = p_ins {
            if let Some(ins) = self.module.instruments.get(ins_idx) {
                c.xm_vol_env_enabled = ins.volume_envelope.enabled;
                c.xm_pan_env_enabled = ins.panning_envelope.enabled;
                c.xm_vol_env_sustain = ins.volume_envelope.sustain_range.is_some();
            }
        }
        if reset_env {
            c.xm_vol_env_pos = 0;
            c.xm_pan_env_pos = 0;
            c.auto_vib_pos = 0;
            c.auto_vib_depth = 0;
            c.xm_fast_ramp = true;
            if !porta {
                c.vib_pos = 0;
                c.trm_pos = 0;
            }
        }
        if let Some(s) = p_smp {
            if self.bank[s].left.is_empty() {
                c.sample = Some(s);
                return;
            }
            if upd_vol {
                if let Some(pan) = self.module.samples[s].default_pan {
                    c.xm_pan = pan as i32;
                }
            }
            c.sample = Some(s);
            let sample = &self.module.samples[s];
            if !porta || orig_smp_changed {
                c.xm_finetune = sample.finetune as i32;
            }
            c.xm_transpose = sample.relative_note as i32;
            let meta = &self.bank[s];
            let v = &mut c.voice;
            v.sample = s;
            v.len = meta.left.len() as u32;
            v.c5_speed = meta.c5_speed;
            v.loop_start = meta.loop_start;
            v.loop_end = meta.loop_end;
            v.one_shot_loop_end = meta.one_shot_loop_end;
            v.loop_mode = meta.loop_mode;
            v.gain = meta.volume;
        } else {
            c.sample = None;
            c.voice.active = false;
        }
    }

    fn xm_note_change(
        &mut self,
        ch: usize,
        ast: i32,
        porta: bool,
        reset_env: bool,
        row_has_instrument: bool,
    ) {
        let mut sample_idx = match self.channels[ch].sample {
            Some(s) => s,
            None => return,
        };
        if !self.module.instruments.is_empty() {
            if let Some(ins_idx) = self.channels[ch].xm_instrument {
                if let Some(ins) = self.module.instruments.get(ins_idx) {
                    let (_, sample) = ins
                        .note_sample_map
                        .get(ast as usize)
                        .copied()
                        .unwrap_or((0, 0));
                    if sample > 0 && (sample as usize) <= self.module.samples.len() {
                        sample_idx = sample as usize - 1;
                        self.channels[ch].sample = Some(sample_idx);
                    }
                }
            }
        }
        let sample = &self.module.samples[sample_idx];
        let mut transpose = self.channels[ch].xm_transpose;
        let mut finetune = self.channels[ch].xm_finetune;
        if !porta {
            transpose = sample.relative_note as i32;
            finetune = sample.finetune as i32;
        }
        if porta && !self.channels[ch].voice.active {
            let c = &mut self.channels[ch];
            c.xm_period = 0;
            return;
        }
        let clamped = (ast + transpose).clamp(11, 130);
        let period = self.xm_period_from_note(clamped, finetune);
        if period != 0 {
            let period_step = self.xm_step(period);
            let c = &mut self.channels[ch];
            c.xm_note = clamped;
            c.xm_transpose = transpose;
            c.xm_finetune = finetune;
            if !porta || c.xm_period == 0 {
                c.xm_period = period;
            }
            if porta {
                c.xm_target = period;
                c.xm_porta_reached = false;
            }
            c.xm_porta_active = porta;
            if !porta {
                c.xm_keyoff = false;
                if row_has_instrument {
                    c.xm_notefade = false;
                    c.xm_fadeout = 65_536;
                }
                if reset_env {
                    c.xm_vol_env_pos = 0;
                    c.xm_pan_env_pos = 0;
                }
                c.xm_fast_ramp = true;
                let meta = &self.bank[sample_idx];
                let rate = self.config.sample_rate;
                let v = &mut c.voice;
                v.start(sample_idx, meta, 0.0, 0, rate, 1.0);
                // FT2 starts a new note from silence (leftVol/rightVol = 0).
                v.left.reset(0.0);
                v.right.reset(0.0);
                v.step = period_step;
                if c.xm_filter_enabled && c.xm_cutoff < 127 {
                    xm_setup_filter(c, rate, true);
                }
            }
            let xm_instrument = self.channels[ch].xm_instrument;
            self.apply_note_mute(ch, xm_instrument, sample_idx);
        }
    }

    fn xm_sync_and_advance(&mut self, ch: usize, tick: u16) {
        let ins_envs = self.channels[ch].xm_instrument.and_then(|i| {
            self.module.instruments.get(i).map(|ins| {
                (
                    ins.volume_envelope.clone(),
                    ins.panning_envelope.clone(),
                    ins.fadeout,
                )
            })
        });

        if self.channels[ch].xm_stop_countdown == 0 {
            self.channels[ch].xm_stop_countdown = -1;
            self.channels[ch].voice.active = false;
        } else if self.channels[ch].xm_stop_countdown > 0 {
            self.channels[ch].xm_stop_countdown = 0;
        }
        let mut working = self.channels[ch].xm_period.max(1);
        if self.channels[ch].xm_period > 0 {
            self.channels[ch].xm_period = self.channels[ch].xm_period.max(1);
        }
        let finetune = self.channels[ch].xm_finetune;
        let speed = self.speed as i32;
        let arp_command = self.channels[ch].xm_command;
        let arp = self.channels[ch].xm_arpeggio;
        let mut new_period = working;
        if self.channels[ch].xm_glissando && self.channels[ch].xm_porta_active && new_period > 0 {
            let note = self.xm_note_from_period(new_period, finetune);
            let clamped = self.xm_period_from_note(note, finetune);
            if clamped > 0 {
                new_period = clamped;
            }
        }
        if arp_command == 0 && tick != 0 && arp != 0 && speed > 0 {
            let mut arp_pos = speed - (tick as i32 % speed);
            if arp_pos > 16 {
                arp_pos = 2;
            } else if arp_pos == 16 {
                arp_pos = 0;
            } else {
                arp_pos %= 3;
            }
            if arp_pos != 0 {
                let step = if arp_pos == 1 { arp >> 4 } else { arp & 0x0F };
                let note = self.xm_note_from_period(new_period, finetune) + step as i32;
                let mut p2 = self.xm_period_from_note(note, finetune);
                if note >= 108 {
                    p2 = p2.max(self.xm_period_from_note(108, 0));
                }
                new_period = p2;
            }
        }
        // Vibrato (FT2 double-advance quirk with volume column depth).
        let cell = self.scratch[ch];
        if self.channels[ch].xm_vib_enabled {
            if cell.volume_cmd.op == vol::VIBRATO_DEPTH
                && matches!(cell.effect.op, 0x04 | 0x06)
                && tick != 0
            {
                let c = &mut self.channels[ch];
                c.vib_pos = c.vib_pos.wrapping_add(c.vib_speed);
            }
            let c = &mut self.channels[ch];
            let mut delta = get_vib_delta(c.xm_vib_type, c.vib_pos);
            if c.xm_vib_type & 3 == 1 {
                delta = -delta;
            }
            let vdelta = (-delta * c.vib_depth as i32) / 64;
            if new_period != 0 && vdelta != 0 {
                new_period = (new_period - vdelta).max(1);
            }
            if tick != 0 {
                c.vib_pos = c.vib_pos.wrapping_add(c.vib_speed);
            }
        }
        working = new_period.max(1);

        let mut volume = self.channels[ch].xm_volume;
        // Tremolo.
        if self.channels[ch].xm_trem_enabled {
            let c = &mut self.channels[ch];
            if volume > 0 {
                let mut delta = get_vib_delta(c.xm_trem_type, c.trm_pos);
                if c.xm_trem_type & 3 == 1 {
                    let mut ramp = ((c.trm_pos as u32 * 4) & 0x7F) as i32;
                    let mut vib_pos = c.vib_pos;
                    if tick != 0 && c.xm_vib_enabled {
                        vib_pos = vib_pos.wrapping_add(c.vib_speed);
                    }
                    if (vib_pos & 0x3F) >= 32 {
                        ramp ^= 0x7F;
                    }
                    delta = if (c.trm_pos & 0x3F) >= 32 {
                        -ramp
                    } else {
                        ramp
                    };
                }
                volume += delta * c.trm_depth as i32 / 32;
            }
            if tick != 0 {
                c.trm_pos = c.trm_pos.wrapping_add(c.trm_speed);
            }
        }
        // Tremor.
        {
            let c = &mut self.channels[ch];
            if c.xm_tremor_count & 0x80 != 0 {
                if tick != 0 && c.xm_command == 0x1D {
                    c.xm_tremor_count &= !0x20;
                    if c.xm_tremor_count == 0x80 {
                        c.xm_tremor_count = (c.xm_tremor_param >> 4) | 0xC0;
                    } else if c.xm_tremor_count == 0xC0 {
                        c.xm_tremor_count = (c.xm_tremor_param & 0x0F) | 0x80;
                    } else {
                        c.xm_tremor_count -= 1;
                    }
                    c.xm_fast_ramp = true;
                }
                if c.xm_tremor_count & 0xE0 == 0x80 {
                    volume = 0;
                }
            }
        }
        volume = volume.clamp(0, 256);
        let mut vol14 = volume << 6;
        let mut real_pan = self.channels[ch].xm_pan.clamp(0, 256);
        let notefade = self.channels[ch].xm_notefade;
        let mut fadeout_vol = self.channels[ch].xm_fadeout;
        if let Some((venv, penv, fadeout)) = ins_envs {
            if !venv.nodes.is_empty() && (self.channels[ch].xm_vol_env_enabled || venv.enabled) {
                let envval = env_value(&venv, self.channels[ch].xm_vol_env_pos, 256);
                vol14 = vol14 * envval.clamp(0, 512) / 256;
            }
            if notefade {
                if fadeout != 0 {
                    fadeout_vol -= fadeout as i32 * 2;
                    if fadeout_vol <= 0 {
                        fadeout_vol = 0;
                    }
                    vol14 = vol14 * fadeout_vol / 65_536;
                } else if fadeout_vol == 0 {
                    vol14 = 0;
                }
            }
            if !penv.nodes.is_empty() && (self.channels[ch].xm_pan_env_enabled || penv.enabled) {
                let envval = env_value(&penv, self.channels[ch].xm_pan_env_pos, 64) - 32;
                if real_pan >= 128 {
                    real_pan += envval * (256 - real_pan) / 32;
                } else {
                    real_pan += envval * real_pan / 32;
                }
                real_pan = real_pan.clamp(0, 256);
            }
        } else if notefade {
            fadeout_vol = 0;
            vol14 = 0;
        }
        {
            let c = &mut self.channels[ch];
            c.xm_fadeout = fadeout_vol;
        }
        if self.channels[ch].xm_period <= 0 {
            self.channels[ch].voice.active = false;
        }
        let rate = self.config.sample_rate;
        let master = self.master;
        let fast = self.channels[ch].xm_fast_ramp;
        self.channels[ch].xm_fast_ramp = false;
        let original_scale =
            if self.module.quirks.xm_original_mix || self.module.quirks.xm_compatible_mix {
                2.0 / 3.0
            } else {
                1.0
            };
        let master_global = self.xm_global_volume as f32 / 256.0 * original_scale * master;
        let ramp = self.config.ramp_frames;
        let tick_frames = (self.tick_frames() as u32).max(1);
        working = self.xm_apply_autovibrato(ch, working);
        let step_value = self.xm_step_for(working);
        let c = &mut self.channels[ch];
        if c.voice.active && working > 0 {
            c.voice.step = step_value;
            if !c.voice.released {
                let volume_frac = vol14 as f32 / 16_384.0;
                let pan = real_pan.clamp(0, 255);
                let (pan_l, pan_r) = if self.module.quirks.xm_ft2_panning {
                    let pl = if pan > 0 {
                        xm_pan_table(256 - pan) as f32 / 65_536.0
                    } else {
                        1.0
                    };
                    (pl, xm_pan_table(pan) as f32 / 65_536.0)
                } else {
                    ((256 - pan) as f32 / 256.0, pan as f32 / 256.0)
                };
                let gl = volume_frac * master_global * pan_l * c.voice.gain;
                let gr = volume_frac * master_global * pan_r * c.voice.gain;
                let base_ramp = if self.module.quirks.xm_ft2_ramping {
                    ((rate * 0.005) as u32).max(1)
                } else {
                    ramp
                };
                apply_voice_gains(&mut c.voice, gl, gr, fast, base_ramp, tick_frames);
            }
        } else {
            c.voice.left.reset(0.0);
            c.voice.right.reset(0.0);
        }

        // Increment envelope positions (FT2 style, after the tick was mixed).
        if let Some((venv, penv, _)) = self.channels[ch].xm_instrument.and_then(|i| {
            self.module.instruments.get(i).map(|ins| {
                (
                    ins.volume_envelope.clone(),
                    ins.panning_envelope.clone(),
                    0u16,
                )
            })
        }) {
            let c = &mut self.channels[ch];
            if c.xm_vol_env_enabled && !venv.nodes.is_empty() {
                let mut pos = c.xm_vol_env_pos + 1;
                let mut end_reached = false;
                if let Some((ls, le)) = venv.loop_range {
                    let end = venv.nodes[le as usize].tick as i32;
                    let escape = venv
                        .sustain_range
                        .is_some_and(|(_, se)| le == se && c.xm_keyoff);
                    let _ = ls;
                    if pos == end && !escape {
                        pos = venv.nodes[ls as usize].tick as i32;
                    }
                }
                if let Some((ss, se)) = venv.sustain_range {
                    if !c.xm_keyoff {
                        if pos == venv.nodes[se as usize].tick as i32 + 1 {
                            pos = venv.nodes[ss as usize].tick as i32;
                        }
                    } else if pos > venv.nodes.last().unwrap().tick as i32 {
                        pos = venv.nodes.last().unwrap().tick as i32;
                        end_reached = true;
                    }
                } else if pos > venv.nodes.last().unwrap().tick as i32 {
                    pos = venv.nodes.last().unwrap().tick as i32;
                    end_reached = true;
                }
                if end_reached {
                    if c.xm_keyoff {
                        c.xm_notefade = true;
                    }
                    if venv.nodes.last().unwrap().value == 0 {
                        c.xm_notefade = true;
                        c.xm_fadeout = 0;
                    }
                }
                c.xm_vol_env_pos = pos;
            }
            if c.xm_pan_env_enabled && !penv.nodes.is_empty() {
                let mut pos = c.xm_pan_env_pos + 1;
                if let Some((ls, le)) = penv.loop_range {
                    let end = penv.nodes[le as usize].tick as i32;
                    let escape = penv
                        .sustain_range
                        .is_some_and(|(_, se)| le == se && c.xm_keyoff);
                    if pos == end && !escape {
                        pos = penv.nodes[ls as usize].tick as i32;
                    }
                }
                if let Some((ss, se)) = penv.sustain_range {
                    if !c.xm_keyoff {
                        if pos == penv.nodes[se as usize].tick as i32 + 1 {
                            pos = penv.nodes[ss as usize].tick as i32;
                            c.xm_pan_env_enabled = false;
                        }
                    } else if pos > penv.nodes.last().unwrap().tick as i32 {
                        pos = penv.nodes.last().unwrap().tick as i32;
                    }
                } else if pos > penv.nodes.last().unwrap().tick as i32 {
                    pos = penv.nodes.last().unwrap().tick as i32;
                }
                c.xm_pan_env_pos = pos;
            }
        }
        let _ = tick;
    }

    fn xm_step_for(&self, period: i32) -> f64 {
        self.xm_step(period)
    }

    fn xm_apply_autovibrato(&mut self, ch: usize, period: i32) -> i32 {
        let vib = self.channels[ch]
            .xm_instrument
            .and_then(|i| self.module.instruments.get(i))
            .map(|ins| ins.autovibrato)
            .unwrap_or_default();
        if vib.depth == 0 {
            return period;
        }
        let c = &mut self.channels[ch];
        let max_depth = vib.depth as i32 * 256;
        if vib.sweep == 0 {
            c.auto_vib_depth = max_depth;
        } else {
            if !c.xm_keyoff {
                c.auto_vib_depth += max_depth / vib.sweep as i32;
            }
            if c.auto_vib_depth > max_depth {
                c.auto_vib_depth = max_depth;
            }
        }
        c.auto_vib_pos = c.auto_vib_pos.wrapping_add(vib.rate as u32);
        let pos = c.auto_vib_pos;
        let vdelta: i32 = match vib.waveform {
            1 => {
                if pos & 128 != 0 {
                    64
                } else {
                    -64
                }
            }
            2 => ((0x40u32.wrapping_add(pos / 2) & 0x7F) as i32) - 0x40,
            3 => ((0x40u32.wrapping_sub(pos / 2) & 0x7F) as i32) - 0x40,
            4 => {
                const RANDOM: [i8; 64] = [
                    98, -127, -43, 88, 102, 41, -65, -94, 125, 20, -71, -86, -70, -32, -16, -96,
                    17, 72, 107, -5, 116, -69, -62, -40, 10, -61, 65, 109, -18, -38, -13, -76, -23,
                    88, 21, -94, 8, 106, 21, -112, 6, 109, 20, -88, -30, 9, -127, 118, 42, -34, 89,
                    -4, -51, -72, 21, -29, 112, 123, 84, -101, -92, 98, -54, -95,
                ];
                RANDOM[(pos & 0x3F) as usize] as i32
            }
            _ => -IT_SINUS[(pos & 0xFF) as usize] as i32,
        };
        let n = (vdelta * c.auto_vib_depth) / 256;
        if n == 0 {
            period
        } else {
            (period + n / 64).max(1)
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

    fn note_is_muted(&self, instrument: Option<usize>, sample: usize) -> bool {
        if self.instrument_mode() {
            instrument.is_some_and(|i| self.muted.get(i).copied().unwrap_or(false))
        } else {
            self.muted.get(sample).copied().unwrap_or(false)
        }
    }

    fn current_note_is_muted(&self, ch: usize) -> bool {
        let c = &self.channels[ch];
        self.note_is_muted(c.instrument.checked_sub(1).map(usize::from), c.voice.sample)
    }

    /// Applies instrument/sample mute to a newly triggered note.
    fn apply_note_mute(&mut self, ch: usize, instrument: Option<usize>, sample: usize) {
        if self.note_is_muted(instrument, sample) {
            self.silence_muted_note(ch);
        } else {
            self.channels[ch].muted_note = false;
        }
    }

    /// Recomputes the period after a retrigger that follows a muted note.
    fn restore_retrigger_period(&self, ch: usize) -> Option<f64> {
        let c = &self.channels[ch];
        if self.is_mod() {
            let period = pt_period_from_note(c.note.min(119), c.mod_finetune);
            return (period > 0.0).then_some(period);
        }
        if !matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) {
            return None;
        }
        let (sample, _, _, mapped) = self.resolve_note(c.instrument, c.note.min(119))?;
        let c5 = self.module.samples.get(sample)?.c5_speed.max(1);
        let period = note_period_for(
            mapped,
            c5,
            self.module.format,
            self.module.linear_slides,
            self.it_hertz(),
        ) as f64;
        (period > 0.0).then_some(period)
    }

    /// Silences the channel after a note triggered with a muted instrument or
    /// sample. Mirrors libopenmpt's NoteChange period-0 state: the channel is
    /// silent until an unmuted note triggers.
    fn silence_muted_note(&mut self, ch: usize) {
        let is_mod = self.is_mod();
        let is_xm = self.is_xm();
        Self::mark_note_muted(&mut self.channels[ch], is_mod, is_xm);
    }

    fn mark_note_muted(c: &mut Channel, is_mod: bool, is_xm: bool) {
        c.muted_note = true;
        c.voice.active = false;
        c.voice.step = 0.0;
        c.voice.left.reset(0.0);
        c.voice.right.reset(0.0);
        if is_mod {
            c.mod_period = 0.0;
        } else if is_xm {
            c.xm_period = 0;
        } else {
            c.s3m_period = 0.0;
        }
    }

    fn cycle_tick(&self, tick: u16) -> u16 {
        let period = self.speed.saturating_add(self.frame_delay).max(1);
        tick % period
    }

    fn process_row(&mut self) {
        if self.is_xm() {
            self.process_row_xm();
            return;
        }
        self.pending_jump = None;
        self.pending_break = None;
        self.pending_loop = None;
        self.pattern_delay = 0;
        self.frame_delay = 0;
        self.pattern_delay_seen = false;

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

        // OpenMPT pre-scans MOD speed effects before note delays are
        // classified, so a row with Fxx uses the new speed for its delays.
        if self.is_mod() {
            for cell in &self.scratch {
                if cell.effect.op == fx::SPEED_TEMPO {
                    let p = cell.effect.param;
                    if p > 0 && (p < 0x20 || self.module.quirks.mod_vblank_timing) {
                        self.speed = p as u16;
                    }
                }
            }
        }

        // Carry over notes from out-of-range ProTracker note delays when the
        // new row has no note of its own.
        for ch in 0..self.channels.len() {
            if self.skip_muted_channel(ch) {
                continue;
            }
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

        if self.module.format == ModuleFormat::It {
            for channel in &mut self.channels {
                channel.vib_active = false;
            }
        }
        for ch in 0..self.channels.len() {
            if self.skip_muted_channel(ch) {
                self.channels[ch].effect = 0;
                self.channels[ch].param = 0;
                continue;
            }
            let cell = self.scratch[ch];
            self.process_cell(ch, cell);
        }

        for ch in 0..self.channels.len() {
            if !self.skip_muted_channel(ch) {
                self.tick_effects(ch, 0);
            }
        }
    }

    fn it_hertz(&self) -> bool {
        match self.module.format {
            ModuleFormat::It => self.module.quirks.it_periods_are_hertz,
            ModuleFormat::S3m => self.module.quirks.it_periods_are_hertz,
            _ => true,
        }
    }

    fn skip_muted_channel(&self, ch: usize) -> bool {
        self.module.quirks.s3m_no_muted_channels
            && self.module.format == ModuleFormat::S3m
            && self
                .module
                .channel_settings
                .get(ch)
                .is_some_and(|setting| setting.muted)
    }

    fn process_tick(&mut self, tick: u16) {
        if self.is_xm() {
            for ch in 0..self.channels.len() {
                self.process_effects_xm(ch, tick);
            }
            return;
        }
        let cyc = self.cycle_tick(tick);
        if cyc == 0 && tick > 0 && (!self.is_mod() || self.module.quirks.mod_pt_mode) {
            // Pattern delay repetition: first-tick effects run again on each
            // repetition, but notes are not retriggered.
            for ch in 0..self.channels.len() {
                if self.skip_muted_channel(ch) {
                    continue;
                }
                let cell = self.scratch[ch];
                self.repeat_first_tick_effects(ch, cell);
            }
        }

        // Delayed notes fire on their tick (and on every pattern-delay
        // repetition's tick).
        for ch in 0..self.channels.len() {
            if self.skip_muted_channel(ch) {
                continue;
            }
            let cell = self.scratch[ch];
            if let Note::Pitch(note) = cell.note {
                let mut sparam = cell.effect.param;
                if self.module.format == ModuleFormat::It
                    && cell.effect.op == fx::SPECIAL
                    && sparam == 0
                {
                    sparam = self.channels[ch].old_cmd_ex;
                }
                if cell.effect.op == fx::SPECIAL && (sparam >> 4) == 0x0D {
                    let mut delay = (sparam & 0x0F) as u16;
                    if delay == 0 && self.module.format == ModuleFormat::It {
                        delay = 1;
                    }
                    let period = self.speed.saturating_add(self.frame_delay).max(1);
                    if delay > 0 && delay < period && cyc == delay {
                        let is_porta =
                            matches!(cell.effect.op, fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE)
                                || (matches!(
                                    self.module.format,
                                    ModuleFormat::S3m | ModuleFormat::It
                                ) && cell.volume_cmd.op == vol::TONE_PORTA);
                        if is_porta {
                            self.porta_target_note(ch, note, cell.instrument);
                        } else {
                            self.trigger_delayed_note(ch, note, cell.instrument);
                        }
                    }
                }
            }
        }

        for ch in 0..self.channels.len() {
            if self.skip_muted_channel(ch) {
                continue;
            }
            if self.channels[ch].cut_tick == Some(tick) {
                self.channels[ch].cut_tick = None;
                if self.module.format == ModuleFormat::It {
                    let c = &mut self.channels[ch];
                    c.it_stopped = true;
                    c.voice.step = 0.0;
                    c.it_notefade = true;
                    c.it_fadeout_vol = 0;
                    c.it_fadeout_gain = 0;
                    c.fast_ramp = true;
                } else {
                    self.channels[ch].volume = 0;
                    if self.module.format == ModuleFormat::S3m {
                        self.channels[ch].s3m_paused = true;
                    }
                    self.channels[ch].fast_ramp = true;
                }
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
            if !self.skip_muted_channel(ch) {
                self.tick_effects(ch, cyc);
            }
        }
    }

    /// Re-applies first-tick-only effects on pattern-delay repeats.
    fn repeat_first_tick_effects(&mut self, ch: usize, mut cell: Cell) {
        if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
            && cell.effect.op == fx::SPECIAL
        {
            if cell.effect.param == 0 {
                cell.effect.param = self.channels[ch].old_cmd_ex;
            } else {
                self.channels[ch].old_cmd_ex = cell.effect.param;
            }
        }
        if self.module.format == ModuleFormat::It
            && cell.effect.op == fx::SPECIAL
            && (cell.effect.param >> 4) == 0x0D
        {
            let mut delay = (cell.effect.param & 0x0F) as u16;
            if delay == 0 {
                delay = 1;
            }
            let period = self.speed.saturating_add(self.frame_delay).max(1);
            if delay >= period {
                return;
            }
        }
        if !(self.module.format == ModuleFormat::It
            && matches!(
                cell.volume_cmd.op,
                vol::FINE_VOLUME_SLIDE_UP | vol::FINE_VOLUME_SLIDE_DOWN
            ))
        {
            self.apply_volume_command(ch, cell.volume_cmd);
        }
        self.apply_effect_tick0(ch, cell);
    }

    fn delay_of(&self, cell: &Cell) -> u16 {
        if cell.effect.op == fx::SPECIAL
            && (cell.effect.param >> 4) == 0x0D
            && ((cell.effect.param & 0x0F) > 0 || self.module.format == ModuleFormat::It)
            && matches!(cell.note, Note::Pitch(_))
        {
            let low = (cell.effect.param & 0x0F) as u16;
            if low == 0 {
                if self.module.format == ModuleFormat::It {
                    1
                } else {
                    0
                }
            } else {
                low
            }
        } else {
            0
        }
    }

    fn process_cell(&mut self, ch: usize, mut cell: Cell) {
        let previous_arp = self.channels[ch].s3m_arp_active;
        self.channels[ch].s3m_arp_active = (cell.effect.op == fx::ARPEGGIO
            && cell.effect.param != 0)
            || cell.effect.op == fx::IT_ARPEGGIO_MEM;
        if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
            && cell.effect.op == fx::SPECIAL
        {
            if cell.effect.param == 0 {
                cell.effect.param = self.channels[ch].old_cmd_ex;
            } else {
                self.channels[ch].old_cmd_ex = cell.effect.param;
            }
        }
        if self.module.format == ModuleFormat::S3m
            && cell.effect.op == fx::SPECIAL
            && (cell.effect.param >> 4) == 0x0D
            && (cell.effect.param & 0x0F) == 0
        {
            // ST3 ignores SD0 completely.
            let c = &mut self.channels[ch];
            c.effect = 0;
            c.param = 0;
            c.vol_col_op = 0;
            c.vol_col_param = 0;
            c.row_has_note = false;
            return;
        }
        let delay = self.delay_of(&cell);
        let sd_delay = if cell.effect.op == fx::SPECIAL && (cell.effect.param >> 4) == 0x0D {
            let low = (cell.effect.param & 0x0F) as u16;
            if low == 0 {
                1
            } else {
                low
            }
        } else {
            0
        };
        if self.module.format == ModuleFormat::It
            && sd_delay >= self.speed.saturating_add(self.frame_delay).max(1)
            && sd_delay != 0
        {
            let valid_instrument = if self.instrument_mode() {
                cell.instrument as usize <= self.module.instruments.len()
            } else {
                cell.instrument as usize <= self.module.samples.len()
            };
            if cell.instrument != 0 && valid_instrument {
                self.channels[ch].instrument = cell.instrument;
            }
            let c = &mut self.channels[ch];
            c.effect = 0;
            c.param = 0;
            c.vol_col_op = 0;
            c.vol_col_param = 0;
            c.row_has_note = false;
            return;
        }
        let mut has_note = matches!(cell.note, Note::Pitch(_));
        let is_porta = matches!(cell.effect.op, fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE)
            || (matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
                && cell.volume_cmd.op == vol::TONE_PORTA);

        if self.module.format == ModuleFormat::S3m
            && self.module.quirks.s3m_porta_after_arpeggio
            && previous_arp
            && matches!(cell.effect.op, fx::PORTA_UP | fx::PORTA_DOWN)
            && self.channels[ch].s3m_period > 0.0
        {
            let c5 = self.channels[ch]
                .sample
                .and_then(|s| self.module.samples.get(s))
                .map(|s| s.c5_speed.max(1))
                .unwrap_or(8363);
            let last = self.channels[ch].s3m_arp_last_note.clamp(0, 119) as u8;
            self.channels[ch].s3m_period =
                s3m_period_from_note(last, c5, self.module.linear_slides) as f64;
        }
        // IT: invalid instrument numbers (or an invalid instrument remembered
        // from an earlier row) cancel the note and the instrument number.
        let raw_instrument = cell.instrument;
        if self.module.format == ModuleFormat::It
            && self.instrument_mode()
            && matches!(cell.note, Note::Pitch(_) | Note::None)
        {
            let check = if raw_instrument != 0 {
                raw_instrument
            } else {
                self.channels[ch].old_instrument
            };
            if check != 0 && check as usize > self.module.instruments.len() {
                cell.note = Note::None;
                cell.instrument = 0;
                has_note = false;
            }
        }
        if self.module.format == ModuleFormat::It && raw_instrument != 0 {
            self.channels[ch].old_instrument = raw_instrument;
        }
        // IT Old Effects: an instrument number on a row without a note
        // (including note-off/fade) resets the envelopes immediately.
        if self.module.format == ModuleFormat::It
            && self.instrument_mode()
            && !self.module.quirks.it_modplug_old
            && cell.instrument != 0
            && !has_note
            && ((is_porta && self.module.quirks.it_compatible_gxx)
                || (!is_porta && self.module.quirks.it_old_effects))
        {
            let c = &mut self.channels[ch];
            c.reset_it_envelopes();
            c.fast_ramp = true;
        }
        if matches!(cell.note, Note::NoteCut) {
            if self.module.format == ModuleFormat::It {
                if cell.instrument != 0 {
                    self.it_special_instrument(ch, cell.instrument);
                }
                let c = &mut self.channels[ch];
                c.note = 0;
                c.it_notefade = true;
                c.it_fadeout_vol = 0;
                c.it_fadeout_gain = 0;
                c.it_stopped = true;
                c.voice.step = 0.0;
                c.fast_ramp = true;
            } else {
                let adlib = self.channels[ch]
                    .sample
                    .and_then(|i| self.module.samples.get(i))
                    .is_some_and(|s| s.adlib.is_some());
                if adlib && self.module.format == ModuleFormat::S3m {
                    if let Some(opl) = self.opl.as_mut() {
                        opl.note_off(ch);
                    }
                    let c = &mut self.channels[ch];
                    c.adlib_keyoff = true;
                    c.volume = 64;
                    c.fast_ramp = false;
                } else {
                    let c = &mut self.channels[ch];
                    if self.module.format == ModuleFormat::S3m {
                        c.s3m_paused = true;
                    }
                    c.volume = 0;
                    c.fast_ramp = true;
                    c.xm_volume = 0;
                    c.xm_fast_ramp = true;
                    c.xm_keyoff = true;
                    c.xm_notefade = true;
                    c.xm_fadeout = 0;
                }
            }
        } else if matches!(cell.note, Note::KeyOff | Note::NoteFade) {
            if self.module.format == ModuleFormat::It {
                let oldfx_keyoff = matches!(cell.note, Note::KeyOff)
                    && cell.instrument != 0
                    && self.instrument_mode()
                    && self.module.quirks.it_old_effects
                    && !self.module.quirks.it_modplug_old;
                if cell.instrument != 0 {
                    if oldfx_keyoff {
                        // IT Old Effects + note-off + instrument: if the new
                        // instrument maps the current note to a different
                        // sample, keep playing the old sample but load the new
                        // instrument's volume, panning and envelopes.
                        let note = self.channels[ch].note.min(119) as usize;
                        let mapped = self
                            .module
                            .instruments
                            .get(cell.instrument as usize - 1)
                            .map(|ins| ins.note_sample_map[note].1)
                            .unwrap_or(0) as usize;
                        let mapped_idx = (mapped > 0 && mapped <= self.module.samples.len())
                            .then_some(mapped - 1);
                        let changed = mapped_idx
                            .map(|idx| idx != self.channels[ch].voice.sample)
                            .unwrap_or(false);
                        if changed {
                            let idx = mapped_idx.unwrap();
                            let vol = self.module.samples[idx].default_volume.min(64);
                            let pan = self.bank[idx].pan;
                            let c = &mut self.channels[ch];
                            c.instrument = cell.instrument;
                            c.volume = vol;
                            if let Some(pan) = pan {
                                c.pan = pan;
                                c.restore_pan = Some((128, false));
                                c.surround = false;
                            }
                            c.reset_it_envelopes();
                            c.fast_ramp = true;
                            c.new_instrument = 0;
                        } else {
                            self.it_special_instrument(ch, cell.instrument);
                        }
                    } else {
                        self.it_special_instrument(ch, cell.instrument);
                    }
                }
                if matches!(cell.note, Note::KeyOff) {
                    let inst = self.channels[ch].instrument;
                    let ins = if self.instrument_mode() {
                        inst.checked_sub(1)
                            .and_then(|i| self.module.instruments.get(i as usize))
                    } else {
                        None
                    };
                    let c = &mut self.channels[ch];
                    c.note = 0;
                    Self::apply_it_keyoff(c, ins);
                    // IT Old Effects: note-off next to an instrument number
                    // releases the sample sustain but keeps envelopes/fadeout.
                    if !is_porta
                        && cell.instrument != 0
                        && self.module.quirks.it_old_effects
                        && !self.module.quirks.it_modplug_old
                    {
                        c.it_keyoff = false;
                        c.it_notefade = false;
                        c.reset_it_fadeout();
                        c.fast_ramp = true;
                    }
                } else {
                    self.channels[ch].note = 0;
                    if self.instrument_mode() {
                        self.channels[ch].it_notefade = true;
                    }
                }
            } else {
                let adlib = self.channels[ch]
                    .sample
                    .and_then(|i| self.module.samples.get(i))
                    .is_some_and(|s| s.adlib.is_some());
                if adlib && self.module.format == ModuleFormat::S3m {
                    if let Some(opl) = self.opl.as_mut() {
                        opl.note_off(ch);
                    }
                    self.channels[ch].adlib_keyoff = true;
                } else {
                    let c = &mut self.channels[ch];
                    c.xm_keyoff = true;
                    c.xm_notefade = true;
                }
            }
        }
        self.channels[ch].row_has_note = has_note;
        self.channels[ch].effect = cell.effect.op;
        self.channels[ch].param = cell.effect.param;
        if self.module.format == ModuleFormat::S3m && cell.instrument != 0 {
            self.channels[ch].prev_note_offset = 0;
        }
        if self.is_mod() && self.module.quirks.mod_pt_mode && cell.instrument != 0 {
            // ProTracker resets the stacked sample offset when an
            // instrument number appears on this row.
            self.channels[ch].prev_note_offset = 0;
        }

        if has_note && delay > 0 {
            if delay >= self.speed {
                // The delay never arrives within this row; remember the note
                // so it can carry to the next row like ProTracker does.
                if let Note::Pitch(note) = cell.note {
                    self.channels[ch].carry_note = Some(note);
                }
            }
            if cell.instrument != 0 && self.is_mod() && self.module.quirks.mod_pt_mode {
                // ProTracker loads instrument settings immediately even when
                // the note itself is delayed.
                self.load_instrument_pt(ch, cell.instrument, true);
            }
        } else if has_note {
            if let Note::Pitch(note) = cell.note {
                if is_porta {
                    let restart_porta =
                        matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
                            && (!self.channels[ch].voice.active
                                || self.channels[ch].s3m_paused
                                || (self.channels[ch].it_notefade
                                    && self.channels[ch].it_fadeout_vol == 0));
                    if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) {
                        self.channels[ch].s3m_paused = false;
                    }
                    // S3M/IT: a stopped channel has no active period, so a
                    // portamento note restarts the sample at the target pitch.
                    if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
                        && cell.instrument != 0
                        && !self.instrument_mode()
                    {
                        if let Some(sample) = self.module.samples.get(cell.instrument as usize - 1)
                        {
                            if sample.data.frame_count() != 0 {
                                let channel = &mut self.channels[ch];
                                channel.instrument = cell.instrument;
                                channel.volume = sample.default_volume.min(64);
                            }
                        }
                    }
                    if restart_porta {
                        let instrument = if cell.instrument != 0 {
                            cell.instrument
                        } else {
                            self.channels[ch].instrument
                        };
                        if let Some((sample, semis, gain_scale, mapped)) =
                            self.resolve_note(instrument, note)
                        {
                            let c5 = self.module.samples[sample].c5_speed.max(1);
                            let target = note_period_for(
                                mapped,
                                c5,
                                self.module.format,
                                self.module.linear_slides,
                                self.it_hertz(),
                            ) as f64;
                            let rate = self.config.sample_rate;
                            let meta = &self.bank[sample];
                            let channel = &mut self.channels[ch];
                            channel.instrument = instrument;
                            if self.module.format == ModuleFormat::S3m {
                                channel.s3m_target = Some(target);
                                if channel.s3m_period <= 0.0 {
                                    channel.s3m_period = target;
                                }
                            } else {
                                channel.s3m_target = None;
                                channel.s3m_period = target;
                            }
                            channel.pitch = semis;
                            channel.porta_target = None;
                            channel.fast_ramp = true;
                            if self.module.format == ModuleFormat::It {
                                channel.reset_it_envelopes();
                                channel.it_keyoff = false;
                                channel.it_notefade = false;
                                channel.it_stopped = false;
                            }
                            channel.voice.start(sample, meta, 0.0, 0, rate, gain_scale);
                            let ins = instrument.checked_sub(1).map(usize::from);
                            self.apply_note_mute(ch, ins, sample);
                        }
                    } else {
                        let old_instrument = self.channels[ch].instrument;
                        let old_playing = self.channels[ch].voice.active
                            && !self.channels[ch].s3m_paused
                            && !(self.channels[ch].it_notefade
                                && self.channels[ch].it_fadeout_vol == 0);
                        self.porta_target_note(ch, note, cell.instrument);
                        if self.module.format == ModuleFormat::It {
                            let compat_gxx = self.module.quirks.it_compatible_gxx;
                            if cell.instrument != 0 {
                                let reset = !old_playing || compat_gxx;
                                if reset {
                                    let reset_always = self.channels[ch].it_fadeout_vol == 0
                                        || cell.instrument != old_instrument
                                        || !old_playing
                                        || self.channels[ch].it_keyoff;
                                    let ins = self
                                        .module
                                        .instruments
                                        .get(cell.instrument as usize - 1)
                                        .cloned();
                                    let c = &mut self.channels[ch];
                                    c.fast_ramp = true;
                                    if reset_always {
                                        c.reset_it_envelopes();
                                    } else if let Some(ins) = ins {
                                        if !ins.volume_envelope.carry {
                                            c.it_env_pos[0] = 0;
                                        }
                                        if !ins.panning_envelope.carry {
                                            c.it_env_pos[1] = 0;
                                        }
                                        if !ins.pitch_envelope.carry {
                                            c.it_env_pos[2] = 0;
                                        }
                                    }
                                }
                            }
                            let c = &mut self.channels[ch];
                            let reset_envelope = c.it_notefade && c.it_fadeout_vol == 0;
                            if reset_envelope {
                                c.reset_it_envelopes();
                                c.it_notefade = false;
                            }
                            if !compat_gxx || cell.instrument != 0 {
                                c.it_notefade = false;
                                c.reset_it_fadeout();
                            }
                            if compat_gxx && cell.instrument != 0 {
                                c.it_keyoff = false;
                            }
                        }
                    }
                    if self.is_mod() && cell.effect.op == fx::SAMPLE_OFFSET {
                        self.apply_mod_porta_offset(ch, cell.effect.param);
                    } else if self.module.format == ModuleFormat::It
                        && cell.effect.op == fx::SAMPLE_OFFSET
                    {
                        let p = cell.effect.param;
                        let c = &mut self.channels[ch];
                        if p != 0 {
                            c.offset_memory = (p as u32) << 8;
                        }
                        let offset = c.offset_memory + ((c.hi_offset as u32) << 16);
                        if offset >= c.voice.len
                            || (c.voice.loop_mode.is_some() && offset >= c.voice.loop_end)
                        {
                            c.voice.pos = if self.module.quirks.it_old_effects {
                                c.voice.len as f64
                            } else {
                                0.0
                            };
                        } else {
                            c.voice.pos = offset as f64;
                        }
                    }
                } else {
                    let mut offset = if cell.effect.op == fx::SAMPLE_OFFSET {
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
                    } else if self.module.format == ModuleFormat::S3m && cell.instrument == 0 {
                        let limit = self.channels[ch]
                            .sample
                            .and_then(|s| self.bank.get(s))
                            .map(|m| {
                                let len = if m.one_shot_loop_end.is_some() {
                                    m.left.len() as u32
                                } else if m.loop_mode.is_some() {
                                    m.loop_end
                                } else {
                                    m.left.len() as u32
                                };
                                if len == 0 {
                                    u32::MAX
                                } else {
                                    len - 1
                                }
                            })
                            .unwrap_or(0);
                        self.channels[ch].prev_note_offset.min(limit)
                    } else {
                        0
                    };
                    if self.module.format == ModuleFormat::S3m
                        && cell.effect.op == fx::SAMPLE_OFFSET
                    {
                        self.channels[ch].prev_note_offset = offset;
                    }
                    let pt_mode = self.is_mod() && self.module.quirks.mod_pt_mode;
                    if pt_mode {
                        if cell.effect.op == fx::SAMPLE_OFFSET {
                            let param = offset;
                            let channel = &mut self.channels[ch];
                            channel.prev_note_offset = channel.prev_note_offset.wrapping_add(param);
                            offset = channel.prev_note_offset;
                            channel.prev_note_offset = channel.prev_note_offset.wrapping_add(param);
                        } else if cell.instrument == 0 {
                            let limit = self.channels[ch]
                                .sample
                                .and_then(|s| self.bank.get(s))
                                .map(|m| {
                                    let len = if m.one_shot_loop_end.is_some() {
                                        m.left.len() as u32
                                    } else if m.loop_mode.is_some() {
                                        m.loop_end
                                    } else {
                                        m.left.len() as u32
                                    };
                                    if len == 0 {
                                        u32::MAX
                                    } else {
                                        len - 1
                                    }
                                })
                                .unwrap_or(0);
                            offset = self.channels[ch].prev_note_offset.min(limit);
                        }
                    }
                    if self.module.format == ModuleFormat::It && cell.effect.op == fx::SAMPLE_OFFSET
                    {
                        offset = offset.wrapping_add((self.channels[ch].hi_offset as u32) << 16);
                    }
                    self.trigger_note(ch, note, cell.instrument, offset);
                }
            }
        } else if cell.instrument != 0 && matches!(cell.note, Note::None) {
            self.instrument_without_note(ch, cell.instrument);
        }

        if self.is_mod()
            && self.module.quirks.mod_pt_mode
            && !has_note
            && cell.effect.op == fx::SAMPLE_OFFSET
        {
            let p = cell.effect.param;
            let channel = &mut self.channels[ch];
            if p != 0 {
                channel.offset_memory = (p as u32) << 8;
            }
            let offset = if p != 0 {
                (p as u32) << 8
            } else {
                channel.offset_memory
            };
            channel.prev_note_offset = channel.prev_note_offset.wrapping_add(offset);
        }

        let period = self.speed.saturating_add(self.frame_delay).max(1);
        if self.module.format == ModuleFormat::It && sd_delay > 0 && sd_delay < period {
            let c = &mut self.channels[ch];
            c.vol_col_op = cell.volume_cmd.op;
            c.vol_col_param = cell.volume_cmd.param;
        } else {
            self.apply_volume_command(ch, cell.volume_cmd);
        }
        self.apply_effect_tick0(ch, cell);
    }

    /// Applies a tick-0 sample offset on a ProTracker/MOD note that is
    /// played with portamento. The sample keeps playing, but the offset
    /// still updates the stacked offset memory and moves the read position.
    fn apply_mod_porta_offset(&mut self, ch: usize, raw_param: u8) {
        let p = if raw_param != 0 {
            self.channels[ch].offset_memory = (raw_param as u32) << 8;
            (raw_param as u32) << 8
        } else {
            self.channels[ch].offset_memory
        };
        let pt_mode = self.is_mod() && self.module.quirks.mod_pt_mode;
        let mut offset = p;
        if pt_mode {
            let channel = &mut self.channels[ch];
            channel.prev_note_offset = channel.prev_note_offset.wrapping_add(p);
            offset = channel.prev_note_offset;
            channel.prev_note_offset = channel.prev_note_offset.wrapping_add(p);
        }
        let Some(meta) = self.channels[ch].sample.and_then(|s| self.bank.get(s)) else {
            return;
        };
        if meta.loop_mode.is_some()
            && (offset as usize >= meta.left.len() || offset >= meta.loop_end)
        {
            offset = meta.loop_start;
        }
        let active = !meta.left.is_empty() && (offset as usize) < meta.left.len();
        let muted_note = self.channels[ch].muted_note;
        let channel = &mut self.channels[ch];
        channel.voice.pos = offset as f64;
        channel.voice.active = active && !muted_note;
    }

    fn trigger_delayed_note(&mut self, ch: usize, note: u8, instrument: u8) {
        // ProTracker preloads settings on tick 0; other MOD modes load the
        // instrument together with the delayed note here.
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
            if !delayed {
                channel.fast_ramp = true;
            }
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
            if !delayed {
                channel.fast_ramp = true;
            }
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
            // OpenMPT keeps the instrument number pending even when it
            // selects the sample that is already playing (finetune.mod).
            channel.new_instrument = instrument;
        }
    }

    fn instrument_without_note(&mut self, ch: usize, instrument: u8) {
        if self.is_mod() {
            self.load_instrument_pt(ch, instrument, false);
            return;
        }
        if self.module.format == ModuleFormat::It {
            if instrument == 0 {
                return;
            }
            if self.instrument_mode() {
                if instrument as usize > self.module.instruments.len() {
                    return;
                }
                let different = self.channels[ch].instrument != instrument;
                let stopped = self.channels[ch].it_stopped
                    || self.channels[ch].s3m_paused
                    || !self.channels[ch].voice.active;
                let note = self.channels[ch].note;
                if note != 0 && (different || stopped) {
                    self.trigger_note(ch, note, instrument, 0);
                    return;
                }
                let current: usize = self.channels[ch].voice.sample;
                let mapped: Option<usize> = if !different && note != 0 && !stopped {
                    let ins = self.module.instruments.get(instrument as usize - 1);
                    ins.and_then(|ins| {
                        let (_, slot) = ins.note_sample_map[(note as usize).min(119)];
                        (slot > 0 && (slot as usize) <= self.module.samples.len())
                            .then_some(slot as usize - 1)
                    })
                } else {
                    None
                };
                if let Some(m) = mapped {
                    if current != m
                        && current < self.module.samples.len()
                        && (self.channels[ch].voice.active || !different)
                    {
                        // IT: lone instrument number in a multi-sample
                        // instrument keeps the playing sample but applies the
                        // mapped sample's default volume.
                        self.channels[ch].volume = self.module.samples[m].default_volume.min(64);
                        if (self.channels[ch].voice.active || !different) && !stopped && !different
                        {
                            self.channels[ch].new_instrument = 0;
                            return;
                        }
                    }
                }
                if let Some(sample) = self.module.samples.get(current) {
                    if self.channels[ch].voice.active || !different {
                        self.channels[ch].volume = sample.default_volume.min(64);
                    }
                }
                self.channels[ch].new_instrument = instrument;
                return;
            }
            let target = instrument as usize - 1;
            let stopped = self.channels[ch].it_stopped
                || self.channels[ch].s3m_paused
                || !self.channels[ch].voice.active;
            let different = self.channels[ch].voice.sample != target;
            let note = self.channels[ch].note;
            if note != 0 && (different || stopped) {
                if target >= self.module.samples.len() {
                    // Out-of-range sample number in IT sample mode switches
                    // to an empty sample and stops the voice.
                    let c = &mut self.channels[ch];
                    if c.voice.active {
                        c.voice.offset_left =
                            libm::roundf(c.voice.last_left * 134_217_728.0) as i64;
                        c.voice.offset_right =
                            libm::roundf(c.voice.last_right * 134_217_728.0) as i64;
                        c.voice.offset_delay = false;
                    }
                    c.voice.active = false;
                    c.voice.len = 0;
                    c.it_stopped = false;
                    c.instrument = instrument;
                    c.new_instrument = 0;
                    c.fast_ramp = false;
                    return;
                }
                self.trigger_note(ch, note, instrument, 0);
                return;
            }
            if let Some(sample) = self.module.samples.get(target) {
                self.channels[ch].volume = sample.default_volume.min(64);
            }
            self.channels[ch].new_instrument = instrument;
            if self.module.quirks.it_old_effects {
                let c = &mut self.channels[ch];
                c.reset_it_envelopes();
                c.fast_ramp = true;
            }
            return;
        }
        self.channels[ch].instrument = instrument;
        if !self.instrument_mode() {
            if let Some(sample) = self.module.samples.get(instrument as usize - 1) {
                self.channels[ch].volume = sample.default_volume.min(64);
            }
        }
    }

    /// Recalls the default volume of the sample selected by an IT special-note
    /// instrument number and remembers the instrument for the next note.
    fn it_special_instrument(&mut self, ch: usize, instrument: u8) {
        if instrument == 0 {
            return;
        }
        let sample_idx = if self.instrument_mode() {
            let Some(ins) = self.module.instruments.get(instrument as usize - 1) else {
                return;
            };
            let note = self.channels[ch].note.min(119) as usize;
            let smp = ins.note_sample_map[note].1 as usize;
            (smp > 0 && smp <= self.module.samples.len()).then_some(smp - 1)
        } else if (instrument as usize) <= self.module.samples.len() {
            Some(instrument as usize - 1)
        } else {
            return;
        };
        if let Some(idx) = sample_idx {
            self.channels[ch].volume = self.module.samples[idx].default_volume.min(64);
        }
        self.channels[ch].new_instrument = instrument;
    }

    fn apply_it_keyoff(channel: &mut Channel, ins: Option<&Instrument>) {
        let set_fade = match ins {
            Some(ins) => {
                !ins.volume_envelope.enabled
                    || (ins.volume_envelope.loop_range.is_some() && ins.fadeout != 0)
            }
            None => false,
        };
        channel.it_keyoff = true;
        if set_fade {
            channel.it_notefade = true;
        }
        channel.voice.key_off();
    }

    fn apply_it_dna(channel: &mut Channel, action: DuplicateCheckAction, ins: Option<&Instrument>) {
        match action {
            DuplicateCheckAction::Cut => {
                Self::apply_it_keyoff(channel, ins);
                channel.volume = 0;
                channel.it_fadeout_vol = 0;
                channel.it_fadeout_gain = 0;
                channel.it_notefade = true;
                channel.fast_ramp = true;
            }
            DuplicateCheckAction::NoteOff => Self::apply_it_keyoff(channel, ins),
            DuplicateCheckAction::NoteFade => channel.it_notefade = true,
        }
        if channel.volume == 0 {
            channel.it_fadeout_vol = 0;
            channel.it_fadeout_gain = 0;
            channel.it_notefade = true;
            channel.fast_ramp = true;
        }
    }

    fn check_nna_it(&mut self, ch: usize, instr: u8, note: u8) {
        let old_inst_id = self.channels[ch].instrument;
        let old_note = self.channels[ch].note;
        let old_sample = self.channels[ch].voice.sample;
        let old_ins = if old_inst_id != 0 {
            self.module
                .instruments
                .get(old_inst_id as usize - 1)
                .cloned()
        } else {
            None
        };
        let valid_new = instr != 0 && (instr as usize) <= self.module.instruments.len();
        let new_ins = if valid_new {
            self.module.instruments.get(instr as usize - 1).cloned()
        } else {
            None
        };
        let pins_id = if valid_new { instr } else { old_inst_id };
        let pins_ins = if valid_new { new_ins } else { old_ins.clone() };
        let mapped_slot = pins_ins
            .as_ref()
            .map(|ins| ins.note_sample_map[note.min(119) as usize].1)
            .unwrap_or(0);
        if mapped_slot == 0 {
            // IT: an empty note map slot ignores the note, including NNA/DNA.
            return;
        }
        let new_sample = if mapped_slot as usize <= self.module.samples.len() {
            Some(mapped_slot as usize - 1)
        } else {
            None
        };
        let dna_matches =
            |dct: DuplicateCheckType, ex_id: u8, ex_note: u8, ex_sample: usize| -> bool {
                if pins_ins.is_none() {
                    return false;
                }
                match dct {
                    DuplicateCheckType::Off => false,
                    DuplicateCheckType::Note => pins_id == ex_id && ex_note == note,
                    DuplicateCheckType::Sample => new_sample == Some(ex_sample) && pins_id == ex_id,
                    DuplicateCheckType::Instrument => pins_id == ex_id,
                }
            };
        if let Some(ex_ins) = old_ins.as_ref() {
            if dna_matches(ex_ins.dct, old_inst_id, old_note, old_sample) {
                let action = ex_ins.dca;
                Self::apply_it_dna(&mut self.channels[ch], action, Some(ex_ins));
            }
        }
        let bg_count = self.background.len();
        for i in 0..bg_count {
            if self.background[i].master_ch != ch {
                continue;
            }
            let ex_id = self.background[i].instrument;
            let ex_ins = if ex_id != 0 {
                self.module.instruments.get(ex_id as usize - 1).cloned()
            } else {
                None
            };
            let Some(ex_ins) = ex_ins else {
                continue;
            };
            if dna_matches(
                ex_ins.dct,
                ex_id,
                self.background[i].note,
                self.background[i].voice.sample,
            ) {
                let action = ex_ins.dca;
                Self::apply_it_dna(&mut self.background[i], action, Some(&ex_ins));
            }
        }

        if !self.channels[ch].voice.active
            || self.channels[ch].s3m_paused
            || self.channels[ch].it_stopped
        {
            return;
        }
        let nna = self.channels[ch].it_nna;
        if nna == NewNoteAction::Cut {
            return;
        }
        let mut bg = self.channels[ch].clone();
        bg.master_ch = ch;
        bg.effect = 0;
        bg.param = 0;
        bg.vol_col_op = 0;
        bg.vol_col_param = 0;
        bg.row_has_note = false;
        bg.new_instrument = 0;
        bg.it_vib_amount = 0;
        bg.it_vib_amount2 = 0;
        bg.s3m_paused = false;
        bg.fast_ramp = false;
        bg.tremor_off = false;
        bg.tremor_count = 0;
        bg.tremolo_delta = 0;
        bg.xm_tremolo_delta = 0;
        bg.it_trigger_note = false;
        bg.porta_target = None;
        bg.s3m_target = None;
        match nna {
            NewNoteAction::NoteOff => Self::apply_it_keyoff(&mut bg, old_ins.as_ref()),
            NewNoteAction::NoteFade => bg.it_notefade = true,
            NewNoteAction::Continue => {}
            NewNoteAction::Cut => {}
        }
        let mut slot = None;
        for (i, b) in self.background.iter().enumerate() {
            if b.master_ch == ch && !b.voice.active {
                slot = Some(i);
                break;
            }
        }
        if let Some(i) = slot {
            self.background[i] = bg;
        } else {
            self.background.push(bg);
        }
    }

    fn trigger_note(&mut self, ch: usize, note: u8, instrument: u8, offset: u32) {
        if self.is_mod() {
            self.trigger_note_mod(ch, note, instrument, offset);
            return;
        }
        let note = note.min(119);
        let mut instrument = instrument;
        if self.module.format == ModuleFormat::It
            && instrument == 0
            && self.channels[ch].new_instrument != 0
        {
            instrument = self.channels[ch].new_instrument;
            self.channels[ch].new_instrument = 0;
        }
        if self.module.format == ModuleFormat::It {
            self.channels[ch].it_last_note = note;
            if self.instrument_mode() {
                let check = if instrument != 0 {
                    instrument
                } else {
                    self.channels[ch].instrument
                };
                if check == 0 || check as usize > self.module.instruments.len() {
                    // Initial note memory still records the note when no
                    // instrument is loaded in instrument mode.
                    self.channels[ch].note = note;
                    return;
                }
                let mapped =
                    self.module.instruments[check as usize - 1].note_sample_map[note as usize].1;
                if mapped == 0 {
                    // IT: ignore notes that point at an empty note map slot,
                    // but remember the new instrument number.
                    if instrument != 0 {
                        self.channels[ch].instrument = instrument;
                    }
                    self.channels[ch].new_instrument = 0;
                    return;
                }
            } else if instrument != 0 {
                let target = instrument as usize - 1;
                if target >= self.module.samples.len() {
                    let c = &mut self.channels[ch];
                    if c.voice.active {
                        c.voice.offset_left =
                            libm::roundf(c.voice.last_left * 134_217_728.0) as i64;
                        c.voice.offset_right =
                            libm::roundf(c.voice.last_right * 134_217_728.0) as i64;
                        c.voice.offset_delay = false;
                    }
                    c.voice.active = false;
                    c.voice.len = 0;
                    c.it_stopped = false;
                    c.instrument = instrument;
                    c.new_instrument = 0;
                    c.fast_ramp = false;
                    return;
                }
            }
        }
        if self.module.format == ModuleFormat::It && self.instrument_mode() {
            self.check_nna_it(ch, instrument, note);
        }
        if self.module.format == ModuleFormat::It && self.instrument_mode() {
            let ins_id = if instrument != 0 {
                instrument
            } else {
                self.channels[ch].instrument
            };
            if let Some(ins) = self
                .module
                .instruments
                .get(ins_id.saturating_sub(1) as usize)
            {
                self.channels[ch].it_nna = ins.nna;
            }
        }
        let previous_instrument = self.channels[ch].instrument;
        let old_keyoff = self.channels[ch].it_keyoff;
        let old_fadeout = self.channels[ch].it_fadeout_vol;
        let old_notefade = self.channels[ch].it_notefade;
        let old_playing = self.channels[ch].voice.active
            && !self.channels[ch].it_stopped
            && !self.channels[ch].s3m_paused
            && self.channels[ch].voice.len > 0;
        let inst = if instrument != 0 {
            instrument
        } else {
            previous_instrument
        };
        if instrument != 0 {
            self.channels[ch].instrument = instrument;
            if self.module.format == ModuleFormat::It {
                self.channels[ch].it_vol_env_disabled = false;
            }
        }
        self.channels[ch].new_instrument = 0;
        if self.module.format == ModuleFormat::It && instrument != 0 {
            if let Some(ins) = self.module.instruments.get(instrument as usize - 1) {
                let c = &mut self.channels[ch];
                if let Some(cutoff) = ins.filter_cutoff {
                    c.it_cutoff = cutoff;
                }
                if let Some(reso) = ins.filter_resonance {
                    c.it_resonance = reso;
                }
                apply_it_filter_mode(c, ins.filter_mode);
            }
        }
        let Some((sample, semis, gain_scale, mapped)) = self.resolve_note(inst, note) else {
            let c = &mut self.channels[ch];
            c.voice.active = false;
            c.voice.len = 0;
            c.note = note;
            if instrument != 0 {
                c.instrument = instrument;
            }
            c.new_instrument = 0;
            c.it_stopped = false;
            c.it_notefade = false;
            c.it_keyoff = false;
            c.fast_ramp = false;
            return;
        };
        let is_it = self.module.format == ModuleFormat::It;
        let (vol_swing_setting, pan_swing_setting, ins_vol) = if is_it {
            let ins = if self.instrument_mode() && inst != 0 {
                self.module.instruments.get(inst as usize - 1)
            } else {
                None
            };
            let instr_gv = ins.map(|i| i.global_volume as i32).unwrap_or(128);
            let ins_vol =
                (self.module.samples[sample].global_volume as i32 * instr_gv / 128).min(64);
            (
                ins.map(|i| i.volume_swing).unwrap_or(0),
                ins.map(|i| i.pan_swing).unwrap_or(0),
                ins_vol,
            )
        } else {
            (0, 0, 0)
        };
        let vol_swing = if vol_swing_setting != 0 {
            let r = random_i8(&mut self.rng) as i32;
            ((r * vol_swing_setting as i32) / 64 + 1) * ins_vol / 199
        } else {
            0
        };
        let pan_swing = if pan_swing_setting != 0 {
            let r = random_i8(&mut self.rng) as i32;
            ((r * pan_swing_setting as i32 * 4) / 128) as i16
        } else {
            0
        };
        self.channels[ch].sample = Some(sample);
        if is_it {
            self.channels[ch].it_ins_vol = ins_vol.min(64) as u8;
        }

        if is_it {
            if let Some((pan, surround)) = self.channels[ch].restore_pan.take() {
                let c = &mut self.channels[ch];
                c.pan = pan;
                if surround {
                    c.surround = true;
                }
            }
            let mut new_pan = None;
            if self.instrument_mode() && inst != 0 {
                if let Some(ins) = self.module.instruments.get(inst as usize - 1) {
                    if let Some(pan) = ins.default_pan {
                        new_pan = Some(pan);
                    }
                }
            }
            if let Some(pan) = self.bank[sample].pan {
                new_pan = Some(pan);
            }
            if let Some(pan) = new_pan {
                let c = &mut self.channels[ch];
                c.restore_pan = Some((c.pan, c.surround));
                c.pan = pan;
                c.surround = false;
            }
            if self.instrument_mode() && inst != 0 {
                if let Some(ins) = self.module.instruments.get(inst as usize - 1) {
                    if ins.pitch_pan_separation != 0 {
                        let c = &mut self.channels[ch];
                        if c.restore_pan.is_none() {
                            c.restore_pan = Some((c.pan, c.surround));
                        }
                        let delta = (note as i32 - ins.pitch_pan_center as i32)
                            * ins.pitch_pan_separation as i32
                            / 2;
                        c.pan = (c.pan as i32 + delta).clamp(0, 255) as u8;
                    }
                }
            }
        } else if let Some(pan) = self.bank[sample].pan {
            self.channels[ch].pan = pan;
        }
        if instrument != 0 {
            self.channels[ch].volume = self.module.samples[sample].default_volume.min(64);
        }
        let rate = self.config.sample_rate;
        let meta = &self.bank[sample];
        let is_s3m_it = matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It);
        let c5 = self.module.samples[sample].c5_speed.max(1);
        let period = if is_s3m_it {
            note_period_for(
                mapped,
                c5,
                self.module.format,
                self.module.linear_slides,
                self.it_hertz(),
            ) as f64
        } else {
            0.0
        };
        let it_inst_mode = is_it && self.instrument_mode();
        let instrument_changed = instrument != 0 && instrument != previous_instrument;
        let channel = &mut self.channels[ch];
        channel.note = note;
        channel.panbrello_offset = 0;
        if is_it {
            channel.pan_swing = pan_swing;
            channel.it_trigger_note = true;
            channel.it_filter_enabled = false;
            channel.it_stopped = false;
            if it_inst_mode {
                let ins = channel
                    .instrument
                    .checked_sub(1)
                    .and_then(|i| self.module.instruments.get(i as usize));
                if let Some(ins) = ins {
                    let reset = !old_playing
                        || (instrument != 0
                            && (old_notefade || old_keyoff)
                            && self.module.quirks.it_old_effects);
                    let reset_all = old_fadeout == 0 || instrument_changed || old_keyoff;
                    if reset_all {
                        channel.reset_it_env_positions();
                    } else if reset {
                        channel.fast_ramp = true;
                        if !ins.volume_envelope.carry {
                            channel.it_env_pos[0] = 0;
                        }
                        if !ins.panning_envelope.carry {
                            channel.it_env_pos[1] = 0;
                        }
                        if !ins.pitch_envelope.carry {
                            channel.it_env_pos[2] = 0;
                        }
                    } else if !ins.volume_envelope.enabled {
                        channel.it_env_pos[0] = 0;
                    }
                    // NoteChange resets every envelope without the carry flag.
                    if !ins.volume_envelope.carry {
                        channel.it_env_pos[0] = 0;
                    }
                    if !ins.panning_envelope.carry {
                        channel.it_env_pos[1] = 0;
                    }
                    if !ins.pitch_envelope.carry {
                        channel.it_env_pos[2] = 0;
                    }
                }
            }
            channel.it_keyoff = false;
            channel.it_notefade = false;
            channel.reset_it_fadeout();
        }
        channel.pitch = semis;
        if is_it {
            channel.auto_vib_pos = 0;
            channel.auto_vib_depth = 0;
        }
        channel.porta_target = None;
        channel.s3m_period = period;
        channel.s3m_target = if self.module.format == ModuleFormat::S3m {
            Some(period)
        } else {
            None
        };
        channel.s3m_paused = false;
        if self.module.format == ModuleFormat::S3m {
            channel.retrig_count = 0;
            channel.tremor_count = 0;
        }
        if is_s3m_it {
            channel.vib_pos = 0;
        }
        channel.fast_ramp = true;
        let mut offset = offset;
        if is_it && offset != 0 {
            let sample_len = meta.left.len() as u32;
            if offset >= sample_len || (meta.loop_mode.is_some() && offset >= meta.loop_end) {
                offset = if self.module.quirks.it_old_effects {
                    sample_len
                } else {
                    0
                };
            }
        }
        if self.module.format == ModuleFormat::S3m
            && meta.loop_mode.is_some()
            && meta.loop_end > 0
            && offset >= meta.loop_end
        {
            let span = meta.loop_end.saturating_sub(meta.loop_start);
            if span > 0 {
                offset = (offset - meta.loop_start) % span + meta.loop_start;
            }
        }
        let s3m_offset_out_of_range = self.module.format == ModuleFormat::S3m
            && (offset >= meta.left.len() as u32
                || (meta.loop_mode.is_some() && offset >= meta.loop_end));
        channel
            .voice
            .start(sample, meta, semis, offset, rate, gain_scale);
        if s3m_offset_out_of_range {
            channel.voice.active = false;
        }
        if is_it && vol_swing != 0 {
            channel.voice.gain = (ins_vol + vol_swing).clamp(0, 64) as f32 / 64.0;
        }
        if let Some(patch) = self.module.samples.get(sample).and_then(|s| s.adlib) {
            if let Some(opl) = self.opl.as_mut() {
                opl.patch(ch, &patch);
                opl.note_off(ch);
            }
            self.channels[ch].adlib_keyoff = false;
        }
        let ins = inst.checked_sub(1).map(usize::from);
        self.apply_note_mute(ch, ins, sample);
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
        let mut offset = offset;
        if meta.loop_mode.is_some()
            && (offset as usize >= meta.left.len() || offset >= meta.loop_end)
        {
            offset = meta.loop_start;
        }
        {
            let channel = &mut self.channels[ch];
            channel.mod_period = period;
            channel.note = note;
            channel.vib_pos = 0;
            channel.trm_pos = 0;
            channel.tremolo_delta = 0;
            channel.fast_ramp = true;
            channel
                .voice
                .start(sample_idx, meta, 0.0, offset, rate, 1.0);
            if channel.voice.active {
                channel.voice.step = pt_step(period, rate);
            }
        }
        self.apply_note_mute(ch, None, sample_idx);
    }

    fn porta_target_note(&mut self, ch: usize, note: u8, instrument: u8) {
        if self.is_mod() {
            let note = note.min(119);
            let rate = self.config.sample_rate;
            let old_sample = self.channels[ch].sample;
            let newly_stopped = !self.channels[ch].voice.active;
            if instrument != 0 {
                let Some(sample) = self.module.samples.get(instrument as usize - 1).cloned() else {
                    return;
                };
                let sample_idx = instrument as usize - 1;
                let swap_on_loop = self.module.quirks.pt_swap_on_loop;
                let sample_changed = old_sample.is_some() && old_sample != Some(sample_idx);
                let finetune = if sample_changed {
                    sample_finetune_nibble(&sample)
                } else {
                    self.channels[ch].mod_finetune
                };
                let target_period = pt_period_from_note(note, finetune);
                let old_period = self.channels[ch].mod_period;
                let restart_period = if old_period > 0.0 {
                    old_period
                } else {
                    target_period
                };
                // libopenmpt keeps a smooth tick ramp only while the old
                // sample keeps playing through a sample change on portamento.
                let smooth_volume = !newly_stopped && old_sample != Some(sample_idx);
                let mut restart = false;
                {
                    let channel = &mut self.channels[ch];
                    channel.instrument = instrument;
                    channel.volume = sample.default_volume.min(64);
                    channel.fast_ramp = !smooth_volume;
                    channel.mod_finetune = finetune;
                    if newly_stopped {
                        // NoteChange switches samples immediately when the
                        // previous sample has already stopped (PortaSwapPT).
                        channel.sample = Some(sample_idx);
                        channel.new_instrument = 0;
                        restart = true;
                    } else if old_sample != Some(sample_idx) {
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
                        channel.mod_period = period;
                        channel.voice.start(sample_idx, meta, 0.0, 0, rate, 1.0);
                        channel.voice.step = pt_step(period, rate);
                    } else {
                        channel.voice.active = false;
                    }
                }
            } else if newly_stopped {
                // Tone portamento without instrument on a stopped channel
                // restarts the current sample from position 0. After a muted
                // note the old period is 0, so use the target period.
                let sample_idx = self.channels[ch].sample;
                let target = pt_period_from_note(note, self.channels[ch].mod_finetune);
                let period = if self.channels[ch].mod_period > 0.0 {
                    self.channels[ch].mod_period
                } else {
                    target
                };
                if let Some(sample_idx) = sample_idx {
                    if sample_idx < self.module.samples.len()
                        && !self.bank[sample_idx].left.is_empty()
                        && period > 0.0
                    {
                        let meta = &self.bank[sample_idx];
                        let channel = &mut self.channels[ch];
                        channel.new_instrument = 0;
                        channel.fast_ramp = true;
                        channel.voice.start(sample_idx, meta, 0.0, 0, rate, 1.0);
                        channel.voice.step = pt_step(period, rate);
                    }
                }
            }
            let finetune = self.channels[ch].mod_finetune;
            let target = pt_period_from_note(note, finetune);
            self.channels[ch].porta_target_period = Some(target);
            self.channels[ch].note = note;
            if let Some(sample) = self.channels[ch].sample {
                self.apply_note_mute(ch, None, sample);
            }
            return;
        }

        let inst = if instrument != 0 {
            instrument
        } else {
            self.channels[ch].instrument
        };
        if instrument != 0 {
            self.channels[ch].instrument = instrument;
            if self.module.format == ModuleFormat::It {
                if let Some(ins) = self.module.instruments.get(instrument as usize - 1) {
                    self.channels[ch].it_nna = ins.nna;
                }
            }
        }
        if instrument != 0
            && self.module.format == ModuleFormat::It
            && !self.instrument_mode()
            && (instrument as usize) > self.module.samples.len()
        {
            let old_playing = {
                let c = &self.channels[ch];
                c.voice.active
                    && !c.s3m_paused
                    && !c.it_stopped
                    && c.voice.step != 0.0
                    && !(c.it_notefade && c.it_fadeout_vol == 0)
            };
            if self.module.format == ModuleFormat::It
                && self.module.quirks.it_compatible_gxx
                && old_playing
            {
                // Compatible Gxx blocks the sample change (and the invalid
                // sample switch) while the old sample is still playing.
                let old_sample = self.channels[ch].voice.sample;
                let c5 = self
                    .module
                    .samples
                    .get(old_sample)
                    .map(|s| s.c5_speed.max(1))
                    .unwrap_or(1);
                let target = note_period_for(
                    note.min(119),
                    c5,
                    self.module.format,
                    self.module.linear_slides,
                    self.it_hertz(),
                ) as f64;
                let c = &mut self.channels[ch];
                c.s3m_target = Some(target);
                if self.module.format == ModuleFormat::It {
                    c.volume = self.module.samples[old_sample].default_volume.min(64);
                }
                self.apply_note_mute(ch, None, old_sample);
                return;
            }
            // IT sample mode: an out-of-range instrument number switches to
            // an empty sample, stopping the voice with an anti-click tail.
            let c = &mut self.channels[ch];
            if c.voice.active {
                c.voice.offset_left = libm::roundf(c.voice.last_left * 134_217_728.0) as i64;
                c.voice.offset_right = libm::roundf(c.voice.last_right * 134_217_728.0) as i64;
                c.voice.offset_delay = false;
            }
            c.voice.active = false;
            c.voice.len = 0;
            c.fast_ramp = false;
            return;
        }
        if self.module.format == ModuleFormat::It && self.instrument_mode() {
            if let Some(ins) = inst
                .checked_sub(1)
                .and_then(|i| self.module.instruments.get(i as usize))
            {
                if ins.note_sample_map[note.min(119) as usize].1 == 0 {
                    // IT: portamento to an empty note map slot is ignored;
                    // the previous note keeps playing.
                    if instrument != 0 {
                        self.channels[ch].instrument = instrument;
                    }
                    self.channels[ch].new_instrument = 0;
                    return;
                }
            }
        }
        if self.module.format == ModuleFormat::S3m
            && !self.instrument_mode()
            && instrument != 0
            && (instrument as usize) > self.module.samples.len()
        {
            // ST3: an invalid sample number on a portamento row keeps the
            // playing sample and still updates the portamento target.
            let c5 = self.channels[ch]
                .sample
                .and_then(|s| self.module.samples.get(s))
                .map(|s| s.c5_speed.max(1))
                .unwrap_or(8363);
            let target = note_period_for(
                note.min(119),
                c5,
                self.module.format,
                self.module.linear_slides,
                self.it_hertz(),
            ) as f64;
            let sample = self.channels[ch].voice.sample;
            self.channels[ch].note = note.min(119);
            self.channels[ch].s3m_target = Some(target);
            self.channels[ch].new_instrument = 0;
            self.apply_note_mute(ch, None, sample);
            return;
        }
        if let Some((sample, mut semis, gain_scale, mapped)) =
            self.resolve_note(inst, note.min(119))
        {
            let it_hertz = self.it_hertz();
            let is_s3m_it = matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It);
            let old_sample = self.channels[ch].voice.sample;
            let old_playing = {
                let c = &self.channels[ch];
                c.voice.active
                    && !c.s3m_paused
                    && !c.it_stopped
                    && c.voice.step != 0.0
                    && !(c.it_notefade && c.it_fadeout_vol == 0)
            };
            let blocked_by_compat = is_s3m_it
                && instrument != 0
                && self.module.quirks.it_compatible_gxx
                && old_playing
                && old_sample != sample;
            let s3m_porta_keep = self.module.format == ModuleFormat::S3m
                && self.module.quirks.s3m_porta_sample_change
                && instrument != 0
                && old_playing
                && old_sample != sample;
            let sample_changed =
                instrument != 0 && is_s3m_it && old_sample != sample && !s3m_porta_keep;
            let effective_sample = if sample_changed && !blocked_by_compat {
                sample
            } else {
                old_sample
            };
            let it_inst_mode = self.instrument_mode();
            let new_has_data = !self.bank[sample].left.is_empty();
            if s3m_porta_keep {
                let c = &mut self.channels[ch];
                c.instrument = instrument;
                if new_has_data {
                    c.volume = self.module.samples[sample].default_volume.min(64);
                    c.voice.c5_speed = self.module.samples[sample].c5_speed.max(1) as f64;
                }
            } else if sample_changed && !blocked_by_compat {
                let meta = &self.bank[sample];
                let c = &mut self.channels[ch];
                c.instrument = instrument;
                c.volume = self.module.samples[sample].default_volume.min(64);
                c.fast_ramp = false;
                c.voice.change_sample(sample, meta, gain_scale);
                if self.module.format == ModuleFormat::It && !it_inst_mode {
                    c.it_trigger_note = true;
                }
            } else if instrument != 0 && is_s3m_it {
                // Instrument change without a sample change (or blocked by
                // Compatible Gxx): keep the playing sample, load its default
                // volume and the new instrument's gain/pan/envelopes.
                let c = &mut self.channels[ch];
                if it_inst_mode {
                    c.instrument = instrument;
                }
                c.volume = self.module.samples[effective_sample].default_volume.min(64);
                let old_meta_gain = self.bank[effective_sample].volume;
                c.voice.gain = old_meta_gain * gain_scale;
                if blocked_by_compat {
                    let c5 = self.module.samples[effective_sample].c5_speed.max(1);
                    let semis_blocked =
                        12.0 * libm::log2((it_note_frequency(mapped, c5) as f64) / c5 as f64);
                    semis = if it_hertz { semis_blocked } else { semis };
                }
            }
            let channel = &mut self.channels[ch];
            if is_s3m_it {
                channel.note = note.min(119);
                let c5 = if s3m_porta_keep && new_has_data {
                    self.module.samples[sample].c5_speed.max(1)
                } else {
                    self.module.samples[effective_sample].c5_speed.max(1)
                };
                channel.s3m_target = Some(note_period_for(
                    mapped,
                    c5,
                    self.module.format,
                    self.module.linear_slides,
                    it_hertz,
                ) as f64);
            } else {
                channel.porta_target = Some(semis);
            }
            let ins = inst.checked_sub(1).map(usize::from);
            self.apply_note_mute(ch, ins, effective_sample);
        } else {
            let c = &mut self.channels[ch];
            if c.voice.active {
                c.voice.offset_left = libm::roundf(c.voice.last_left * 134_217_728.0) as i64;
                c.voice.offset_right = libm::roundf(c.voice.last_right * 134_217_728.0) as i64;
                c.voice.offset_delay = false;
            }
            c.voice.active = false;
            c.voice.len = 0;
            c.note = note.min(119);
            if instrument != 0 {
                c.instrument = instrument;
            }
            c.new_instrument = 0;
            c.fast_ramp = false;
        }
    }

    /// Maps a 1-based instrument (or sample, in sample mode) and a note onto a
    /// 0-based sample index plus its pitch offset in semitones.
    fn resolve_note(&self, instrument: u8, note: u8) -> Option<(usize, f64, f32, u8)> {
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
        let mut semis = (mapped as f64 - 60.0) + meta.relative_note + meta.finetune;
        if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) {
            let c5 = self.module.samples[sample].c5_speed.max(1);
            let freq_fixed = if self.it_hertz() {
                it_note_frequency(mapped, c5) << 4
            } else {
                s3m_frequency_fixed(mapped, c5, self.module.linear_slides)
            };
            if freq_fixed > 0 {
                let freq = freq_fixed as f64 / 16.0;
                semis = 12.0 * libm::log2(freq / c5 as f64);
            }
        }
        Some((sample, semis, gain_scale, mapped))
    }

    fn apply_volume_command(&mut self, ch: usize, cmd: VolumeCommand) {
        let (op, param) = (cmd.op, cmd.param);
        self.channels[ch].vol_col_op = op;
        self.channels[ch].vol_col_param = param;
        match op {
            vol::SET_VOLUME => {
                self.channels[ch].volume = param.min(64);
                self.channels[ch].fast_ramp = true;
            }
            vol::SET_PAN => {
                let c = &mut self.channels[ch];
                c.pan = param;
                c.fast_ramp = true;
                c.surround = false;
                c.restore_pan = None;
                if self.module.format == ModuleFormat::It {
                    c.pan_swing = 0;
                    c.panbrello_offset = 0;
                }
            }
            vol::VIBRATO_SPEED => {
                if self.module.format != ModuleFormat::It && param != 0 {
                    self.channels[ch].vib_speed = param;
                }
            }
            vol::VIBRATO_DEPTH => {
                if self.module.format != ModuleFormat::It && param != 0 {
                    self.channels[ch].vib_depth = param;
                }
            }
            vol::TONE_PORTA
                if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) =>
            {
                const PORTA_SPEED: [u8; 16] = [
                    0, 1, 4, 8, 16, 32, 64, 96, 128, 255, 255, 255, 255, 255, 255, 255,
                ];
                let p = PORTA_SPEED[(param & 0x0F) as usize];
                if p != 0 {
                    self.channels[ch].porta_speed = p;
                }
            }
            vol::VOLUME_SLIDE_UP | vol::VOLUME_SLIDE_DOWN
                if self.module.format == ModuleFormat::It =>
            {
                if param != 0 {
                    self.channels[ch].old_vol_param = param;
                }
            }
            vol::FINE_VOLUME_SLIDE_UP => {
                let mut p = param;
                if self.module.format == ModuleFormat::It {
                    if p != 0 {
                        self.channels[ch].old_vol_param = p;
                    } else {
                        p = self.channels[ch].old_vol_param;
                    }
                }
                let v = self.channels[ch].volume as u16 + p as u16;
                self.channels[ch].volume = v.min(64) as u8;
            }
            vol::FINE_VOLUME_SLIDE_DOWN => {
                let mut p = param;
                if self.module.format == ModuleFormat::It {
                    if p != 0 {
                        self.channels[ch].old_vol_param = p;
                    } else {
                        p = self.channels[ch].old_vol_param;
                    }
                }
                self.channels[ch].volume = self.channels[ch].volume.saturating_sub(p);
            }
            _ => {}
        }
    }

    fn apply_effect_tick0(&mut self, ch: usize, cell: Cell) {
        self.channels[ch].tempo_slide_step = 0;
        let op = cell.effect.op;
        let param = cell.effect.param;
        self.channels[ch].effect = op;
        self.channels[ch].param = param;
        if self.module.format == ModuleFormat::S3m
            && self.module.quirks.s3m_shared_effect_memory
            && param != 0
        {
            let c = &mut self.channels[ch];
            c.vol_slide = param;
            c.porta_up = param;
            c.porta_down = param;
            c.tremor_param = param;
            c.s3m_arpeggio = param;
            c.retrig_param = param;
            c.trm_speed = (param >> 4) & 0x0F;
            c.trm_depth = param & 0x0F;
            c.old_cmd_ex = param;
        }

        match op {
            fx::SET_VOLUME => {
                self.channels[ch].volume = param.min(64);
                self.channels[ch].fast_ramp = true;
            }
            fx::SET_PAN => {
                if !self.module.quirks.mod_ignore_panning {
                    let c = &mut self.channels[ch];
                    c.pan = param;
                    c.fast_ramp = true;
                    c.surround = false;
                    c.restore_pan = None;
                    if self.module.format == ModuleFormat::It {
                        c.pan_swing = 0;
                        c.panbrello_offset = 0;
                    }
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
                if param < 0x20
                    || matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
                    || self.module.quirks.mod_vblank_timing
                {
                    self.speed = param as u16;
                } else if self.module.quirks.mod_pt_mode {
                    // ProTracker applies tempo changes after the first tick;
                    // speed-1 rows pick this up when advancing to the next row.
                    self.channels[ch].deferred_tempo = Some(param as u16);
                } else {
                    self.tempo = param as u16;
                }
            }
            fx::SET_TEMPO => {
                let mut p = param;
                if p != 0 {
                    self.channels[ch].tempo_memory = p;
                } else {
                    p = self.channels[ch].tempo_memory;
                }
                if p >= 0x20 {
                    self.tempo = (p as u16).clamp(32, 255);
                } else if p != 0 {
                    // OpenMPT SetTempo() slides once on each non-first tick.
                    let step = (p & 0x0F) as i16;
                    self.channels[ch].tempo_slide_step =
                        if p & 0xF0 == 0x10 { step } else { -step };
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
            fx::PANBRELLO => {
                let (speed, depth) = (param >> 4, param & 0x0F);
                if speed != 0 {
                    self.channels[ch].panbrello_speed = speed;
                }
                if depth != 0 {
                    self.channels[ch].panbrello_depth = depth;
                }
            }
            fx::TREMOR => {
                let c = &mut self.channels[ch];
                if param != 0 {
                    let mut p = param;
                    if self.module.format == ModuleFormat::It && !self.module.quirks.it_old_effects
                    {
                        if p & 0xF0 != 0 {
                            p -= 0x10;
                        }
                        if p & 0x0F != 0 {
                            p -= 1;
                        }
                    }
                    c.tremor_param = p;
                }
                if self.module.format == ModuleFormat::It {
                    c.tremor_count |= 0x80;
                }
            }
            fx::RETRIG => {
                if param != 0 {
                    self.channels[ch].retrig_param = param;
                }
            }
            fx::GLOBAL_VOLUME => {
                if self.module.format == ModuleFormat::It && param <= 128 {
                    self.song_global_volume = param;
                } else if self.module.format == ModuleFormat::S3m && param <= 64 {
                    self.song_global_volume = (param * 2).min(128);
                }
            }
            fx::GLOBAL_VOL_SLIDE => {
                if self.module.format == ModuleFormat::S3m {
                    let p = if param != 0 {
                        self.channels[0].global_vol_slide = param;
                        param
                    } else {
                        self.channels[0].global_vol_slide
                    };
                    self.channels[ch].param = p;
                    let (hi, lo) = (p >> 4, p & 0x0F);
                    if lo == 0x0F && hi != 0 {
                        self.song_global_volume = self
                            .song_global_volume
                            .saturating_add(hi.saturating_mul(2))
                            .min(128);
                    } else if hi == 0x0F && lo != 0 {
                        self.song_global_volume =
                            self.song_global_volume.saturating_sub(lo.saturating_mul(2));
                    }
                    return;
                }
                let c = &mut self.channels[ch];
                if param != 0 {
                    c.global_vol_slide = param;
                } else {
                    c.param = c.global_vol_slide;
                }
                if self.module.format == ModuleFormat::It {
                    let p = c.param;
                    let (hi, lo) = (p >> 4, p & 0x0F);
                    if lo == 0x0F && hi != 0 {
                        self.song_global_volume =
                            self.song_global_volume.saturating_add(hi).min(128);
                    } else if hi == 0x0F && lo != 0 {
                        self.song_global_volume = self.song_global_volume.saturating_sub(lo);
                    }
                }
            }
            fx::CHANNEL_VOLUME => {
                if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) && param <= 64
                {
                    let c = &mut self.channels[ch];
                    c.channel_volume = param;
                    c.fast_ramp = true;
                }
            }
            fx::CHANNEL_VOL_SLIDE => {
                if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) {
                    let c = &mut self.channels[ch];
                    let p = if param != 0 {
                        c.chn_vol_slide = param;
                        param
                    } else {
                        c.chn_vol_slide
                    };
                    c.param = p;
                    let (hi, lo) = (p >> 4, p & 0x0F);
                    if lo == 0x0F && hi != 0 {
                        c.channel_volume = (c.channel_volume + hi).min(64);
                    } else if hi == 0x0F && lo != 0 {
                        c.channel_volume = c.channel_volume.saturating_sub(lo);
                    }
                }
            }
            fx::SPECIAL => self.apply_special_tick0(ch, param, cell_row_has_note(&cell)),
            _ => {}
        }
    }

    fn apply_special_tick0(&mut self, ch: usize, param: u8, has_note: bool) {
        if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) {
            self.apply_special_s3m(ch, param, has_note);
            return;
        }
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
                    self.channels[ch].fast_ramp = true;
                }
            }
            0xA => {
                let v = self.channels[ch].volume as u16 + x as u16;
                self.channels[ch].volume = v.min(64) as u8;
                if self.is_mod() {
                    self.channels[ch].fast_ramp = true;
                }
            }
            0xB => {
                self.channels[ch].volume = self.channels[ch].volume.saturating_sub(x);
                if self.is_mod() {
                    self.channels[ch].fast_ramp = true;
                }
            }
            0xC => {
                if x == 0 {
                    self.channels[ch].volume = 0;
                    self.channels[ch].fast_ramp = true;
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

    fn apply_special_s3m(&mut self, ch: usize, param: u8, has_note: bool) {
        let sub = param >> 4;
        let x = param & 0x0F;
        let is_s3m = matches!(self.module.format, ModuleFormat::S3m);
        match sub {
            0x1 => {
                // S1x: glissando control.
            }
            0x2 => {
                // S2x: set finetune.
            }
            0x3 => {
                // S3x: set vibrato waveform. IT ignores types above 3.
                let is_it = matches!(self.module.format, ModuleFormat::It);
                self.channels[ch].xm_vib_type = if is_it {
                    if x < 4 {
                        x
                    } else {
                        0
                    }
                } else {
                    x & 0x03
                };
            }
            0x4 => {
                // S4x: set tremolo waveform. IT ignores types above 3.
                let is_it = matches!(self.module.format, ModuleFormat::It);
                self.channels[ch].xm_trem_type = if is_it {
                    if x < 4 {
                        x
                    } else {
                        0
                    }
                } else {
                    x & 0x03
                };
            }
            0x5 => {
                // S5x: set panbrello waveform and reset its position (IT).
                if matches!(self.module.format, ModuleFormat::It) {
                    let c = &mut self.channels[ch];
                    c.panbrello_type = if x < 4 { x } else { 0 };
                    c.panbrello_pos = 0;
                }
            }
            0x6 => {
                // S6x: add x extra ticks to each speed cycle. Only the real
                // tick 0 adds the delay; pattern-delay repeats must not add it again.
                if self.tick == 0 && (is_s3m || matches!(self.module.format, ModuleFormat::It)) {
                    self.frame_delay = self.frame_delay.saturating_add(x as u16);
                }
            }
            0x7 => {
                // S7x: envelope / instrument control.
                if matches!(self.module.format, ModuleFormat::It) {
                    if x <= 2 {
                        for bg in self.background.iter_mut() {
                            if bg.master_ch != ch {
                                continue;
                            }
                            match x {
                                0 => {
                                    bg.it_notefade = true;
                                    bg.it_fadeout_vol = 0;
                                    bg.it_fadeout_gain = 0;
                                    bg.voice.active = false;
                                }
                                1 => {
                                    let ex_ins = if bg.instrument != 0 {
                                        self.module.instruments.get(bg.instrument as usize - 1)
                                    } else {
                                        None
                                    };
                                    Self::apply_it_keyoff(bg, ex_ins);
                                }
                                2 => bg.it_notefade = true,
                                _ => {}
                            }
                        }
                    }
                    match x {
                        3 => self.channels[ch].it_nna = NewNoteAction::Cut,
                        4 => self.channels[ch].it_nna = NewNoteAction::Continue,
                        5 => self.channels[ch].it_nna = NewNoteAction::NoteOff,
                        6 => self.channels[ch].it_nna = NewNoteAction::NoteFade,
                        7 => self.channels[ch].it_vol_env_disabled = true,
                        8 => self.channels[ch].it_vol_env_disabled = false,
                        _ => {}
                    }
                    return;
                }
                if x == 0 || x == 1 || x == 2 {
                    let ramp = self.config.ramp_frames;
                    self.channels[ch].xm_keyoff = true;
                    self.channels[ch].xm_notefade = true;
                    if x == 0 {
                        self.channels[ch].xm_volume = 0;
                    } else if x == 2 {
                        self.channels[ch].voice.release(ramp);
                    }
                }
            }
            0x8 => {
                let pan = ((x as u16 * 256 + 8) / 15).min(255) as u8;
                let is_it = matches!(self.module.format, ModuleFormat::It);
                let c = &mut self.channels[ch];
                c.pan = pan;
                c.xm_pan = pan as i32;
                c.fast_ramp = true;
                c.xm_fast_ramp = true;
                c.surround = false;
                c.restore_pan = None;
                if is_it {
                    c.pan_swing = 0;
                    c.panbrello_offset = 0;
                }
            }
            0x9 => match x {
                0x0 => self.channels[ch].surround = false,
                0x1 => {
                    let c = &mut self.channels[ch];
                    c.surround = true;
                    c.pan = 128;
                    c.xm_pan = 128;
                    c.fast_ramp = true;
                    c.xm_fast_ramp = true;
                }
                0xE => self.channels[ch].voice.reverse = false,
                0xF => {
                    let c = &mut self.channels[ch];
                    if c.voice.pos == 0.0
                        && c.voice.len > 0
                        && (has_note || c.voice.loop_mode.is_none())
                    {
                        c.voice.pos = c.voice.len as f64 - 1e-7;
                    }
                    c.voice.reverse = true;
                }
                _ => {}
            },
            0xA => {
                // SAx: high sample offset memory.
                self.channels[ch].hi_offset = x;
            }
            0xB => {
                // SBx: pattern loop. ST3 shares one loop memory across channels.
                let is_it = self.module.format == ModuleFormat::It;
                let modplug_old = self.module.quirks.it_modplug_old;
                let target = if is_s3m { 0 } else { ch };
                if x == 0 {
                    self.channels[target].loop_start = self.row;
                } else {
                    let count = self.channels[target].loop_count;
                    if count != 0 {
                        let next = count - 1;
                        self.channels[target].loop_count = next;
                        if next == 0 {
                            if is_s3m || (is_it && !modplug_old) {
                                self.channels[target].loop_start = self.row + 1;
                            }
                        } else {
                            self.pending_loop = Some(self.channels[target].loop_start);
                        }
                    } else {
                        if is_it && modplug_old {
                            let busy = self
                                .channels
                                .iter()
                                .enumerate()
                                .any(|(i, c)| i != target && c.loop_count != 0);
                            if busy {
                                return;
                            }
                        }
                        self.channels[target].loop_count = x;
                        self.pending_loop = Some(self.channels[target].loop_start);
                    }
                    if self.pending_loop.is_some() && is_it && !modplug_old {
                        // IT: SBx takes priority over Bxx commands to its left.
                        self.pending_jump = None;
                    }
                }
            }
            0xC => {
                let cut = if x == 0 {
                    if is_s3m {
                        return;
                    }
                    1
                } else {
                    x
                };
                if cut == 0 {
                    let ramp = self.config.ramp_frames;
                    self.channels[ch].voice.release(ramp);
                } else {
                    self.channels[ch].cut_tick = Some(cut as u16);
                }
            }
            0xE => {
                // ST3 ignores S60 completely; IT treats S60 as a valid delay
                // that blocks later SEx commands on the same row.
                if is_s3m {
                    if x != 0 && !self.pattern_delay_seen {
                        self.pattern_delay_seen = true;
                        self.pattern_delay = x;
                    }
                } else if !self.pattern_delay_seen {
                    self.pattern_delay_seen = true;
                    self.pattern_delay = x;
                }
            }
            0xF => {
                if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It) {
                    self.channels[ch].active_macro = x;
                }
            }
            _ => {}
        }
    }

    fn tick_effects(&mut self, ch: usize, cyc: u16) {
        self.channels[ch].tremolo_delta = 0;
        if self.is_mod() {
            self.tick_effects_mod(ch, cyc, cyc > 0);
            return;
        }
        // IT bases the first-tick state on the note-delay tick: with EDx the
        // first tick moves to tick x, and ticks before x behave as non-first.
        let period = self.speed.saturating_add(self.frame_delay).max(1);
        let it_delay = if self.module.format == ModuleFormat::It
            && self.channels[ch].effect == fx::SPECIAL
            && (self.channels[ch].param >> 4) == 0x0D
        {
            let low = self.channels[ch].param & 0x0F;
            if low == 0 {
                1
            } else {
                low
            }
        } else {
            0
        };
        let first_tick = if it_delay > 0 && (it_delay as u16) < period {
            cyc == it_delay as u16
        } else {
            cyc == 0
        };
        if self.module.format == ModuleFormat::It
            && it_delay > 0
            && (it_delay as u16) < period
            && cyc == it_delay as u16
        {
            let (op, param) = {
                let c = &self.channels[ch];
                (c.vol_col_op, c.vol_col_param)
            };
            self.apply_volume_command(ch, VolumeCommand { op, param });
        }
        let moving = !first_tick;

        if moving
            && matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
            && self.channels[ch].effect == fx::SET_TEMPO
        {
            let step = self.channels[ch].tempo_slide_step;
            if step != 0 {
                self.tempo = (self.tempo as i32 + step as i32).clamp(32, 255) as u16;
            }
        }

        if moving {
            let op = self.channels[ch].effect;
            if self.module.format == ModuleFormat::It {
                if op == fx::GLOBAL_VOL_SLIDE {
                    let p = self.channels[ch].param;
                    let (hi, lo) = (p >> 4, p & 0x0F);
                    let fine = (lo == 0x0F && hi != 0) || (hi == 0x0F && lo != 0);
                    if !fine {
                        if hi != 0 {
                            if lo == 0 {
                                self.song_global_volume =
                                    self.song_global_volume.saturating_add(hi).min(128);
                            }
                        } else {
                            self.song_global_volume = self.song_global_volume.saturating_sub(lo);
                        }
                    }
                }
            } else if self.module.format == ModuleFormat::S3m && op == fx::GLOBAL_VOL_SLIDE {
                let p = self.channels[ch].param;
                let (hi, lo) = (p >> 4, p & 0x0F);
                if !((lo == 0x0F && hi != 0) || (hi == 0x0F && lo != 0)) {
                    if hi != 0 {
                        self.song_global_volume = self
                            .song_global_volume
                            .saturating_add(hi.saturating_mul(2))
                            .min(128);
                    } else {
                        self.song_global_volume =
                            self.song_global_volume.saturating_sub(lo.saturating_mul(2));
                    }
                }
            }
            if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
                && op == fx::CHANNEL_VOL_SLIDE
            {
                let c = &mut self.channels[ch];
                let p = c.chn_vol_slide;
                let (hi, lo) = (p >> 4, p & 0x0F);
                if !((lo == 0x0F && hi != 0) || (hi == 0x0F && lo != 0)) {
                    if lo != 0 {
                        let is_it = self.module.format == ModuleFormat::It;
                        if !is_it || hi == 0 {
                            c.channel_volume = c.channel_volume.saturating_sub(lo);
                        }
                    } else {
                        c.channel_volume = (c.channel_volume + hi).min(64);
                    }
                }
            }
        }
        let mut extra = 0.0f64;
        let it_hertz = self.it_hertz();
        let old_it_effects = self.module.quirks.it_old_effects;
        let rng = &mut self.rng;
        self.channels[ch].it_vib_amount = 0;
        self.channels[ch].it_vib_amount2 = 0;
        {
            let channel = &mut self.channels[ch];
            let op = channel.effect;
            let param = channel.param;
            let is_it = self.module.format == ModuleFormat::It;
            let vol_col_active = !is_it || cyc >= it_delay as u16;

            if moving && vol_col_active {
                match channel.vol_col_op {
                    vol::VOLUME_SLIDE_UP => {
                        let mut p = channel.vol_col_param;
                        if is_it {
                            if p != 0 {
                                channel.old_vol_param = p;
                            } else {
                                p = channel.old_vol_param;
                            }
                        }
                        let v = channel.volume as u16 + p as u16;
                        channel.volume = v.min(64) as u8;
                    }
                    vol::VOLUME_SLIDE_DOWN => {
                        let mut p = channel.vol_col_param;
                        if is_it {
                            if p != 0 {
                                channel.old_vol_param = p;
                            } else {
                                p = channel.old_vol_param;
                            }
                        }
                        channel.volume = channel.volume.saturating_sub(p);
                    }
                    0xC0 | 0xD0 if self.module.format == ModuleFormat::It => {
                        let up = channel.vol_col_op == 0xD0;
                        let p = if channel.vol_col_param != 0 {
                            let p = channel.vol_col_param << 2;
                            channel.porta_up = p;
                            channel.porta_down = p;
                            p
                        } else if up {
                            channel.porta_up
                        } else {
                            channel.porta_down
                        };
                        if p != 0 && channel.s3m_period > 0.0 {
                            // Volume-column portamento is always a regular slide,
                            // even when the shared memory holds a fine-slide value.
                            let amount = (p as i32) * 4;
                            if it_hertz {
                                let mut f = channel.s3m_period as u32;
                                let signed = if up { amount } else { -amount };
                                let faded =
                                    it_freq_slide(&mut f, signed, self.module.linear_slides, false);
                                channel.s3m_period = f.max(1) as f64;
                                if faded {
                                    if self.module.format == ModuleFormat::It {
                                        channel.it_notefade = true;
                                        channel.it_fadeout_vol = 0;
                                        channel.it_fadeout_gain = 0;
                                        channel.fast_ramp = true;
                                    } else {
                                        channel.volume = 0;
                                    }
                                }
                            } else {
                                let mut period = channel.s3m_period as u32;
                                let signed = if up { amount } else { -amount };
                                it_period_slide(&mut period, signed, self.module.linear_slides);
                                channel.s3m_period = period.max(1) as f64;
                            }
                        }
                    }
                    _ => {}
                }
            }

            let is_s3m_it = matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It);
            let is_it = self.module.format == ModuleFormat::It;
            if is_it && vol_col_active {
                match channel.vol_col_op {
                    vol::VIBRATO_SPEED => {
                        if channel.vol_col_param & 0x0F != 0 {
                            channel.vib_speed = channel.vol_col_param & 0x0F;
                        }
                        channel.vib_active = true;
                    }
                    vol::VIBRATO_DEPTH => {
                        if channel.vol_col_param & 0x0F != 0 {
                            channel.vib_depth = channel.vol_col_param & 0x0F;
                        }
                        channel.vib_active = true;
                    }
                    _ => {}
                }
            }
            let vol_col_active = !is_s3m_it || cyc >= it_delay as u16;
            if is_s3m_it && channel.vol_col_op == vol::TONE_PORTA && vol_col_active {
                const PORTA_SPEED: [u8; 16] = [
                    0, 1, 4, 8, 16, 32, 64, 96, 128, 255, 255, 255, 255, 255, 255, 255,
                ];
                let vp = PORTA_SPEED[(channel.vol_col_param & 0x0F) as usize];
                let shared = is_it && !self.module.quirks.it_compatible_gxx;
                it_tone_porta_call(
                    channel,
                    vp,
                    moving,
                    is_it,
                    it_hertz,
                    self.module.linear_slides,
                    shared,
                );
            }
            if !matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
                && op == fx::SPECIAL
                && (param >> 4) == 0x9
                && moving
            {
                let rate = (param & 0x0F) as u16;
                if rate > 0 && cyc.is_multiple_of(rate) {
                    channel.voice.retrigger();
                }
            }
            match op {
                fx::ARPEGGIO | fx::IT_ARPEGGIO_MEM
                    if !(is_s3m_it && channel.vol_col_op == vol::TONE_PORTA) =>
                {
                    if op == fx::ARPEGGIO && param != 0 {
                        channel.s3m_arpeggio = param;
                    }
                }
                fx::PORTA_UP | fx::PORTA_DOWN => {
                    let up = op == fx::PORTA_UP;
                    let p = if param != 0 {
                        if is_s3m_it {
                            channel.porta_up = param;
                            channel.porta_down = param;
                        }
                        param
                    } else if is_s3m_it {
                        if up {
                            channel.porta_up
                        } else {
                            channel.porta_down
                        }
                    } else if up {
                        channel.porta_up
                    } else {
                        channel.porta_down
                    };
                    if !is_s3m_it {
                        if up {
                            channel.porta_up = p
                        } else {
                            channel.porta_down = p
                        }
                    }
                    let mut amount: i32 = 0;
                    if is_s3m_it && p >= 0xE0 {
                        if first_tick && p & 0x0F != 0 {
                            let low = (p & 0x0F) as i32;
                            amount = if p & 0xF0 == 0xF0 { low * 4 } else { low };
                        }
                    } else if moving {
                        amount = p as i32 * 4;
                    }
                    if amount != 0 {
                        if is_s3m_it && it_hertz && channel.s3m_period > 0.0 {
                            let mut f = channel.s3m_period as u32;
                            let signed = if up { amount } else { -amount };
                            let faded =
                                it_freq_slide(&mut f, signed, self.module.linear_slides, false);
                            channel.s3m_period = f.max(1) as f64;
                            if faded {
                                channel.volume = 0;
                            }
                        } else if is_s3m_it && channel.s3m_period > 0.0 {
                            if is_it {
                                let mut period = channel.s3m_period as u32;
                                let signed = if up { amount } else { -amount };
                                it_period_slide(&mut period, signed, self.module.linear_slides);
                                channel.s3m_period = period.max(1) as f64;
                            } else if up {
                                let next = channel.s3m_period - amount as f64;
                                if next < 1.0 {
                                    channel.s3m_period = 1.0;
                                    channel.s3m_paused = true;
                                    channel.fast_ramp = true;
                                } else {
                                    channel.s3m_period = next;
                                }
                            } else {
                                channel.s3m_period += amount as f64;
                            }
                        } else if up {
                            channel.pitch += amount as f64 / 4.0 * PORTA_UNIT;
                        } else {
                            channel.pitch -= amount as f64 / 4.0 * PORTA_UNIT;
                        }
                    }
                }
                fx::TONE_PORTA | fx::TONE_PORTA_VOL_SLIDE => {
                    if is_s3m_it {
                        let ep = if op == fx::TONE_PORTA { param } else { 0 };
                        let shared = is_it && !self.module.quirks.it_compatible_gxx;
                        it_tone_porta_call(
                            channel,
                            ep,
                            moving,
                            is_it,
                            it_hertz,
                            self.module.linear_slides,
                            shared,
                        );
                    } else if let Some(target) = channel.porta_target {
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
                        if is_it {
                            channel.vib_active = true;
                        }
                    }
                    if self.module.format == ModuleFormat::S3m && channel.s3m_period > 0.0 {
                        let pos = (channel.vib_pos & 63) as usize;
                        let table = MOD_SINUS[pos] as i32;
                        let vdelta = (-(table * channel.vib_depth as i32 * 4)) / 64;
                        if vdelta != 0 {
                            let p = channel.s3m_period;
                            let changed = (p - vdelta as f64).max(1.0);
                            extra += 12.0 * libm::log2(p / changed);
                        }
                        if moving {
                            channel.vib_pos = channel.vib_pos.wrapping_add(channel.vib_speed) & 63;
                        }
                    } else if !is_it && moving {
                        channel.vib_pos = channel.vib_pos.wrapping_add(channel.vib_speed * 4);
                        extra += libm::sin(channel.vib_pos as f64 * core::f64::consts::PI / 32.0)
                            * channel.vib_depth as f64
                            * PORTA_UNIT;
                    }
                }
                fx::TREMOLO if self.module.format == ModuleFormat::S3m => {
                    let pos = (channel.trm_pos & 63) as usize;
                    let table = MOD_SINUS[pos] as i32;
                    channel.tremolo_delta = (table * channel.trm_depth as i32 * 4 / 64) as i16;
                    if moving {
                        channel.trm_pos = channel.trm_pos.wrapping_add(channel.trm_speed);
                    }
                }
                fx::TREMOLO if is_it => {
                    let raw = it_vibrato_delta(channel.xm_trem_type, channel.trm_pos, rng);
                    channel.tremolo_delta = (raw * (channel.trm_depth as i32 * 4) / 32) as i16;
                    if moving || !old_it_effects {
                        channel.trm_pos = channel
                            .trm_pos
                            .wrapping_add(channel.trm_speed.wrapping_mul(4));
                    }
                }
                fx::PANBRELLO if is_it => {
                    let mut pdelta =
                        it_vibrato_delta(channel.panbrello_type, channel.panbrello_pos, rng);
                    if channel.panbrello_type == 3 {
                        if channel.panbrello_pos == 0
                            || channel.panbrello_pos >= channel.panbrello_speed
                        {
                            channel.panbrello_pos = 0;
                            channel.panbrello_random_memory = pdelta as i8;
                        }
                        channel.panbrello_pos = channel.panbrello_pos.wrapping_add(1);
                        pdelta = channel.panbrello_random_memory as i32;
                    } else {
                        channel.panbrello_pos =
                            channel.panbrello_pos.wrapping_add(channel.panbrello_speed);
                    }
                    channel.panbrello_offset = pdelta as i8;
                }
                _ => {}
            }

            let mut double_vib = false;
            if is_it
                && vol_col_active
                && channel.vol_col_op == vol::VIBRATO_DEPTH
                && matches!(op, fx::VIBRATO | fx::VIBRATO_VOL_SLIDE)
            {
                if channel.vol_col_param & 0x0F != 0 {
                    channel.vib_depth = channel.vol_col_param & 0x0F;
                }
                channel.vib_active = true;
                double_vib = true;
            }
            if is_it && channel.vib_active && channel.s3m_period > 0.0 {
                let old = old_it_effects;
                let first = cyc == 0;
                let advance = !first || !old;
                let depth4 = channel.vib_depth as i32 * 4;
                let vdepth = if old { 5 } else { 6 };
                if advance {
                    channel.vib_pos = channel
                        .vib_pos
                        .wrapping_add(channel.vib_speed.wrapping_mul(4));
                }
                let mut vdelta = it_vibrato_delta(channel.xm_vib_type, channel.vib_pos, rng);
                if !old {
                    vdelta = -vdelta;
                }
                vdelta = (-vdelta * depth4) / (1 << vdepth);
                channel.it_vib_amount = vdelta;
                if double_vib {
                    if advance {
                        channel.vib_pos = channel
                            .vib_pos
                            .wrapping_add(channel.vib_speed.wrapping_mul(4));
                    }
                    let mut vdelta2 = it_vibrato_delta(channel.xm_vib_type, channel.vib_pos, rng);
                    if !old {
                        vdelta2 = -vdelta2;
                    }
                    channel.it_vib_amount2 = (-vdelta2 * depth4) / (1 << vdepth);
                }
            }

            if matches!(
                op,
                fx::VOLUME_SLIDE | fx::TONE_PORTA_VOL_SLIDE | fx::VIBRATO_VOL_SLIDE
            ) {
                let p = if param != 0 { param } else { channel.vol_slide };
                channel.vol_slide = p;
                let first = first_tick;
                let fast = self.module.quirks.s3m_fast_volume_slides;
                let low = p & 0x0F;
                let high = p >> 4;
                if low == 0x0F && high != 0 {
                    if first {
                        let amount = if param != 0 {
                            channel.fine_vol = high;
                            high
                        } else {
                            channel.fine_vol
                        };
                        channel.volume = (channel.volume + amount).min(64);
                    }
                } else if high == 0x0F && low != 0 {
                    if first {
                        let amount = if param != 0 {
                            channel.fine_vol = low;
                            low
                        } else {
                            channel.fine_vol
                        };
                        channel.volume = channel.volume.saturating_sub(amount);
                    }
                } else if (low == 0x0F && high == 0) || (high == 0x0F && low == 0) {
                    let amount = 15u8;
                    channel.volume = if low == 0x0F {
                        channel.volume.saturating_sub(amount)
                    } else {
                        (channel.volume + amount).min(64)
                    };
                } else if moving || fast {
                    if low != 0 {
                        if !matches!(self.module.format, ModuleFormat::It) || high == 0 {
                            channel.volume = channel.volume.saturating_sub(low);
                        }
                    } else {
                        channel.volume = (channel.volume + high).min(64);
                    }
                }
            }
        }

        let retrig_muted = self.current_note_is_muted(ch);
        let was_muted = self.channels[ch].muted_note;
        let it_old_period = self.module.format == ModuleFormat::It
            && !self.channels[ch].row_has_note
            && self.channels[ch].s3m_period > 0.0;
        let retrig_restore_period = if was_muted && !retrig_muted && !it_old_period {
            self.restore_retrigger_period(ch)
        } else {
            None
        };
        {
            let channel = &mut self.channels[ch];
            let op = channel.effect;
            if op == fx::TREMOR {
                if self.module.format == ModuleFormat::S3m {
                    let param = channel.tremor_param;
                    let mut ontime = param >> 4;
                    let mut n = ontime + (param & 0x0F);
                    n = n.wrapping_add(2);
                    ontime = ontime.wrapping_add(1);
                    let mut tremcount = channel.tremor_count;
                    if tremcount >= n {
                        tremcount = 0;
                    }
                    channel.tremor_off = tremcount >= ontime;
                    channel.tremor_count = tremcount.wrapping_add(1);
                    channel.fast_ramp = true;
                } else if channel.tremor_count & 0x80 != 0 && channel.voice.len != 0 {
                    if channel.tremor_count == 0x80 {
                        channel.tremor_count = (channel.tremor_param >> 4) | 0xC0;
                    } else if channel.tremor_count == 0xC0 {
                        channel.tremor_count = (channel.tremor_param & 0x0F) | 0x80;
                    } else {
                        channel.tremor_count -= 1;
                    }
                    channel.tremor_off = (channel.tremor_count & 0xC0) == 0x80;
                    channel.fast_ramp = true;
                }
            } else {
                channel.tremor_off = false;
            }

            if op == fx::RETRIG {
                let mut do_retrig = false;
                if self.module.format == ModuleFormat::S3m {
                    let speed = (channel.retrig_param & 0x0F).max(1);
                    let count = channel.retrig_count;
                    do_retrig = count != 0 && count.is_multiple_of(speed);
                    channel.retrig_count = count.wrapping_add(1);
                    if channel.s3m_paused {
                        do_retrig = false;
                    }
                } else {
                    let speed = channel.retrig_param & 0x0F;
                    let has_note = channel.row_has_note;
                    if self.tick == 0 && has_note {
                        channel.retrig_count = speed;
                    } else if channel.retrig_count == 0 {
                        channel.retrig_count = speed;
                        do_retrig = true;
                    } else {
                        channel.retrig_count -= 1;
                        if channel.retrig_count == 0 {
                            channel.retrig_count = speed;
                            do_retrig = true;
                        }
                    }
                }
                if do_retrig
                    && (channel.voice.active
                        || (self.module.format == ModuleFormat::S3m && !channel.s3m_paused))
                {
                    let dv = ((channel.retrig_param >> 4) & 0x0F) as usize;
                    if dv != 0 {
                        let t1 = XM_RETRIG_TABLE1[dv] as i32;
                        let mut vol = channel.volume as i32 * 4;
                        if t1 != 0 {
                            vol = vol * t1 / 16;
                        } else {
                            vol += XM_RETRIG_TABLE2[dv] as i32 * 4;
                        }
                        vol = vol.clamp(0, 256);
                        channel.volume = (vol / 4).min(64) as u8;
                        channel.fast_ramp = true;
                    }
                    channel.new_instrument = 0;
                    if retrig_muted && !it_old_period {
                        Self::mark_note_muted(channel, false, false);
                    } else {
                        channel.muted_note = false;
                        if let Some(period) = retrig_restore_period {
                            channel.s3m_period = period;
                        }
                        channel.voice.retrigger();
                    }
                }
            }
        }

        if self.module.format == ModuleFormat::It {
            self.process_it_envelopes(ch);
            let keyoff = self.channels[ch].it_keyoff;
            self.channels[ch].it_old_keyoff = keyoff;
        }
        self.update_pitch(ch, extra, cyc);
        self.sync_voice(ch);
        if self.module.format == ModuleFormat::S3m {
            self.update_opl(ch);
        }
    }

    fn update_opl(&mut self, ch: usize) {
        if self.skip_muted_channel(ch) {
            return;
        }
        let Some(opl) = self.opl.as_mut() else {
            return;
        };
        let c = &self.channels[ch];
        if c.muted {
            return;
        }
        let Some(sample) = c.sample else {
            return;
        };
        let Some(sample_data) = self.module.samples.get(sample) else {
            return;
        };
        if sample_data.adlib.is_none() || !c.voice.active || c.s3m_period <= 0.0 {
            return;
        }
        if !c.adlib_keyoff {
            let milli_hertz = muldivr64(c.last_freq_fixed, 261_625, 8363 << 4);
            opl.frequency(ch, milli_hertz, false, false);
        }
        let volume = muldivr64(
            c.volume as u32 * 256 * c.channel_volume as u32 * sample_data.global_volume as u32,
            63,
            1 << 26,
        );
        opl.volume(ch, volume.min(255) as u8);
        opl.pan(ch, c.pan as i32);
    }

    fn process_it_envelopes(&mut self, ch: usize) {
        let instrument_mode = self.instrument_mode();
        let inst = self.channels[ch].instrument;
        let ins = if instrument_mode && inst != 0 {
            self.module.instruments.get(inst as usize - 1).cloned()
        } else {
            None
        };
        Self::advance_it_envelopes(&mut self.channels[ch], ins.as_ref(), instrument_mode);

        let rate = self.config.sample_rate as u32;
        let behaviour = !self.module.quirks.it_modplug_old;
        let extended = self.module.quirks.it_extended_filter_range;

        // HandleNoteChangeFilter
        if self.channels[ch].it_trigger_note {
            let c = &mut self.channels[ch];
            if c.it_cutoff < 127 || behaviour {
                it_setup_filter(c, rate, 256, true, true, behaviour, extended);
            }
        }

        // ProcessMacroOnChannel
        let op = self.channels[ch].effect;
        let param = self.channels[ch].param;
        let is_midi = op == 0x5A && self.tick == 0;
        let is_smooth = op == 0x5C;
        if is_midi || is_smooth {
            let macro_bytes = if param < 0x80 {
                let active = self.channels[ch].active_macro as usize;
                self.module
                    .midi_sfx
                    .get(active)
                    .cloned()
                    .unwrap_or_default()
            } else {
                self.module
                    .midi_zxx
                    .get((param & 0x7F) as usize)
                    .cloned()
                    .unwrap_or_default()
            };
            let ticks_left = (self.row_ticks as u32)
                .saturating_sub(self.tick as u32)
                .max(1);
            let ctx = {
                let c = &self.channels[ch];
                let inst_mode = self.instrument_mode();
                let raw = (c.volume as i32 * 4).clamp(0, 256);
                let mut calc = raw << 6;
                if inst_mode {
                    calc = calc * c.it_env_vol as i32 / 256;
                    calc = calc * c.it_fadeout_gain / 65_536;
                } else if c.it_notefade {
                    calc = 0;
                }
                if c.s3m_paused {
                    calc = 0;
                }
                let real_pan = if c.it_env_pan >= 0 {
                    c.it_env_pan
                } else {
                    effective_pan(c, true)
                };
                ItMacroCtx {
                    channel: ch,
                    num_channels: self.channels.len(),
                    last_note: c.it_last_note,
                    last_zxx: c.it_last_zxx_param,
                    smooth: is_smooth,
                    ticks_left,
                    volume: raw,
                    calc_volume: calc,
                    channel_volume: c.channel_volume as i32,
                    ins_vol: c.it_ins_vol as i32,
                    global_volume: self.song_global_volume as i32 * 2,
                    pan: effective_pan(c, true),
                    real_pan,
                    old_offset: c.offset_memory,
                }
            };
            let expanded = expand_it_macro_ctx(&macro_bytes, param, &ctx);
            if let Some(v) = expanded.last_zxx {
                self.channels[ch].it_last_zxx_param = v;
            }
            let out = expanded.bytes;
            let mut pos = 0usize;
            while pos < out.len() {
                if out[pos] == 0xF0 && pos + 3 < out.len() {
                    let ext = out[pos + 1];
                    if ext == 0xF0 {
                        let code = out[pos + 2];
                        let value = out[pos + 3];
                        pos += 4;
                        let c = &mut self.channels[ch];
                        match code {
                            0x00 if value < 0x80 => {
                                c.it_cutoff =
                                    smooth_param(c.it_cutoff as f32, value, is_smooth, ticks_left);
                            }
                            0x01 if value < 0x80 => {
                                c.it_resonance = smooth_param(
                                    c.it_resonance as f32,
                                    value,
                                    is_smooth,
                                    ticks_left,
                                );
                            }
                            0x02 if value < 0x20 => c.it_filter_hp = (value >> 4) == 1,
                            _ => continue,
                        }
                        let reset = !c.it_filter_enabled;
                        let trigger = c.it_trigger_note;
                        it_setup_filter(c, rate, 256, reset, trigger, behaviour, extended);
                        continue;
                    } else if ext == 0xF1 {
                        pos += 4;
                        continue;
                    }
                }
                if matches!(out[pos], 0xFA | 0xFC | 0xFF) {
                    for c in self.channels.iter_mut() {
                        c.it_cutoff = 127;
                        c.it_resonance = 0;
                    }
                    pos += 1;
                    continue;
                }
                if out[pos] == 0xF0 {
                    pos += 1;
                    while pos < out.len() && out[pos] != 0xF7 {
                        pos += 1;
                    }
                    pos += 1;
                    continue;
                }
                pos += 1;
            }
        }

        // ProcessPitchFilterEnvelope
        if let Some(ins) = ins.as_ref() {
            if ins.pitch_envelope.enabled && ins.pitch_envelope.is_filter {
                let c = &mut self.channels[ch];
                if c.voice.active && c.voice.len > 0 {
                    let env_mod = c.it_filter_env_mod;
                    let reset = !c.it_filter_enabled;
                    let trig = c.it_trigger_note;
                    it_setup_filter(c, rate, env_mod, reset, trig, behaviour, extended);
                }
            }
        }
        self.channels[ch].it_trigger_note = false;
    }

    fn advance_it_envelopes(
        channel: &mut Channel,
        ins: Option<&Instrument>,
        instrument_mode: bool,
    ) {
        let Some(ins) = ins else {
            if instrument_mode {
                channel.it_env_vol = 256;
                channel.it_env_pan = -1;
                channel.it_pitch_env_val = 0;
                channel.it_filter_env_mod = 256;
                channel.it_fadeout_gain = 65_536;
            }
            return;
        };
        let old_keyoff = channel.it_old_keyoff;
        channel.it_env_vol = 256;
        channel.it_env_pan = -1;
        channel.it_pitch_env_val = 0;
        channel.it_filter_env_mod = 256;
        let step = |env: &crate::module::Envelope, pos: &mut i32| -> (Option<i32>, bool) {
            if !env.enabled || env.nodes.is_empty() {
                return (None, false);
            }
            let mut position = *pos;
            let mut end_reached = false;
            let nodes = &env.nodes;
            let get_tick =
                |idx: u8| -> Option<i32> { nodes.get(idx as usize).map(|n| n.tick as i32) };
            let (start, end) = if !old_keyoff {
                if let Some((ss, se)) = env.sustain_range {
                    let Some(s) = get_tick(ss) else {
                        return (None, false);
                    };
                    let Some(e) = get_tick(se) else {
                        return (None, false);
                    };
                    (s, e + 1)
                } else if let Some((ls, le)) = env.loop_range {
                    let Some(s) = get_tick(ls) else {
                        return (None, false);
                    };
                    let Some(e) = get_tick(le) else {
                        return (None, false);
                    };
                    (s, e + 1)
                } else {
                    let t = nodes.last().map_or(0, |n| n.tick as i32);
                    if position > t {
                        end_reached = true;
                    }
                    (t, t)
                }
            } else if let Some((ls, le)) = env.loop_range {
                let Some(s) = get_tick(ls) else {
                    return (None, false);
                };
                let Some(e) = get_tick(le) else {
                    return (None, false);
                };
                (s, e + 1)
            } else {
                let t = nodes.last().map_or(0, |n| n.tick as i32);
                if position > t {
                    end_reached = true;
                }
                (t, t)
            };
            if position >= end {
                position = start;
            }
            *pos = position + 1;
            (Some(position), end_reached)
        };
        let (vol_pos, vol_end) = if channel.it_vol_env_disabled {
            // IT S77 pauses the envelope counter without disabling its output:
            // the last processed position keeps being evaluated until S78.
            if channel.it_env_pos[0] > 0
                && ins.volume_envelope.enabled
                && !ins.volume_envelope.nodes.is_empty()
            {
                (Some(channel.it_env_pos[0] - 1), false)
            } else {
                (None, false)
            }
        } else {
            step(&ins.volume_envelope, &mut channel.it_env_pos[0])
        };
        if let Some(envpos) = vol_pos {
            let v = env_value(&ins.volume_envelope, envpos, 256).clamp(0, 256);
            channel.it_env_vol = v as u16;
        }
        if vol_end {
            channel.it_notefade = true;
            if ins
                .volume_envelope
                .nodes
                .last()
                .is_some_and(|n| n.value == 0)
            {
                channel.it_fadeout_vol = 0;
            }
        }
        let (pan_pos, _) = step(&ins.panning_envelope, &mut channel.it_env_pos[1]);
        if let Some(envpos) = pan_pos {
            let e = env_value(&ins.panning_envelope, envpos, 64) - 32;
            let mut pan = effective_pan(channel, true);
            if pan >= 128 {
                pan += e * (256 - pan) / 32;
            } else {
                pan += e * pan / 32;
            }
            channel.it_env_pan = pan.clamp(0, 256);
        }
        let (pitch_pos, _) = step(&ins.pitch_envelope, &mut channel.it_env_pos[2]);
        if let Some(envpos) = pitch_pos {
            let value = env_value(&ins.pitch_envelope, envpos, 512) - 256;
            if ins.pitch_envelope.is_filter {
                channel.it_filter_env_mod = value.clamp(-256, 256);
            } else {
                channel.it_pitch_env_val = value;
            }
        }
        if channel.it_notefade {
            if ins.fadeout != 0 {
                channel.it_fadeout_vol = (channel.it_fadeout_vol - ins.fadeout as i32 * 2).max(0);
                channel.it_fadeout_gain = channel.it_fadeout_vol;
            } else if channel.it_fadeout_vol == 0 {
                channel.it_fadeout_gain = 0;
            } else {
                channel.it_fadeout_gain = 65_536;
            }
            if channel.it_fadeout_vol == 0 {
                channel.voice.active = false;
            }
        } else {
            channel.it_fadeout_gain = 65_536;
        }
    }

    fn tick_effects_mod(&mut self, ch: usize, cyc: u16, moving: bool) {
        let op = self.channels[ch].effect;
        let param = self.channels[ch].param;
        let skip_vol_slide = param == 0;
        let retrig_muted = self.current_note_is_muted(ch);
        let was_muted = self.channels[ch].muted_note;
        let retrig_restore_period = if was_muted && !retrig_muted {
            self.restore_retrigger_period(ch)
        } else {
            None
        };

        {
            let channel = &mut self.channels[ch];

            if moving {
                match op {
                    fx::VOLUME_SLIDE | fx::TONE_PORTA_VOL_SLIDE | fx::VIBRATO_VOL_SLIDE
                        if skip_vol_slide => {}
                    fx::VOLUME_SLIDE | fx::TONE_PORTA_VOL_SLIDE | fx::VIBRATO_VOL_SLIDE => {
                        let p = if param != 0 { param } else { channel.vol_slide };
                        if p & 0xF0 != 0 {
                            let v = channel.volume as u16 + (p >> 4) as u16;
                            channel.volume = v.min(64) as u8;
                        } else if p & 0x0F != 0 {
                            channel.volume = channel.volume.saturating_sub(p & 0x0F);
                        }
                        channel.fast_ramp = true;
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
                    // libopenmpt's NoteChange on retrigger restarts the current
                    // sample, cancels any pending instrument swap and applies
                    // the current mute status.
                    channel.new_instrument = 0;
                    if retrig_muted {
                        Self::mark_note_muted(channel, true, false);
                    } else {
                        channel.muted_note = false;
                        if let Some(period) = retrig_restore_period {
                            channel.mod_period = period;
                        }
                        channel.voice.retrigger();
                        channel.fast_ramp = true;
                    }
                }
            }

            // Tremolo (per-tick temporary volume offset). ProTracker skips
            // tick 0; other MOD modes apply it without advancing.
            channel.tremolo_delta = 0;
            if matches!(op, fx::TREMOLO) {
                let first_tick = cyc == 0;
                let pt_mode = self.module.quirks.mod_pt_mode;
                if !(first_tick && pt_mode) && channel.trm_depth > 0 {
                    let pos = (channel.trm_pos & 63) as usize;
                    let table = MOD_SINUS[pos] as i32;
                    let depth4 = channel.trm_depth as i32 * 4;
                    let delta = (table * depth4) / 32;
                    channel.tremolo_delta = delta as i16;
                }
                if !first_tick {
                    channel.trm_pos = channel.trm_pos.wrapping_add(channel.trm_speed) & 63;
                }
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
            let base_note = pt_note_from_period(period, channel.mod_finetune) as i32;
            let mut note = base_note + step as i32;
            let pt_mode = self.module.quirks.mod_pt_mode;
            if pt_mode {
                // ProTracker's arpeggio wrap-around.
                if note == 84 {
                    period = f64::INFINITY;
                    note = -1;
                } else if note > 84 {
                    note -= 37;
                }
            }
            if note >= 0 && note != channel.note as i32 {
                period = pt_period_from_note(note.clamp(0, 119) as u8, channel.mod_finetune);
            }
        }

        // Amiga limits apply to both the working period and the channel's
        // base period. OpenMPT only enables the per-finetune Amiga range for
        // ProTracker-mode modules; other MODs use the general 14..3424 range.
        let (low, high) = if self.module.quirks.mod_pt_mode {
            pt_period_limits(channel.mod_finetune)
        } else {
            (14.0 * 4.0, 3424.0 * 4.0)
        };
        channel.mod_period = channel.mod_period.clamp(low, high);
        if period.is_finite() {
            period = period.clamp(low, high);
        }

        // Vibrato (does not modify the base period). ProTracker skips it
        // completely on tick 0; other MOD modes apply it but do not advance.
        if matches!(op, fx::VIBRATO | fx::VIBRATO_VOL_SLIDE) {
            let first_tick = cyc == 0;
            let pt_mode = self.module.quirks.mod_pt_mode;
            if !(first_tick && pt_mode) && channel.vib_depth > 0 {
                let pos = (channel.vib_pos & 63) as usize;
                let table = MOD_SINUS[pos] as i32;
                let depth4 = channel.vib_depth as i32 * 4;
                let vdelta = (-table * depth4) / 64;
                if period.is_finite() {
                    period -= vdelta as f64;
                }
            }
            if !first_tick {
                channel.vib_pos = channel.vib_pos.wrapping_add(channel.vib_speed) & 63;
            }
        }

        if channel.voice.active && period > 0.0 {
            channel.voice.step = pt_step(period, rate);
        }
    }

    fn update_pitch(&mut self, ch: usize, extra: f64, cyc: u16) {
        let rate = self.config.sample_rate;
        let it_hertz = self.it_hertz();
        let sample_index = self.channels[ch].sample;
        let auto_vib = if self.module.format == ModuleFormat::It {
            sample_index
                .and_then(|i| self.module.samples.get(i))
                .map(|s| s.auto_vibrato)
                .unwrap_or_default()
        } else {
            crate::module::AutoVibrato::default()
        };
        let channel = &mut self.channels[ch];
        if !channel.voice.active {
            return;
        }
        if matches!(self.module.format, ModuleFormat::S3m | ModuleFormat::It)
            && channel.s3m_period > 0.0
        {
            let c5 = (channel.voice.c5_speed as u32).max(1);
            let mut nperiod_frac = 0i32;
            let freq_fixed = if it_hertz {
                let mut freq = channel.s3m_period as u32;
                let arp = if channel.effect == fx::ARPEGGIO && channel.param != 0 {
                    channel.param
                } else if channel.effect == fx::IT_ARPEGGIO_MEM {
                    channel.s3m_arpeggio
                } else {
                    0
                };
                if arp != 0 {
                    let ratio = match cyc % 3 {
                        1 => IT_LINEAR_UP[((arp >> 4) as usize) * 16],
                        2 => IT_LINEAR_UP[((arp & 0x0F) as usize) * 16],
                        _ => 65536,
                    };
                    freq = muldivr64(freq, ratio, 65536);
                }
                let pval = channel.it_pitch_env_val.clamp(-256, 256);
                if pval != 0 {
                    let l = pval.unsigned_abs().min(255) as usize;
                    let ratio = if pval < 0 {
                        IT_LINEAR_DOWN[l]
                    } else {
                        IT_LINEAR_UP[l]
                    };
                    freq = muldiv_unsigned(freq, ratio, 65536);
                }
                if channel.it_vib_amount != 0 {
                    it_freq_slide(
                        &mut freq,
                        channel.it_vib_amount,
                        self.module.linear_slides,
                        false,
                    );
                }
                if channel.it_vib_amount2 != 0 {
                    it_freq_slide(
                        &mut freq,
                        channel.it_vib_amount2,
                        self.module.linear_slides,
                        false,
                    );
                }
                if auto_vib.depth != 0 && auto_vib.rate != 0 {
                    nperiod_frac = it_apply_auto_vibrato(
                        &mut freq,
                        &mut channel.auto_vib_pos,
                        &mut channel.auto_vib_depth,
                        auto_vib,
                        true,
                        &mut self.rng,
                    );
                }
                ((((freq as u64) << 8) + (nperiod_frac as u8 as u64)) >> 4) as u32
            } else {
                let mut period = (channel.s3m_period as u32).max(1);
                if self.module.format == ModuleFormat::S3m {
                    if self.module.quirks.s3m_upper_period_limit && channel.s3m_period >= 32767.0 {
                        channel.s3m_period = 32767.0;
                        period = 32767;
                    }
                    let arp = if channel.effect == fx::ARPEGGIO && channel.param != 0 {
                        channel.param
                    } else if channel.effect == fx::IT_ARPEGGIO_MEM {
                        channel.s3m_arpeggio
                    } else {
                        0
                    };
                    if arp != 0 {
                        let step = match cyc % 3 {
                            1 => arp >> 4,
                            2 => arp & 0x0F,
                            _ => 0,
                        };
                        let note = (channel.note as i32 + step as i32).clamp(0, 119) as u8;
                        channel.s3m_arp_last_note = note as i16;
                        period = s3m_period_from_note(note, c5, self.module.linear_slides).max(1);
                    }
                    if self.module.quirks.s3m_amiga_limits {
                        channel.s3m_period = channel.s3m_period.clamp(452.0, 3424.0);
                        period = period.clamp(452, 3424);
                    }
                    if period <= 64 {
                        period = 64;
                    }
                }
                if self.module.format == ModuleFormat::It {
                    let arp = if channel.effect == fx::ARPEGGIO && channel.param != 0 {
                        channel.param
                    } else if channel.effect == fx::IT_ARPEGGIO_MEM {
                        channel.s3m_arpeggio
                    } else {
                        0
                    };
                    if arp != 0 {
                        let ratio = match cyc % 3 {
                            1 => IT_LINEAR_UP[((arp >> 4) as usize) * 16],
                            2 => IT_LINEAR_UP[((arp & 0x0F) as usize) * 16],
                            _ => 65536,
                        };
                        period = muldivr64(period, 65536, ratio).max(1);
                    }
                    let pval = channel.it_pitch_env_val.clamp(-256, 256);
                    if pval != 0 {
                        let l = pval.unsigned_abs().min(255) as usize;
                        if pval < 0 {
                            period = muldiv_unsigned(period, IT_LINEAR_UP[l], 65536).max(1);
                        } else {
                            period = muldiv_unsigned(period, IT_LINEAR_DOWN[l], 65536).max(1);
                        }
                    }
                    if channel.it_vib_amount != 0 {
                        it_period_slide(
                            &mut period,
                            channel.it_vib_amount,
                            self.module.linear_slides,
                        );
                    }
                    if channel.it_vib_amount2 != 0 {
                        it_period_slide(
                            &mut period,
                            channel.it_vib_amount2,
                            self.module.linear_slides,
                        );
                    }
                    if auto_vib.depth != 0 && auto_vib.rate != 0 {
                        nperiod_frac = it_apply_auto_vibrato(
                            &mut period,
                            &mut channel.auto_vib_pos,
                            &mut channel.auto_vib_depth,
                            auto_vib,
                            false,
                            &mut self.rng,
                        );
                    }
                }
                let denom = (period << 8) + nperiod_frac as u8 as u32;
                if self.module.linear_slides {
                    muldiv_unsigned(c5, 1712u32 << 12, denom)
                } else {
                    muldiv_unsigned(8363, 1712u32 << 12, denom)
                }
            };
            channel.last_freq_fixed = freq_fixed;
            let ratio = ((freq_fixed as u64) << 32) / ((rate as u64) << 4);
            let mut step = ratio as f64 / 4_294_967_296.0;
            if extra != 0.0 {
                step *= libm::exp2(extra / 12.0);
            }
            channel.voice.step = step;
            return;
        }
        let freq = channel.voice.c5_speed * libm::exp2((channel.pitch + extra) / 12.0);
        if channel.it_stopped {
            channel.voice.step = 0.0;
        } else {
            channel.voice.step = freq / rate;
        }
    }

    fn sync_voice(&mut self, ch: usize) {
        let ramp = self.config.ramp_frames;
        let master = self.master;
        let tick_frames = (self.tick_frames() as u32).max(1);
        let it_inst_mode = self.module.format == ModuleFormat::It && self.instrument_mode();
        let is_it = self.module.format == ModuleFormat::It;
        let is_s3m = self.module.format == ModuleFormat::S3m;
        Self::sync_channel(
            &mut self.channels[ch],
            master,
            tick_frames,
            ramp,
            it_inst_mode,
            is_it,
            is_s3m,
        );
    }

    fn sync_channel(
        channel: &mut Channel,
        master: f32,
        tick_frames: u32,
        ramp: u32,
        it_inst_mode: bool,
        is_it: bool,
        is_s3m: bool,
    ) {
        let fast = channel.fast_ramp;
        channel.fast_ramp = false;
        if !channel.voice.active {
            channel.voice.left.reset(0.0);
            channel.voice.right.reset(0.0);
            return;
        }
        if channel.voice.released {
            return;
        }
        let volume_internal = if channel.tremor_off {
            0
        } else {
            let mut raw = channel.volume as i32 * 4 + channel.tremolo_delta as i32;
            if is_it || is_s3m {
                raw = raw * channel.channel_volume as i32 / 64;
            }
            if is_it {
                if it_inst_mode {
                    raw = raw * channel.it_fadeout_gain / 65_536;
                } else if channel.it_notefade {
                    raw = 0;
                }
            }
            raw * channel.it_env_vol as i32 / 256
        };
        let volume = volume_internal.clamp(0, 256) as f32 / 256.0 * channel.voice.gain * master;
        let mut pan_value = if channel.it_env_pan >= 0 {
            channel.it_env_pan
        } else {
            effective_pan(channel, is_it)
        };
        if is_it && channel.surround {
            pan_value = 128;
        }
        let (new_left, new_right) = pan_gains(volume, pan_value as f32);
        apply_voice_gains(
            &mut channel.voice,
            new_left,
            new_right,
            fast,
            ramp,
            tick_frames,
        );
    }

    fn update_background_voices(&mut self) {
        if self.module.format == ModuleFormat::Xm {
            let rate = self.config.sample_rate;
            let ramp = self.config.ramp_frames;
            let tick_frames = (self.tick_frames() as u32).max(1);
            let base_ramp = if self.module.quirks.xm_ft2_ramping {
                ((rate * 0.005) as u32).max(1)
            } else {
                ramp
            };
            for bg in self.background.iter_mut() {
                if !bg.voice.active {
                    continue;
                }
                apply_voice_gains(&mut bg.voice, 0.0, 0.0, false, base_ramp, tick_frames);
                if bg.voice.left.units() == 0 && bg.voice.right.units() == 0 {
                    bg.voice.active = false;
                }
            }
            return;
        }
        if self.module.format != ModuleFormat::It || !self.instrument_mode() {
            return;
        }
        let rate = self.config.sample_rate;
        let linear = self.module.linear_slides;
        let it_hertz = self.it_hertz();
        let ramp = self.config.ramp_frames;
        let master = self.master;
        let tick_frames = (self.tick_frames() as u32).max(1);
        let module = &self.module;
        let filter_behaviour = !module.quirks.it_modplug_old;
        let extended_filter = module.quirks.it_extended_filter_range;
        for bg in self.background.iter_mut() {
            if !bg.voice.active {
                continue;
            }
            let ins = if bg.instrument != 0 {
                module.instruments.get(bg.instrument as usize - 1)
            } else {
                None
            };
            Self::advance_it_envelopes(bg, ins, true);
            if let Some(ins) = ins {
                if ins.pitch_envelope.enabled
                    && ins.pitch_envelope.is_filter
                    && bg.voice.active
                    && bg.voice.len > 0
                {
                    let env_mod = bg.it_filter_env_mod;
                    let reset = !bg.it_filter_enabled;
                    let trigger = bg.it_trigger_note;
                    it_setup_filter(
                        bg,
                        rate as u32,
                        env_mod,
                        reset,
                        trigger,
                        filter_behaviour,
                        extended_filter,
                    );
                }
            }
            bg.it_trigger_note = false;
            bg.it_old_keyoff = bg.it_keyoff;
            if bg.s3m_period > 0.0 {
                let c5 = (bg.voice.c5_speed as u32).max(1);
                let freq_fixed = if it_hertz {
                    let mut freq = bg.s3m_period as u32;
                    let pval = bg.it_pitch_env_val.clamp(-256, 256);
                    if pval != 0 {
                        let l = pval.unsigned_abs().min(255) as usize;
                        let ratio = if pval < 0 {
                            IT_LINEAR_DOWN[l]
                        } else {
                            IT_LINEAR_UP[l]
                        };
                        freq = muldivr64(freq, ratio, 65536);
                    }
                    freq << 4
                } else {
                    let mut period = (bg.s3m_period as u32).max(1);
                    let pval = bg.it_pitch_env_val.clamp(-256, 256);
                    if pval != 0 {
                        let l = pval.unsigned_abs().min(255) as usize;
                        if pval < 0 {
                            period = muldivr64(period, IT_LINEAR_UP[l], 65536).max(1);
                        } else {
                            period = muldivr64(period, IT_LINEAR_DOWN[l], 65536).max(1);
                        }
                    }
                    if linear {
                        muldiv_unsigned(c5, 1712u32 << 12, period << 8)
                    } else {
                        muldiv_unsigned(8363, 1712u32 << 12, period << 8)
                    }
                };
                let ratio = ((freq_fixed as u64) << 32) / ((rate as u64) << 4);
                bg.voice.step = if bg.it_stopped {
                    0.0
                } else {
                    ratio as f64 / 4_294_967_296.0
                };
            }
            Self::sync_channel(bg, master, tick_frames, ramp, true, true, false);
            if bg.it_notefade && bg.it_fadeout_gain == 0 && bg.it_fadeout_vol == 0 {
                bg.voice.active = false;
            }
        }
    }

    // -- mixing -------------------------------------------------------------

    fn mix_frame(&mut self, chunk_start: bool) -> (f32, f32) {
        let mode = self.config.interpolation;
        let swap_on_loop = self.module.quirks.pt_swap_on_loop;
        let mut left = 0.0f32;
        let mut right = 0.0f32;

        let Self {
            channels,
            background,
            bank,
            table,
            opl,
            ..
        } = self;

        for channel in channels.iter_mut().chain(background.iter_mut()) {
            let voice = &mut channel.voice;
            let mut mix_tail = true;
            if voice.offset_delay {
                if !chunk_start {
                    mix_tail = false;
                } else {
                    voice.offset_delay = false;
                }
            }
            if mix_tail && (voice.offset_left != 0 || voice.offset_right != 0) {
                voice.offset_left = decay_mix_offset(voice.offset_left);
                voice.offset_right = decay_mix_offset(voice.offset_right);
                left += voice.offset_left as f32 * (1.0 / 134_217_728.0);
                right += voice.offset_right as f32 * (1.0 / 134_217_728.0);
            }
            if !voice.active {
                continue;
            }
            if channel.s3m_paused || channel.muted {
                continue;
            }
            let Some(meta) = bank.get(voice.sample) else {
                continue;
            };
            let zero_end = voice.one_shot_loop_end.is_some() && voice.loop_end == voice.len;
            let src = Reader {
                data: &meta.left,
                start: voice.loop_start,
                end: voice.loop_end,
                mode: voice.loop_mode,
                zero_end,
                wrapped_loop: voice.wrapped_loop,
                pingpong_diff: voice.pingpong_diff,
            };
            let raw_left = interpolate(mode, table, &src, voice.pos);
            let raw_right = if meta.stereo {
                let src = Reader {
                    data: &meta.right,
                    start: voice.loop_start,
                    end: voice.loop_end,
                    mode: voice.loop_mode,
                    zero_end,
                    wrapped_loop: voice.wrapped_loop,
                    pingpong_diff: voice.pingpong_diff,
                };
                interpolate(mode, table, &src, voice.pos)
            } else {
                raw_left
            };
            let (sample_left, sample_right) = if channel.it_filter_enabled {
                let a0 = channel.it_filter_a0;
                let b0 = channel.it_filter_b0;
                let b1 = channel.it_filter_b1;
                let hp = channel.it_filter_hp;
                let left = filter_sample(&mut channel.it_filter_y, 0, a0, b0, b1, hp, raw_left);
                let right = if meta.stereo {
                    filter_sample(&mut channel.it_filter_y, 1, a0, b0, b1, hp, raw_right)
                } else {
                    left
                };
                (left, right)
            } else if channel.xm_filter_enabled {
                let a0 = channel.xm_filter_a0;
                let b0 = channel.xm_filter_b0;
                let b1 = channel.xm_filter_b1;
                let left = filter_sample(&mut channel.xm_filter_y, 0, a0, b0, b1, false, raw_left);
                let right = if meta.stereo {
                    filter_sample(&mut channel.xm_filter_y, 1, a0, b0, b1, false, raw_right)
                } else {
                    left
                };
                (left, right)
            } else {
                (raw_left, raw_right)
            };
            let gain_left = voice.left.tick();
            let gain_right = voice.right.tick();

            let contrib_left = sample_left * gain_left;
            let contrib_right = sample_right * gain_right;
            let contrib_right = if channel.surround {
                -contrib_right
            } else {
                contrib_right
            };
            left += contrib_left;
            right += contrib_right;
            voice.last_left = contrib_left;
            voice.last_right = contrib_right;
            let event = voice.advance();
            let deferred_tail = swap_on_loop
                && matches!(event, VoiceEvent::LoopEnd | VoiceEvent::SampleEnd)
                && maybe_swap_sample(channel, bank);
            let voice = &mut channel.voice;
            if !voice.active {
                voice.offset_left = libm::roundf(contrib_left * 134_217_728.0) as i64;
                voice.offset_right = libm::roundf(contrib_right * 134_217_728.0) as i64;
                voice.offset_delay = deferred_tail;
            }
        }

        if let Some(opl) = opl.as_mut() {
            let (opl_left, opl_right) = opl.sample();
            let factor = 4626.0f32 * (1.0 / 134_217_728.0);
            left += opl_left as f32 * factor;
            right += opl_right as f32 * factor;
        }
        let global_gain = if self.module.format == ModuleFormat::It {
            self.song_global_volume as f32 / self.initial_global_volume.max(1) as f32
        } else {
            1.0
        };
        let separation = self.separation;
        if separation < 1.0 {
            let mid = (left + right) * 0.5;
            left = mid + (left - mid) * separation;
            right = mid + (right - mid) * separation;
        }
        (left * global_gain, right * global_gain)
    }
}

fn cell_row_has_note(cell: &Cell) -> bool {
    matches!(cell.note, Note::Pitch(_))
}

/// ProTracker instrument-without-note sample swap, carried out when the
/// playing sample hits its loop end or sample end. Returns true when the
/// channel swapped to an empty sample and its anti-click tail must wait for
/// the next mixer chunk.
fn maybe_swap_sample(channel: &mut Channel, bank: &[SampleFrames]) -> bool {
    if channel.new_instrument == 0 {
        return false;
    }
    let new_idx = channel.new_instrument as usize - 1;
    if channel.sample == Some(new_idx) {
        // libopenmpt keeps a pending instrument number when the sample
        // does not actually change.
        return false;
    }
    let Some(meta) = bank.get(new_idx) else {
        channel.new_instrument = 0;
        return false;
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
    voice.offset_delay = false;
    // SamplePosition::SetInt in libopenmpt keeps the fractional position.
    voice.pos = meta.loop_start as f64 + (voice.pos - libm::floor(voice.pos));
    voice.active =
        !meta.left.is_empty() && meta.loop_mode.is_some() && voice.pos < voice.len as f64;
    !voice.active && meta.left.is_empty()
}

/// One frame of OpenMPT's integer anti-click tail decay.
fn decay_mix_offset(offset: i64) -> i64 {
    let step = if offset > 0 {
        (offset + 255) >> 8
    } else {
        offset >> 8
    };
    offset - step
}

/// Applies the shared libopenmpt gain-ramp policy to a voice.
fn apply_voice_gains(
    voice: &mut Voice,
    new_left: f32,
    new_right: f32,
    fast: bool,
    base_ramp: u32,
    tick_frames: u32,
) {
    let old_left = voice.left.units();
    let old_right = voice.right.units();
    let new_left_units = gain_units(new_left);
    let new_right_units = gain_units(new_right);
    let changed = old_left != new_left_units || old_right != new_right_units;
    // libopenmpt's extra-smooth ramping stretches any volume or pan change
    // across the tick when the channel is audible before and after the
    // change, unless the effect requests a fast ramp. The ramp is capped at
    // 2048 frames (VOLUMERAMPPRECISION - 1).
    let smooth = changed
        && !fast
        && (old_left != 0 || old_right != 0)
        && (new_left_units != 0 || new_right_units != 0);
    let frames = if smooth {
        tick_frames.clamp(base_ramp.min(2048), 2048).max(1)
    } else if changed {
        base_ramp
    } else {
        0
    };
    voice.left.set(new_left, frames);
    voice.right.set(new_right, frames);
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::module::{
        EffectCommand, Envelope, EnvelopeNode, Instrument, LoopMode, NewNoteAction, Pattern,
        Sample, SampleData, SampleLoop,
    };
    use alloc::vec;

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
    fn it_macro_expands_hex_codes_and_z_parameter() {
        assert_eq!(
            expand_it_macro(b"F0F000z", 0x40),
            vec![0xF0, 0xF0, 0x00, 0x40]
        );
        assert_eq!(
            expand_it_macro(b"F0F001F7", 0x40),
            vec![0xF0, 0xF0, 0x01, 0xF7]
        );
    }

    #[test]
    fn it_smooth_macro_steps_to_target_over_row_ticks() {
        assert_eq!(smooth_param(0.0, 64, false, 6), 64);
        assert_eq!(smooth_param(0.0, 64, true, 1), 64);
        let mut current = 0.0f32;
        let mut values = Vec::new();
        for ticks_left in (2..=6).rev() {
            let next = smooth_param(current, 64, true, ticks_left);
            values.push(next);
            current = next as f32;
        }
        values.push(smooth_param(current, 64, true, 1));
        assert_eq!(values, vec![11, 22, 33, 43, 54, 64]);
    }

    #[test]
    fn it_filter_follows_cutoff() {
        let mut channel = Channel::new(&ChannelSetting::default());
        channel.it_cutoff = 32;
        it_setup_filter(&mut channel, 48_000, 256, true, true, true, false);
        assert!(channel.it_filter_enabled);
        let low_a0 = channel.it_filter_a0;
        let mut low_y = [[0i64; 2]; 2];
        let mut low_energy = 0.0f32;
        for i in 0..128 {
            let input = if i % 2 == 0 { 0.5 } else { -0.5 };
            let out = filter_sample(
                &mut low_y,
                0,
                channel.it_filter_a0,
                channel.it_filter_b0,
                channel.it_filter_b1,
                false,
                input,
            );
            low_energy += out * out;
        }
        channel.it_cutoff = 110;
        it_setup_filter(&mut channel, 48_000, 256, true, true, true, false);
        assert!(channel.it_filter_a0 > low_a0);
        let mut high_y = [[0i64; 2]; 2];
        let mut high_energy = 0.0f32;
        for i in 0..128 {
            let input = if i % 2 == 0 { 0.5 } else { -0.5 };
            let out = filter_sample(
                &mut high_y,
                0,
                channel.it_filter_a0,
                channel.it_filter_b0,
                channel.it_filter_b1,
                false,
                input,
            );
            high_energy += out * out;
        }
        assert!(low_energy * 4.0 < high_energy);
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

    #[test]
    fn nna_background_voice_clears_stale_channel_state() {
        let mut module = test_module(1, &[]);
        module.format = ModuleFormat::It;
        module.instruments = vec![Instrument {
            nna: NewNoteAction::Continue,
            note_sample_map: [(0, 1); 120],
            ..Default::default()
        }];
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        {
            let channel = &mut player.channels[0];
            channel.instrument = 1;
            channel.it_nna = NewNoteAction::Continue;
            channel.note = 60;
            channel.voice.active = true;
            channel.effect = fx::TREMOLO;
            channel.param = 0x35;
            channel.vol_col_op = 0x21;
            channel.vol_col_param = 1;
            channel.row_has_note = true;
            channel.new_instrument = 1;
            channel.it_vib_amount = 12;
            channel.fast_ramp = true;
            channel.tremor_off = true;
            channel.tremor_count = 3;
            channel.tremolo_delta = 17;
            channel.xm_tremolo_delta = -9;
            channel.it_trigger_note = true;
            channel.porta_target = Some(1.0);
            channel.s3m_target = Some(2.0);
        }
        player.check_nna_it(0, 0, 60);
        assert_eq!(player.background.len(), 1);
        let bg = &player.background[0];
        assert!(bg.voice.active);
        assert_eq!(bg.master_ch, 0);
        assert_eq!(bg.instrument, 1);
        assert_eq!(bg.note, 60);
        assert_eq!(bg.effect, 0);
        assert_eq!(bg.param, 0);
        assert_eq!(bg.vol_col_op, 0);
        assert_eq!(bg.vol_col_param, 0);
        assert!(!bg.row_has_note);
        assert_eq!(bg.new_instrument, 0);
        assert_eq!(bg.it_vib_amount, 0);
        assert!(!bg.fast_ramp);
        assert!(!bg.tremor_off);
        assert_eq!(bg.tremor_count, 0);
        assert_eq!(bg.tremolo_delta, 0);
        assert_eq!(bg.xm_tremolo_delta, 0);
        assert!(!bg.it_trigger_note);
        assert!(bg.porta_target.is_none());
        assert!(bg.s3m_target.is_none());
    }

    #[test]
    fn nna_background_voice_updates_filter_envelope() {
        let mut module = test_module(1, &[]);
        module.format = ModuleFormat::It;
        module.instruments = vec![Instrument {
            pitch_envelope: Envelope {
                enabled: true,
                is_filter: true,
                nodes: vec![
                    EnvelopeNode { tick: 0, value: 0 },
                    EnvelopeNode { tick: 1, value: 32 },
                ],
                ..Default::default()
            },
            ..Default::default()
        }];
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let mut bg = Channel::new(&ChannelSetting::default());
        bg.master_ch = 0;
        bg.instrument = 1;
        bg.note = 60;
        bg.it_cutoff = 64;
        bg.it_trigger_note = true;
        bg.voice.active = true;
        bg.voice.len = 256;
        bg.voice.c5_speed = 8363.0;
        player.background.push(bg);

        player.update_background_voices();
        let first_mod = player.background[0].it_filter_env_mod;
        let first_a0 = player.background[0].it_filter_a0;
        assert!(player.background[0].it_filter_enabled);
        assert!(!player.background[0].it_trigger_note);

        player.update_background_voices();
        assert_ne!(player.background[0].it_filter_env_mod, first_mod);
        assert_ne!(player.background[0].it_filter_a0, first_a0);
    }

    #[test]
    fn nna_background_voice_stops_at_zero_fadeout() {
        let mut module = test_module(1, &[]);
        module.format = ModuleFormat::It;
        module.instruments = vec![Instrument::default()];
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let mut bg = Channel::new(&ChannelSetting::default());
        bg.master_ch = 0;
        bg.instrument = 1;
        bg.it_notefade = true;
        bg.it_fadeout_vol = 0;
        bg.it_fadeout_gain = 0;
        bg.voice.active = true;
        bg.voice.len = 256;
        bg.voice.c5_speed = 8363.0;
        player.background.push(bg);

        player.update_background_voices();
        assert!(!player.background[0].voice.active);
    }

    #[test]
    fn it_filter_mode_sets_high_pass_flag() {
        let mut channel = Channel::new(&ChannelSetting::default());
        apply_it_filter_mode(&mut channel, InstrumentFilterMode::HighPass);
        assert!(channel.it_filter_hp);
        apply_it_filter_mode(&mut channel, InstrumentFilterMode::LowPass);
        assert!(!channel.it_filter_hp);
        apply_it_filter_mode(&mut channel, InstrumentFilterMode::HighPass);
        apply_it_filter_mode(&mut channel, InstrumentFilterMode::Unchanged);
        assert!(channel.it_filter_hp);
    }

    #[test]
    fn it_tempo_slide_steps_on_non_first_ticks() {
        let mut module = test_module(1, &[(0, effect_cell(fx::SET_TEMPO, 1))]);
        module.format = ModuleFormat::It;
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let _ = render_frames(&mut player, 960);
        assert_eq!(player.tempo, 125);
        let _ = render_frames(&mut player, 2);
        assert_eq!(player.tempo, 124);
    }

    #[test]
    fn it_sample_auto_vibrato_sweeps_in() {
        let vib = crate::module::AutoVibrato {
            waveform: 0,
            sweep: 109,
            depth: 5,
            rate: 13,
        };
        let mut pos = 0u32;
        let mut depth = 0i32;
        let mut period = 11827u32;
        let mut rng = 0x6D2B_79F5u32;
        for _ in 0..4 {
            let frac =
                it_apply_auto_vibrato(&mut period, &mut pos, &mut depth, vib, true, &mut rng);
            assert_eq!(period, 11827);
            assert_eq!(frac, 0);
        }
        let fifth = it_apply_auto_vibrato(&mut period, &mut pos, &mut depth, vib, true, &mut rng);
        assert!(period > 11827);
        assert!(fifth > 0);
        assert_eq!(pos, 65);
        assert_eq!(depth, 545);
    }

    /// Like `test_module`, but with a long forward loop so playback lasts
    /// across several rows and retriggers.
    fn looped_test_module(rows: u16, cells: &[(u16, Cell)]) -> Module {
        let sine: Vec<i8> = (0..4096)
            .map(|i| (libm::sin(i as f64 * core::f64::consts::TAU / 32.0) * 100.0) as i8)
            .collect();
        let mut module = test_module(rows, cells);
        module.samples[0].data = SampleData::Mono8(sine);
        module.samples[0].loop_info = Some(SampleLoop {
            start: 0,
            end: 4096,
            mode: LoopMode::Forward,
        });
        module
    }

    /// Adds instruments that map every note to sample slot `1..=count`.
    fn add_instruments(module: &mut Module, count: u16) {
        module.instruments = (1..=count)
            .map(|sample| {
                let mut ins = Instrument::default();
                for (i, slot) in ins.note_sample_map.iter_mut().enumerate() {
                    *slot = (i as u8, sample);
                }
                ins
            })
            .collect();
    }

    #[test]
    fn sample_mute_silences_triggered_notes() {
        assert_mute_roundtrip(test_module(2, &[(0, note_cell(60)), (1, note_cell(60))]));
    }

    #[test]
    fn instrument_mute_silences_triggered_notes() {
        let mut module = test_module(2, &[(0, note_cell(60)), (1, note_cell(60))]);
        module.format = ModuleFormat::It;
        add_instruments(&mut module, 1);
        assert_mute_roundtrip(module);
    }

    #[test]
    fn xm_instrument_and_sample_mute_silence_triggered_notes() {
        for use_instruments in [true, false] {
            let mut module = test_module(2, &[(0, note_cell(60)), (1, note_cell(60))]);
            module.format = ModuleFormat::Xm;
            if use_instruments {
                add_instruments(&mut module, 1);
            }
            assert_mute_roundtrip(module);
        }
    }

    fn assert_mute_roundtrip(module: Module) {
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        assert_eq!(player.get_instrument_mute_status(0), Some(false));
        assert!(!player.set_instrument_mute_status(99, true));
        assert_eq!(player.get_instrument_mute_status(99), None);
        assert!(player.set_instrument_mute_status(0, true));
        assert_eq!(player.get_instrument_mute_status(0), Some(true));

        let muted = render_frames(&mut player, 960 * 6);
        assert!(muted.iter().all(|s| *s == 0.0));

        assert!(player.set_instrument_mute_status(0, false));
        let unmuted = render_frames(&mut player, 960 * 6 + 128);
        assert!(unmuted.iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn muting_does_not_cut_a_note_that_is_already_playing() {
        let module = test_module(1, &[(0, note_cell(60))]);
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let before = render_frames(&mut player, 200);
        assert!(before.iter().any(|s| s.abs() > 0.1));
        assert!(player.set_instrument_mute_status(0, true));
        let after = render_frames(&mut player, 200);
        assert!(after.iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn mute_only_silences_the_selected_index() {
        let cells = [
            (0, note_cell(60)),
            (
                1,
                Cell {
                    instrument: 2,
                    ..note_cell(60)
                },
            ),
        ];
        let mut module = looped_test_module(2, &cells);
        module.samples.push(module.samples[0].clone());
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        assert!(player.set_instrument_mute_status(0, true));
        let muted = render_frames(&mut player, 960 * 6);
        assert!(muted.iter().all(|s| *s == 0.0));
        let audible = render_frames(&mut player, 960 * 6 + 128);
        assert!(audible.iter().any(|s| s.abs() > 0.1));

        let mut module = looped_test_module(2, &cells);
        module.format = ModuleFormat::It;
        module.samples.push(module.samples[0].clone());
        add_instruments(&mut module, 2);
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        assert!(player.set_instrument_mute_status(0, true));
        let muted = render_frames(&mut player, 960 * 6);
        assert!(muted.iter().all(|s| *s == 0.0));
        let audible = render_frames(&mut player, 960 * 6 + 128);
        assert!(audible.iter().any(|s| s.abs() > 0.1));
    }

    #[test]
    fn mod_retrigger_applies_current_mute_status() {
        let module = looped_test_module(
            2,
            &[(0, note_cell(60)), (1, effect_cell(fx::SPECIAL, 0x92))],
        );
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let row0 = render_frames(&mut player, 960 * 6);
        assert!(row0.iter().any(|s| s.abs() > 0.1));
        assert!(player.set_instrument_mute_status(0, true));
        let row1 = render_frames(&mut player, 960 * 6);
        assert!(row1.iter().all(|s| *s == 0.0));
    }

    #[test]
    fn s3m_retrigger_applies_current_mute_status() {
        let mut module =
            looped_test_module(2, &[(0, note_cell(60)), (1, effect_cell(fx::RETRIG, 0x01))]);
        module.format = ModuleFormat::S3m;
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let row0 = render_frames(&mut player, 960 * 6);
        assert!(row0.iter().any(|s| s.abs() > 0.1));
        assert!(player.set_instrument_mute_status(0, true));
        let row1 = render_frames(&mut player, 960 * 6);
        assert!(row1[960 * 5..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn it_retrigger_applies_current_mute_status() {
        let cell = Cell {
            effect: EffectCommand {
                op: fx::RETRIG,
                param: 0x01,
            },
            ..note_cell(60)
        };
        let mut module = looped_test_module(1, &[(0, cell)]);
        module.format = ModuleFormat::It;
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let tick0 = render_frames(&mut player, 960);
        assert!(tick0.iter().any(|s| s.abs() > 0.1));
        assert!(player.set_instrument_mute_status(0, true));
        let rest = render_frames(&mut player, 960 * 5);
        assert!(rest[960 * 4..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn xm_retrigger_applies_current_mute_status() {
        let mut module = looped_test_module(2, &[(0, note_cell(60)), (1, effect_cell(0x1B, 0x01))]);
        module.format = ModuleFormat::Xm;
        let mut player = Player::new(module, config(InterpolationMode::Linear));
        let row0 = render_frames(&mut player, 960 * 6);
        assert!(row0.iter().any(|s| s.abs() > 0.1));
        assert!(player.set_instrument_mute_status(0, true));
        let row1 = render_frames(&mut player, 960 * 6);
        assert!(row1[960 * 5..].iter().all(|s| *s == 0.0));
    }

    #[test]
    fn it_random_vibrato_and_auto_vibrato_use_the_prng() {
        let mut rng = 0x6D2B_79F5u32;
        let mut values = Vec::new();
        for _ in 0..64 {
            let delta = it_vibrato_delta(3, 0, &mut rng);
            assert!((-64..=63).contains(&delta));
            values.push(delta);
        }
        assert!(values.iter().any(|&value| value != values[0]));
        assert_eq!(it_vibrato_delta(0, 64, &mut rng), IT_SINUS[64] as i32);
        assert_eq!(it_vibrato_delta(1, 0, &mut rng), 64);
        assert_eq!(it_vibrato_delta(2, 0, &mut rng), 64);
        assert_eq!(it_vibrato_delta(2, 128, &mut rng), 0);

        let vib = crate::module::AutoVibrato {
            waveform: 4,
            sweep: 0,
            depth: 5,
            rate: 1,
        };
        let mut pos = 0u32;
        let mut depth = 5 * 256;
        let mut period = 11827u32;
        let mut moved = false;
        for _ in 0..16 {
            let frac =
                it_apply_auto_vibrato(&mut period, &mut pos, &mut depth, vib, true, &mut rng);
            moved |= frac != 0 || period != 11827;
        }
        assert!(moved);
    }
}
