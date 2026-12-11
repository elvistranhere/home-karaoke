//! Home karaoke: a terminal app with a low-latency Rust audio engine.

mod config;
mod engine;
mod ui;

use anyhow::Result;

fn main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--list-devices") {
        return engine::devices::print_list();
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        println!("home-karaoke [--list-devices]");
        return Ok(());
    }
    ui::run()
}
