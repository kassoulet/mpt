//! Prints what a tracker module contains, without playing it.
//!
//! ```text
//! cargo run -p openmodplug --example info -- song.s3m
//! ```

use std::error::Error;

use openmodplug::core_types::{OrderEntry, SampleData};

fn main() -> Result<(), Box<dyn Error>> {
    let Some(input) = std::env::args().nth(1) else {
        eprintln!("usage: info <module>");
        std::process::exit(2);
    };
    let module = openmodplug_formats::parse_module(&std::fs::read(&input)?)?;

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
        let kind = match &sample.data {
            SampleData::Mono8(_) => "8-bit mono",
            SampleData::Mono16(_) => "16-bit mono",
            SampleData::Stereo8(_) => "8-bit stereo",
            SampleData::Stereo16(_) => "16-bit stereo",
        };
        if frames == 0 && sample.name.trim().is_empty() {
            continue;
        }
        println!(
            "  {:3} {:<28} {frames:>8} frames  {kind}{}",
            i + 1,
            sample.name.trim(),
            if sample.loop_info.is_some() {
                ", looped"
            } else {
                ""
            }
        );
    }
    if !module.message.trim().is_empty() {
        println!("\n{}", module.message.trim_end());
    }
    Ok(())
}
