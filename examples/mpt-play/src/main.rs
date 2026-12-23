//! `mpt-play`: a command-line tracker module player built on `mpt`.
//!
//! ```text
//! cd examples/mpt-play
//! cargo run --release -- song.it                 # play on the default device
//! cargo run --release -- --wav song.wav song.it  # write a 16-bit WAV file
//! cargo run --release -- --info song.it          # list the module's contents
//! ```
//!
//! On Linux, cpal needs the ALSA development package (`libasound2-dev` on
//! Debian and Ubuntu, `alsa-lib-devel` on Fedora).
//!
//! Live playback renders inside the audio callback at the device's own sample
//! rate, so no resampling happens after the mixer. Press Ctrl+C to stop.

use std::error::Error;
use std::fs::File;
use std::io::{BufWriter, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use std::sync::Arc;
use std::time::Duration;

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, SampleFormat, SizedSample, StreamConfig};
use mpt::module::{Module, OrderEntry, SampleData};
use mpt::{InterpolationMode, Player, RenderConfig};

const USAGE: &str = "\
usage: mpt-play [options] <module>

Plays a MOD, S3M, XM, IT or MPTM module on the default audio device.

options:
  -i, --info           print the module's contents and exit
  -w, --wav <file>     write a 16-bit stereo WAV file instead of playing
  -I, --interp <mode>  nearest, linear, cubic or sinc (default: sinc)
  -h, --help           show this help";

/// Longest render written by `--wav`, for songs that never end.
const MAX_WAV_SECONDS: u32 = 600;

/// Parsed command line.
struct Options {
    input: PathBuf,
    info: bool,
    wav: Option<PathBuf>,
    interpolation: InterpolationMode,
}

fn main() {
    let options = match parse_args(std::env::args().skip(1)) {
        Ok(options) => options,
        Err(message) => {
            eprintln!("{message}");
            std::process::exit(2);
        }
    };
    if let Err(err) = run(options) {
        eprintln!("mpt-play: {err}");
        std::process::exit(1);
    }
}

fn parse_args(mut args: impl Iterator<Item = String>) -> Result<Options, String> {
    let mut input = None;
    let mut info = false;
    let mut wav = None;
    let mut interpolation = InterpolationMode::WindowedSinc8;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "-h" | "--help" => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            "-i" | "--info" => info = true,
            "-w" | "--wav" => {
                wav = Some(PathBuf::from(args.next().ok_or("--wav needs a file name")?));
            }
            "-I" | "--interp" => {
                interpolation = match args.next().as_deref() {
                    Some("nearest") => InterpolationMode::Nearest,
                    Some("linear") => InterpolationMode::Linear,
                    Some("cubic") => InterpolationMode::Cubic,
                    Some("sinc") => InterpolationMode::WindowedSinc8,
                    _ => return Err("--interp takes nearest, linear, cubic or sinc".into()),
                };
            }
            _ if arg.starts_with('-') && arg.len() > 1 => {
                return Err(format!("unknown option {arg}\n\n{USAGE}"));
            }
            _ if input.is_none() => input = Some(PathBuf::from(arg)),
            _ => return Err(format!("only one module can be played\n\n{USAGE}")),
        }
    }
    Ok(Options {
        input: input.ok_or(USAGE)?,
        info,
        wav,
        interpolation,
    })
}

fn run(options: Options) -> Result<(), Box<dyn Error>> {
    let data = std::fs::read(&options.input)
        .map_err(|err| format!("{}: {err}", options.input.display()))?;
    let module =
        mpt::parse_module(&data).map_err(|err| format!("{}: {err}", options.input.display()))?;

    if options.info {
        print_info(&module);
        return Ok(());
    }
    let mut config = RenderConfig::default();
    config.interpolation = options.interpolation;
    match &options.wav {
        Some(output) => write_wav(module, config, output),
        None => play(module, config, &options),
    }
}

/// Prints the module's metadata and sample list.
fn print_info(module: &Module) {
    let orders = module
        .orders
        .iter()
        .filter(|o| matches!(o, OrderEntry::Pattern(_)))
        .count();
    println!("title       {}", module.title.trim());
    println!("format      {:?}", module.format);
    println!("channels    {}", module.channel_settings.len());
    println!(
        "speed/tempo {}/{}",
        module.initial_speed, module.initial_tempo
    );
    println!("orders      {orders}");
    println!("patterns    {}", module.patterns.len());
    println!("instruments {}", module.instruments.len());
    println!("samples     {}", module.samples.len());

    for (i, sample) in module.samples.iter().enumerate() {
        let frames = sample.data.frame_count();
        if frames == 0 && sample.name.trim().is_empty() {
            continue;
        }
        let kind = match &sample.data {
            SampleData::Mono8(_) => "8-bit mono",
            SampleData::Mono16(_) => "16-bit mono",
            SampleData::Stereo8(_) => "8-bit stereo",
            SampleData::Stereo16(_) => "16-bit stereo",
        };
        let looped = if sample.loop_info.is_some() {
            ", looped"
        } else {
            ""
        };
        println!(
            "  {:3} {:<28} {frames:>8} frames  {kind}{looped}",
            i + 1,
            sample.name.trim()
        );
    }
    if !module.message.trim().is_empty() {
        println!("\n{}", module.message.trim_end());
    }
}

/// `" (title)"`, or nothing for an untitled module.
fn title_suffix(module: &Module) -> String {
    match module.title.trim() {
        "" => String::new(),
        title => format!(" ({title})"),
    }
}

// --- WAV output ------------------------------------------------------------

/// Renders the whole song to a 16-bit stereo WAV file.
fn write_wav(module: Module, config: RenderConfig, output: &PathBuf) -> Result<(), Box<dyn Error>> {
    let sample_rate = config.sample_rate as u32;
    let mut player = Player::new(module, config);

    let mut wav = BufWriter::new(File::create(output)?);
    write_wav_header(&mut wav, sample_rate, 0)?;

    let mut buffer = vec![0.0f32; 4096 * 2];
    let mut frames = 0u32;
    while !player.is_finished() && frames < sample_rate * MAX_WAV_SECONDS {
        player.render(&mut buffer);
        for &sample in &buffer {
            let pcm = (sample.clamp(-1.0, 1.0) * i16::MAX as f32) as i16;
            wav.write_all(&pcm.to_le_bytes())?;
        }
        frames += (buffer.len() / 2) as u32;
    }

    // Now that the length is known, fill in the sizes in the header.
    wav.seek(SeekFrom::Start(0))?;
    write_wav_header(&mut wav, sample_rate, frames * 4)?;
    wav.flush()?;

    eprintln!(
        "{:.1} s{} written to {}",
        frames as f64 / sample_rate as f64,
        title_suffix(player.module()),
        output.display()
    );
    Ok(())
}

/// Writes a 44-byte PCM WAV header for interleaved 16-bit stereo.
fn write_wav_header(
    out: &mut impl Write,
    sample_rate: u32,
    data_bytes: u32,
) -> std::io::Result<()> {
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

// --- Live playback ---------------------------------------------------------

/// What the audio callback shares with the main thread.
#[derive(Default)]
struct Status {
    finished: AtomicBool,
    /// Order in the high 16 bits, row in the low 16 bits.
    position: AtomicU32,
}

/// Plays the song on the default output device until it ends.
fn play(module: Module, mut config: RenderConfig, options: &Options) -> Result<(), Box<dyn Error>> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or("no audio output device")?;
    let supported = device.default_output_config()?;
    let format = supported.sample_format();
    let stream_config: StreamConfig = supported.into();

    config.sample_rate = stream_config.sample_rate as f64;
    let title = title_suffix(&module);
    let player = Player::new(module, config);
    let status = Arc::new(Status::default());

    let stream = match format {
        SampleFormat::I16 => build::<i16>(&device, &stream_config, player, status.clone())?,
        SampleFormat::U16 => build::<u16>(&device, &stream_config, player, status.clone())?,
        SampleFormat::I32 => build::<i32>(&device, &stream_config, player, status.clone())?,
        SampleFormat::F32 => build::<f32>(&device, &stream_config, player, status.clone())?,
        SampleFormat::F64 => build::<f64>(&device, &stream_config, player, status.clone())?,
        other => return Err(format!("unsupported sample format {other}").into()),
    };
    stream.play()?;

    println!(
        "Playing {}{title} at {} Hz",
        options.input.display(),
        stream_config.sample_rate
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
