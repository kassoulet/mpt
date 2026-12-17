use std::fs;

#[test]
fn trace() {
    // Debug aid: `TRACE_MOD=... cargo test -p xtask --test trace -- --nocapture`.
    let Ok(path) = std::env::var("TRACE_MOD") else {
        return;
    };
    let data = fs::read(path).unwrap();
    let module = openmodplug_formats::parse_module(&data).unwrap();
    if let Ok(dump) = std::env::var("TRACE_DUMP") {
        let mut player = openmodplug::Player::new(
            module,
            openmodplug::RenderConfig {
                sample_rate: 48000.0,
                interpolation: openmodplug::InterpolationMode::Linear,
                ramp_frames: 0,
                stereo_separation: Some(128),
            },
        );
        let mut out = Vec::new();
        let mut buf = vec![0.0f32; 4096 * 2];
        while !player.is_finished() {
            player.render(&mut buf);
            out.extend_from_slice(&buf);
        }
        let bytes: Vec<u8> = out.iter().flat_map(|v| v.to_le_bytes()).collect();
        fs::write(dump, bytes).unwrap();
        eprintln!("rendered {} frames", out.len() / 2);
        return;
    }
    eprintln!(
        "title={:?} orders={:?} patterns={} samples={} chans={}",
        module.title,
        module.orders,
        module.patterns.len(),
        module.samples.len(),
        module.channel_settings.len()
    );
    if std::env::var("TRACE_CELLS").is_ok() {
        for (pi, pat) in module.patterns.iter().enumerate() {
            for row in 0..pat.rows {
                for ch in 0..pat.channels {
                    let cell = pat.cell(row, ch).unwrap();
                    if *cell != openmodplug::core_types::Cell::default() {
                        eprintln!(" pat {pi} row {row} ch {ch}: {cell:?}");
                    }
                }
            }
        }
    }
    for (i, s) in module.samples.iter().enumerate() {
        eprintln!(
            " sample {} frames={} vol={} c5={} ft={} loop={:?}",
            i + 1,
            s.data.frame_count(),
            s.default_volume,
            s.c5_speed,
            s.finetune,
            s.loop_info
        );
    }
    if std::env::var("TRACE_ROWS").is_err() {
        return;
    }
    let mut player = openmodplug::Player::new(
        module,
        openmodplug::RenderConfig {
            sample_rate: 48000.0,
            interpolation: openmodplug::InterpolationMode::Linear,
            ramp_frames: 0,
            stereo_separation: Some(128),
        },
    );
    let mut buf = vec![0.0f32; 512];
    let mut frames = 0u64;
    let mut current = (usize::MAX, u16::MAX);
    let mut peak = 0.0f32;
    let from: f64 = std::env::var("TRACE_FROM")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0.0);
    let to: f64 = std::env::var("TRACE_TO")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(f64::MAX);
    while !player.is_finished() && (frames as f64) / 48000.0 <= to {
        let pos = player.position();
        if (pos.order, pos.row) != current {
            if current.0 != usize::MAX && frames as f64 / 48000.0 >= from {
                eprintln!(
                    "{:8.3} order {:2} row {:2} peak {peak:.4}",
                    frames as f64 / 48000.0,
                    current.0,
                    current.1
                );
            }
            current = (pos.order, pos.row);
            peak = 0.0;
        }
        player.render(&mut buf);
        for v in &buf {
            peak = peak.max(v.abs());
        }
        frames += 256;
    }
    eprintln!("finished={}", player.is_finished());
}
