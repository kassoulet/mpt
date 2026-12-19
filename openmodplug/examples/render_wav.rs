//! Renders a tracker module to a 16-bit stereo WAV file.
//!
//! ```text
//! cargo run --release -p openmodplug --example render_wav -- song.it song.wav
//! ```
//!
//! Rendering stops when the song ends or loops, or after ten minutes.

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};

use openmodplug::{Player, RenderConfig};

const MAX_SECONDS: u32 = 600;

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let (Some(input), Some(output)) = (args.next(), args.next()) else {
        eprintln!("usage: render_wav <module> <output.wav>");
        std::process::exit(2);
    };

    let module = openmodplug_formats::parse_module(&std::fs::read(&input)?)?;
    let config = RenderConfig::default();
    let sample_rate = config.sample_rate as u32;
    let mut player = Player::new(module, config);

    let mut wav = BufWriter::new(File::create(&output)?);
    write_header(&mut wav, sample_rate, 0)?;

    let mut buffer = vec![0.0f32; 4096 * 2];
    let mut frames = 0u32;
    while !player.is_finished() && frames < sample_rate * MAX_SECONDS {
        player.render(&mut buffer);
        for &sample in &buffer {
            let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            wav.write_all(&pcm.to_le_bytes())?;
        }
        frames += (buffer.len() / 2) as u32;
    }

    // Now that the length is known, fill in the sizes in the header.
    wav.seek(SeekFrom::Start(0))?;
    write_header(&mut wav, sample_rate, frames * 4)?;
    wav.flush()?;

    let title = player.module().title.trim();
    eprintln!(
        "{input}{}: {:.1} s written to {output}",
        if title.is_empty() {
            String::new()
        } else {
            format!(" ({title})")
        },
        frames as f64 / sample_rate as f64
    );
    Ok(())
}

/// Writes a 44-byte PCM WAV header for interleaved 16-bit stereo.
fn write_header(out: &mut impl Write, sample_rate: u32, data_bytes: u32) -> std::io::Result<()> {
    out.write_all(b"RIFF")?;
    out.write_all(&(36 + data_bytes).to_le_bytes())?;
    out.write_all(b"WAVEfmt ")?;
    out.write_all(&16u32.to_le_bytes())?; // fmt chunk size
    out.write_all(&1u16.to_le_bytes())?; // PCM
    out.write_all(&2u16.to_le_bytes())?; // channels
    out.write_all(&sample_rate.to_le_bytes())?;
    out.write_all(&(sample_rate * 4).to_le_bytes())?; // byte rate
    out.write_all(&4u16.to_le_bytes())?; // block align
    out.write_all(&16u16.to_le_bytes())?; // bits per sample
    out.write_all(b"data")?;
    out.write_all(&data_bytes.to_le_bytes())
}
