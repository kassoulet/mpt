//! Tracker module decoder: parsing and tick-accurate rendering to PCM.
//!
//! - [`formats`] parses MOD, S3M, XM, IT and MPTM files into a [`Module`].
//! - [`module`] holds that data model, which you can also inspect or build
//!   by hand.
//! - [`Player`] renders a [`Module`] to interleaved stereo `f32` frames.
//!
//! The crate is `no_std` (it needs `alloc`) and forbids `unsafe` code.
//!
//! # Playback
//!
//! The player advances one *tick* at a time. Row events (notes, instrument
//! changes, tick-0 effects) are handled when a row's tick 0 begins; per-tick
//! effects (slides, vibrato, arpeggio, retrigger) run on ticks `1..speed`;
//! `EEx` stretches the row by whole tick multiples. Output frames are driven
//! by a fractional frame accumulator so tempo changes never drift.
//!
//! Playback covers MOD, S3M, XM, IT and MPTM modules: format-exact period and
//! frequency slides, volume/panning/pitch/filter envelopes, NNA and duplicate
//! checks with background voices, sustain loops, resonant filters, tremolo,
//! IT vibrato, tremolo and panbrello waveforms, IT global volume and global
//! volume slides, IT MIDI filter macros, S3M AdLib instruments through an OPL3
//! emulator, and format-specific quirks.
//!
//! Not implemented: glissando, S3M/IT finetune, full IT MIDI output (only
//! filter macros are applied), Startrekker AM external synthesis, and MPTM
//! OPL FM instruments.
//!
//! # Example
//!
//! ```no_run
//! use mpt::{Player, RenderConfig};
//!
//! let data = std::fs::read("song.xm")?;
//! let module = mpt::parse_module(&data)?;
//! let mut player = Player::new(module, RenderConfig::default());
//! let mut buffer = vec![0.0f32; 4096 * 2];
//! while !player.is_finished() {
//!     player.render(&mut buffer); // interleaved stereo
//! }
//! # Ok::<(), Box<dyn std::error::Error>>(())
//! ```

#![cfg_attr(not(test), no_std)]
#![forbid(unsafe_code)]
#![warn(missing_docs)]

extern crate alloc;

mod dsp;
pub mod formats;
pub mod module;
mod opl;
mod player;
mod voice;

pub use dsp::InterpolationMode;
pub use formats::{parse_module, FormatError};
pub use module::{Module, ModuleFormat};
pub use player::{Player, Position, RenderConfig};

/// Compiles and runs the README examples as doctests.
#[cfg(doctest)]
#[doc = include_str!("../README.md")]
struct ReadmeDoctests;
