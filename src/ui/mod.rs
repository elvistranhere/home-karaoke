//! Terminal interface built with ratatui.

mod app;
mod draw;

use std::time::Duration;

use anyhow::Result;
use crossterm::event::{self, Event, KeyEventKind};

pub fn run() -> Result<()> {
    let mut app = app::App::new();
    let mut terminal = ratatui::init();
    let result = (|| -> Result<()> {
        while !app.quit {
            app.tick();
            terminal.draw(|f| draw::draw(f, &mut app))?;
            if event::poll(Duration::from_millis(50))? {
                if let Event::Key(key) = event::read()? {
                    if key.kind == KeyEventKind::Press {
                        app.on_key(key);
                    }
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    app.shutdown();
    result
}
