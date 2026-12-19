//! Streams a tracker module as raw 48 kHz stereo `f32` PCM on stdout, so any
//! audio tool can play it without extra Rust dependencies:
//!
//! ```text
//! cargo run --release -p openmodplug --example pipe -- song.xm | aplay -f FLOAT_LE -c 2 -r 48000
//! cargo run --release -p openmodplug --example pipe -- song.xm | pw-play --format f32 --channels 2 --rate 48000 -
//! cargo run --release -p openmodplug --example pipe -- song.xm | ffplay -f f32le -ch_layout stereo -ar 48000 -nodisp -autoexit -
//! ```
//!
//! The current order and row are printed on stderr.

use std::error::Error;
use std::io::{ErrorKind, Write};

use openmodplug::{Player, RenderConfig};

fn main() -> Result<(), Box<dyn Error>> {
    let Some(input) = std::env::args().nth(1) else {
        eprintln!("usage: pipe <module> | <player reading f32le stereo 48 kHz>");
        std::process::exit(2);
    };

    let module = openmodplug_formats::parse_module(&std::fs::read(&input)?)?;
    let mut player = Player::new(module, RenderConfig::default());
    let mut stdout = std::io::stdout().lock();

    // About 21 ms per block keeps the position display responsive.
    let mut buffer = vec![0.0f32; 1024 * 2];
    let mut bytes = Vec::with_capacity(buffer.len() * 4);
    while !player.is_finished() {
        player.render(&mut buffer);
        bytes.clear();
        bytes.extend(buffer.iter().flat_map(|s| s.to_le_bytes()));
        match stdout.write_all(&bytes) {
            // The player on the other end of the pipe was closed.
            Err(err) if err.kind() == ErrorKind::BrokenPipe => break,
            other => other?,
        }
        let position = player.position();
        eprint!("\rorder {:3}  row {:3}", position.order, position.row);
    }
    eprintln!();
    Ok(())
}
