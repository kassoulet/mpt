//! Tick-accurate sequencer and mixer.
//!
//! The player advances one *tick* at a time. Row events (notes, instrument
//! changes, tick-0 effects) are handled when a row's tick 0 begins; per-tick
//! effects (slides, vibrato, arpeggio, retrigger) run on ticks `1..speed`;
//! `EEx` stretches the row by whole tick multiples. Output frames are driven
//! by a fractional frame accumulator so tempo changes never drift.
//!
//! Playback covers MOD, S3M, XM and IT modules: format-exact period and
//! frequency slides, volume/panning/pitch/filter envelopes, NNA and duplicate
//! checks with background voices, sustain loops, resonant filters, tremolo,
//! IT global volume and global volume slides, IT MIDI filter macros, and
//! format-specific quirks.
//!
//! Not implemented: panbrello, glissando, S3M/IT finetune, full IT MIDI
//! output, Startrekker AM external synthesis, and MPTM-specific features.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod opl;
mod player;
mod voice;

pub use openmodplug_core as core_types;
pub use openmodplug_dsp::{InterpolationMode, SincTable};
pub use player::{Player, Position, RenderConfig};
