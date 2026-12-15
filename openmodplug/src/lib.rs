//! Tick-accurate sequencer and mixer.
//!
//! The player advances one *tick* at a time. Row events (notes, instrument
//! changes, tick-0 effects) are handled when a row's tick 0 begins; per-tick
//! effects (slides, vibrato, arpeggio, retrigger) run on ticks `1..speed`;
//! `EEx` stretches the row by whole tick multiples. Output frames are driven
//! by a fractional frame accumulator so tempo changes never drift.
//!
//! Not implemented yet (parsed and stored, but no-ops here): volume/panning/
//! pitch envelopes, NNA and duplicate checks, resonant filters, tremolo,
//! panbrello, global volume slides, tempo slides, IT MIDI macros, sustain
//! loops, and the FT2 `E60` pattern-loop bug quirk. Pitch slide units are
//! semitone-domain approximations until the format-exact period tables land
//! with the parsers.

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]

extern crate alloc;

mod player;
mod voice;

pub use openmodplug_core as core_types;
pub use openmodplug_dsp::{InterpolationMode, SincTable};
pub use player::{Player, Position, RenderConfig};
