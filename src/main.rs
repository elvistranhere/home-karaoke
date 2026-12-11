//! Home karaoke: a terminal app with a low-latency Rust audio engine.

mod config;
mod dsp;
mod engine;
mod mpv;
mod recorder;
mod ui;
mod youtube;

use anyhow::Result;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list-devices") {
        return engine::devices::print_list();
    }
    if args.iter().any(|a| a == "--check-audio") {
        return check_audio();
    }
    if args.iter().any(|a| a == "-V" || a == "--version") {
        println!("home-karaoke {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!(
            "home-karaoke {}\n\nUsage: home-karaoke [OPTION]\n\n  (no option)      start the karaoke app\n  --list-devices   show audio devices as the app sees them\n  --check-audio    run the saved audio setup for 3 s and print levels\n  --version        print the version",
            env!("CARGO_PKG_VERSION")
        );
        return Ok(());
    }
    ui::run()
}

/// Runs the engine for three seconds with the saved settings and prints
/// what the audio threads report.
fn check_audio() -> Result<()> {
    use std::sync::atomic::Ordering;
    let settings = config::Settings::load();
    let params = std::sync::Arc::new(engine::params::Params::default());
    params.apply(&settings.mix);
    let engine = engine::Engine::start(&settings, params)?;
    println!(
        "running at {} Hz, {} frames ({:.2} ms per buffer)",
        engine.sample_rate,
        engine.buffer_frames,
        engine.buffer_ms()
    );
    let mut last = 0u64;
    for _ in 0..6 {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let st = &engine.status;
        let frames = st.singer_frames.load(Ordering::Relaxed);
        let rate = (frames - last) as f32 * 2.0;
        last = frames;
        println!(
            "singer output {:>6.0} frames/s · mic peak {:.3} · singer peak {:.3} · listener peak {:.3} · mic underruns {} · listener underruns {} · listener queue {:.1} ms · drift {:+.0} ppm",
            rate,
            st.mic_peak.get(),
            st.singer_peak.get(),
            st.listener_peak.get(),
            st.mic_underruns.load(Ordering::Relaxed),
            st.listener_underruns.load(Ordering::Relaxed),
            st.listener_fill_ms.get(),
            st.listener_drift_ppm.get(),
        );
    }
    if let Ok(errs) = engine.errors.lock() {
        for e in errs.iter() {
            println!(
                "stream {}: {}",
                if e.serious { "error" } else { "glitch" },
                e.text
            );
        }
    }
    Ok(())
}
