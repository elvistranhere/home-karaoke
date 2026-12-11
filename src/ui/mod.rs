//! Terminal interface built with ratatui.

mod app;
mod draw;
mod songs;
mod spectrum;
mod theme;
mod widgets;

use std::io::stdout;
use std::time::{Duration, Instant};

use anyhow::Result;
use crossterm::event::{self, DisableMouseCapture, EnableMouseCapture, Event, KeyEventKind};
use crossterm::execute;

/// About 30 frames a second: smooth meters and spectrum, light on CPU.
const FRAME: Duration = Duration::from_millis(33);

/// While the interface is up, anything a library prints to stderr (audio
/// drivers do) would scribble over the screen. Send it to a log file and
/// put stderr back afterwards.
static SAVED_STDERR: std::sync::atomic::AtomicI32 = std::sync::atomic::AtomicI32::new(-1);

/// Puts the real stderr back, e.g. so a panic message is seen.
fn restore_stderr() {
    #[cfg(unix)]
    {
        let fd = SAVED_STDERR.swap(-1, std::sync::atomic::Ordering::SeqCst);
        if fd >= 0 {
            // SAFETY: `fd` is the duplicate saved in `StderrToLog::start`.
            unsafe {
                libc::dup2(fd, 2);
                libc::close(fd);
            }
        }
    }
}

struct StderrToLog {
    #[cfg(unix)]
    saved: Option<i32>,
}

impl StderrToLog {
    fn start() -> Self {
        #[cfg(unix)]
        {
            use std::os::fd::IntoRawFd;
            let dir = crate::config::cache_dir();
            let _ = std::fs::create_dir_all(&dir);
            let file = std::fs::File::create(dir.join("home-karaoke.log"));
            let saved = file.ok().and_then(|f| {
                // SAFETY: plain fd duplication; the descriptors stay valid.
                unsafe {
                    let saved = libc::dup(2);
                    let fd = f.into_raw_fd();
                    if saved < 0 || libc::dup2(fd, 2) < 0 {
                        return None;
                    }
                    libc::close(fd);
                    SAVED_STDERR.store(saved, std::sync::atomic::Ordering::SeqCst);
                    Some(saved)
                }
            });
            Self { saved }
        }
        #[cfg(not(unix))]
        Self {}
    }
}

impl Drop for StderrToLog {
    fn drop(&mut self) {
        #[cfg(unix)]
        {
            self.saved = None;
        }
        restore_stderr();
    }
}

pub fn run() -> Result<()> {
    let log = StderrToLog::start();
    let mut app = app::App::new();
    let mut terminal = ratatui::init();
    execute!(stdout(), EnableMouseCapture)?;
    // ratatui's panic hook restores the screen; also leave mouse mode.
    let hook = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let _ = execute!(stdout(), DisableMouseCapture);
        restore_stderr();
        hook(info);
    }));

    let result = (|| -> Result<()> {
        while !app.quit {
            let started = Instant::now();
            app.tick();
            terminal.draw(|f| draw::draw(f, &mut app))?;
            // Handle every waiting event, then sleep out the frame.
            while let Some(wait) = FRAME.checked_sub(started.elapsed()) {
                if !event::poll(wait)? {
                    break;
                }
                match event::read()? {
                    Event::Key(key) if key.kind == KeyEventKind::Press => app.on_key(key),
                    Event::Mouse(m) => app.on_mouse(m),
                    _ => {}
                }
                if app.quit {
                    break;
                }
            }
        }
        Ok(())
    })();
    let _ = execute!(stdout(), DisableMouseCapture);
    ratatui::restore();
    drop(log);
    app.shutdown();
    result
}
