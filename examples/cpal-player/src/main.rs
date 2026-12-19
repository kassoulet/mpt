//! Plays a tracker module on the default audio output with cpal.
//!
//! ```text
//! cd examples/cpal-player
//! cargo run --release -- song.it
//! ```
//!
//! On Linux, cpal needs the ALSA development package (`libasound2-dev` on
//! Debian and Ubuntu, `alsa-lib-devel` on Fedora).
//!
//! The player renders inside the audio callback at the device's own sample
//! rate, so no resampling happens after the mixer. Press Ctrl+C to stop.

use std::error::Error;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use openmodplug::{Player, RenderConfig};

/// What the audio callback shares with the main thread.
#[derive(Default)]
struct Status {
    finished: AtomicBool,
    /// Order in the high 16 bits, row in the low 16 bits.
    position: AtomicU32,
}

fn main() -> Result<(), Box<dyn Error>> {
    let Some(input) = std::env::args().nth(1) else {
        eprintln!("usage: cpal-player <module>");
        std::process::exit(2);
    };
    let module = openmodplug_formats::parse_module(&std::fs::read(&input)?)?;
    let title = module.title.trim().to_string();

    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no audio output device")?;
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let config: StreamConfig = supported.into();

    let mut render = RenderConfig::default();
    render.sample_rate = config.sample_rate as f64;
    let player = Player::new(module, render);
    let status = Arc::new(Status::default());

    let stream = match format {
        SampleFormat::I16 => build::<i16>(&device, &config, player, status.clone())?,
        SampleFormat::U16 => build::<u16>(&device, &config, player, status.clone())?,
        SampleFormat::I32 => build::<i32>(&device, &config, player, status.clone())?,
        SampleFormat::F32 => build::<f32>(&device, &config, player, status.clone())?,
        SampleFormat::F64 => build::<f64>(&device, &config, player, status.clone())?,
        other => return Err(format!("unsupported sample format {other}").into()),
    };
    stream.play()?;

    println!(
        "Playing {}{} at {} Hz",
        input,
        if title.is_empty() {
            String::new()
        } else {
            format!(" ({title})")
        },
        config.sample_rate
    );
    while !status.finished.load(Ordering::Relaxed) {
        let position = status.position.load(Ordering::Relaxed);
        eprint!("\rorder {:3}  row {:3}", position >> 16, position & 0xFFFF);
        std::thread::sleep(Duration::from_millis(50));
    }
    // Let the device play out what is already buffered.
    std::thread::sleep(Duration::from_millis(300));
    eprintln!();
    Ok(())
}

/// Builds an output stream that renders `player` in the audio callback and
/// converts its stereo `f32` frames to the device's format and channel count.
fn build<T>(
    device: &cpal::Device,
    config: &StreamConfig,
    mut player: Player,
    status: Arc<Status>,
) -> Result<cpal::Stream, Box<dyn Error>>
where
    T: SizedSample + FromSample<f32>,
{
    let channels = config.channels as usize;
    // Grown once in the callback if the device asks for a larger block.
    let mut stereo: Vec<f32> = Vec::new();
    let stream = device.build_output_stream(
        *config,
        move |output: &mut [T], _| {
            let frames = output.len() / channels;
            stereo.resize(frames * 2, 0.0);
            player.render(&mut stereo);
            for (out, lr) in output.chunks_mut(channels).zip(stereo.chunks(2)) {
                match out {
                    [mono] => *mono = T::from_sample((lr[0] + lr[1]) * 0.5),
                    [left, right, rest @ ..] => {
                        *left = T::from_sample(lr[0]);
                        *right = T::from_sample(lr[1]);
                        for sample in rest {
                            *sample = T::EQUILIBRIUM;
                        }
                    }
                    [] => {}
                }
            }
            let position = player.position();
            status.position.store(
                ((position.order.min(0xFFFF) as u32) << 16) | position.row as u32,
                Ordering::Relaxed,
            );
            if player.is_finished() {
                status.finished.store(true, Ordering::Relaxed);
            }
        },
        |err| eprintln!("\naudio stream error: {err}"),
        None,
    )?;
    Ok(stream)
}
