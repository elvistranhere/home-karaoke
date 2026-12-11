//! The Songs screen: YouTube search, the offline library, the queue, and
//! the mpv video window.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent};

use super::app::{App, Done, InputKind};
use crate::config;
use crate::engine::song;
use crate::mpv::Mpv;
use crate::youtube::{self, Cached, Hit};

#[derive(Debug, Clone)]
pub enum Source {
    Local(PathBuf),
    YouTube(Hit),
    Cached(Cached),
}

#[derive(Debug, Clone)]
pub struct QueueItem {
    pub title: String,
    pub source: Source,
}

impl QueueItem {
    pub fn ready(&self) -> bool {
        !matches!(self.source, Source::YouTube(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListMode {
    Results,
    Library,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    List,
    Queue,
}

/// Everything the Songs screen keeps.
pub struct SongsState {
    pub results: Vec<Hit>,
    pub library: Vec<Cached>,
    pub queue: Vec<QueueItem>,
    pub mode: ListMode,
    pub focus: Focus,
    pub list_sel: usize,
    pub queue_sel: usize,
    pub searching: bool,
    pub downloading: Vec<String>,
    /// Video id to start as soon as its download finishes.
    pub play_when_ready: Option<String>,
    pub mpv: Option<Mpv>,
    pub last_sync: Instant,
    /// A loaded song waiting for its video to be ready, and since when.
    pub waiting_for_video: Option<Instant>,
    /// When to start the picture: the song comes out of the speakers or
    /// headphones a little after the app plays it, so the video waits too.
    pub video_starts_at: Option<Instant>,
}

impl SongsState {
    pub fn new() -> Self {
        let library = youtube::library(&config::cache_dir());
        Self {
            mode: if library.is_empty() {
                ListMode::Results
            } else {
                ListMode::Library
            },
            results: Vec::new(),
            library,
            queue: Vec::new(),
            focus: Focus::List,
            list_sel: 0,
            queue_sel: 0,
            searching: false,
            downloading: Vec::new(),
            play_when_ready: None,
            mpv: None,
            last_sync: Instant::now(),
            waiting_for_video: None,
            video_starts_at: None,
        }
    }

    pub fn list_len(&self) -> usize {
        match self.mode {
            ListMode::Results => self.results.len(),
            ListMode::Library => self.library.len(),
        }
    }

    fn selected_item(&self) -> Option<QueueItem> {
        match self.mode {
            ListMode::Results => self.results.get(self.list_sel).map(|h| {
                // Already downloaded? Use the cached copy.
                match self.library.iter().find(|c| c.hit.id == h.id) {
                    Some(c) => QueueItem {
                        title: h.title.clone(),
                        source: Source::Cached(c.clone()),
                    },
                    None => QueueItem {
                        title: h.title.clone(),
                        source: Source::YouTube(h.clone()),
                    },
                }
            }),
            ListMode::Library => self.library.get(self.list_sel).map(|c| QueueItem {
                title: c.hit.title.clone(),
                source: Source::Cached(c.clone()),
            }),
        }
    }
}

impl App {
    pub(super) fn on_songs_key(&mut self, key: KeyEvent) {
        let s = &mut self.songs;
        match key.code {
            KeyCode::Char('/') => self.input = Some((InputKind::Search, String::new())),
            KeyCode::Char('o') => self.input = Some((InputKind::File, String::new())),
            KeyCode::Char('l') => {
                s.mode = match s.mode {
                    ListMode::Results => ListMode::Library,
                    ListMode::Library => ListMode::Results,
                };
                s.list_sel = 0;
                s.focus = Focus::List;
            }
            KeyCode::Left => s.focus = Focus::List,
            KeyCode::Right => s.focus = Focus::Queue,
            KeyCode::Up | KeyCode::Down | KeyCode::Char('j') | KeyCode::Char('k') => {
                let down = matches!(key.code, KeyCode::Down | KeyCode::Char('j'));
                let list_len = s.list_len();
                let (sel, len) = match s.focus {
                    Focus::List => (&mut s.list_sel, list_len),
                    Focus::Queue => (&mut s.queue_sel, s.queue.len()),
                };
                if len > 0 {
                    *sel = if down {
                        (*sel + 1) % len
                    } else {
                        (*sel + len - 1) % len
                    };
                }
            }
            KeyCode::Enter => match s.focus {
                Focus::List => self.activate_song_list(),
                Focus::Queue => self.activate_queue(),
            },
            KeyCode::Char('x') | KeyCode::Delete | KeyCode::Backspace => {
                if s.focus == Focus::Queue && s.queue_sel < s.queue.len() {
                    s.queue.remove(s.queue_sel);
                    s.queue_sel = s.queue_sel.min(s.queue.len().saturating_sub(1));
                }
            }
            KeyCode::Char('n') => self.play_next(),
            KeyCode::Char('s') => self.stop(),
            _ => {}
        }
    }

    /// Queues the selected search result or library song.
    pub(super) fn activate_song_list(&mut self) {
        if let Some(item) = self.songs.selected_item() {
            self.enqueue(item);
        }
    }

    /// Plays the selected queue entry now.
    pub(super) fn activate_queue(&mut self) {
        let s = &mut self.songs;
        if s.queue_sel < s.queue.len() {
            let item = s.queue.remove(s.queue_sel);
            s.queue_sel = s.queue_sel.min(s.queue.len().saturating_sub(1));
            self.play_item(item);
        }
    }

    pub(super) fn submit_search(&mut self, query: String) {
        if query.is_empty() {
            return;
        }
        self.songs.searching = true;
        self.info(format!("Searching YouTube for “{query}”…"));
        let tx = self.done_tx.clone();
        std::thread::spawn(move || {
            let _ = tx.send(Done::Search(youtube::search(&query)));
        });
    }

    pub(super) fn submit_file(&mut self, text: String) {
        if text.is_empty() {
            return;
        }
        // Paths dragged into a terminal may be quoted or have escaped spaces.
        let cleaned = text
            .trim_matches(|c| c == '\'' || c == '"')
            .replace("\\ ", " ");
        let path = PathBuf::from(&cleaned);
        if !path.exists() {
            self.err(format!("No such file: {cleaned}"));
            return;
        }
        let title = path
            .file_stem()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or(cleaned.clone());
        self.enqueue(QueueItem {
            title,
            source: Source::Local(path),
        });
    }

    /// Adds a song to the queue, starts its download, and plays it right
    /// away if nothing else is playing.
    fn enqueue(&mut self, item: QueueItem) {
        if let Source::YouTube(hit) = &item.source {
            self.start_download(hit.clone());
        }
        self.ok(format!("Queued {}", item.title));
        self.songs.queue.push(item);
        if self.now_playing.is_none() && self.loading.is_none() {
            self.play_next();
        }
    }

    fn start_download(&mut self, hit: Hit) {
        if self.songs.downloading.contains(&hit.id) {
            return;
        }
        self.songs.downloading.push(hit.id.clone());
        let tx = self.done_tx.clone();
        std::thread::spawn(move || {
            let result = youtube::download(&hit, &config::cache_dir());
            let _ = tx.send(Done::Downloaded(hit.id, result));
        });
    }

    pub(super) fn play_next(&mut self) {
        if self.songs.queue.is_empty() {
            self.warn("The queue is empty");
            return;
        }
        let item = self.songs.queue.remove(0);
        self.play_item(item);
    }

    fn play_item(&mut self, item: QueueItem) {
        match item.source {
            Source::Local(path) => self.load_song(path, item.title, None),
            Source::Cached(c) => self.load_song(c.audio, item.title, c.video),
            Source::YouTube(hit) => {
                self.info(format!("Downloading {}… it starts when ready", item.title));
                self.loading = Some(item.title.clone());
                self.songs.play_when_ready = Some(hit.id.clone());
                self.start_download(hit);
            }
        }
    }

    /// Decodes a song on a background thread; `video` opens with it.
    fn load_song(&mut self, path: PathBuf, title: String, video: Option<PathBuf>) {
        let Some(engine) = &self.engine else {
            self.loading = None;
            self.err("Audio is not running; see Setup");
            return;
        };
        let rate = engine.sample_rate;
        let tx = self.done_tx.clone();
        self.loading = Some(title.clone());
        std::thread::spawn(move || {
            let _ = tx.send(Done::SongLoaded(song::load(&path, &title, rate), video));
        });
    }

    pub(super) fn on_search_done(&mut self, result: anyhow::Result<Vec<Hit>>) {
        self.songs.searching = false;
        match result {
            Ok(hits) => {
                if hits.is_empty() {
                    self.warn("No results");
                }
                self.songs.results = hits;
                self.songs.mode = ListMode::Results;
                self.songs.focus = Focus::List;
                self.songs.list_sel = 0;
            }
            Err(e) => self.err(format!("Search failed: {e:#}")),
        }
    }

    pub(super) fn on_downloaded(&mut self, id: String, result: anyhow::Result<Cached>) {
        self.songs.downloading.retain(|d| *d != id);
        let play_now = self.songs.play_when_ready.as_deref() == Some(id.as_str());
        match result {
            Ok(cached) => {
                for item in &mut self.songs.queue {
                    if matches!(&item.source, Source::YouTube(h) if h.id == id) {
                        item.source = Source::Cached(cached.clone());
                    }
                }
                self.songs.library = youtube::library(&config::cache_dir());
                if play_now {
                    self.songs.play_when_ready = None;
                    let title = cached.hit.title.clone();
                    self.load_song(cached.audio, title, cached.video);
                } else {
                    self.ok(format!("Downloaded {}", cached.hit.title));
                }
            }
            Err(e) => {
                self.songs
                    .queue
                    .retain(|i| !matches!(&i.source, Source::YouTube(h) if h.id == id));
                if play_now {
                    self.songs.play_when_ready = None;
                    self.loading = None;
                }
                self.err(format!("Download failed: {e:#}"));
            }
        }
    }

    pub(super) fn on_song_loaded(
        &mut self,
        result: anyhow::Result<song::Song>,
        video: Option<PathBuf>,
    ) {
        self.loading = None;
        let song = match result {
            Ok(s) => s,
            Err(e) => {
                self.err(format!("Could not load the song: {e:#}"));
                return;
            }
        };
        let Some(engine) = &mut self.engine else {
            self.err("Audio is not running; see Setup");
            return;
        };
        let title = song.title.clone();
        engine.load(Arc::new(song));
        // With a video, the song starts once mpv has the picture ready
        // (see songs_tick), so both begin together.
        if video.is_none() {
            engine.play();
        }
        // While recording, each song gets its own take.
        if let Some(rec) = &self.recording
            && rec.title != title
        {
            self.stop_recording();
            self.start_recording(&title);
        }
        self.songs.mpv = None;
        self.songs.waiting_for_video = None;
        self.songs.video_starts_at = None;
        if let Some(video) = video {
            match Mpv::open(&video, &title) {
                Ok(m) => {
                    self.songs.mpv = Some(m);
                    self.songs.waiting_for_video = Some(Instant::now());
                }
                Err(e) => {
                    self.warn(format!("No video: {e:#}"));
                    if let Some(engine) = &mut self.engine {
                        engine.play();
                    }
                }
            }
        }
        self.now_playing = Some(title);
    }

    pub(super) fn stop(&mut self) {
        if let Some(engine) = &mut self.engine {
            engine.unload();
        }
        self.songs.mpv = None;
        self.songs.waiting_for_video = None;
        self.songs.video_starts_at = None;
        self.now_playing = None;
    }

    /// How far behind the app the singer hears the song: the output half of
    /// the measured round trip (the input side is about one buffer).
    fn output_delay_secs(&self) -> f64 {
        let rt = self.params.get(crate::engine::params::Param::RoundTrip) as f64;
        let input = self.engine.as_ref().map_or(0.0, |e| e.buffer_ms() as f64);
        ((rt - input) / 1000.0).max(0.0)
    }

    /// Advances the queue at the end of a song and keeps the video in step.
    pub(super) fn songs_tick(&mut self) {
        // Start the song the moment its video is ready (or after 3 s).
        if let Some(since) = self.songs.waiting_for_video {
            let ready = self
                .songs
                .mpv
                .as_mut()
                .is_none_or(|m| !m.alive() || m.ready());
            if ready || since.elapsed() > Duration::from_secs(3) {
                self.songs.waiting_for_video = None;
                if let Some(engine) = &mut self.engine {
                    engine.play();
                }
                let delay = Duration::from_secs_f64(self.output_delay_secs());
                self.songs.video_starts_at = Some(Instant::now() + delay);
            } else {
                return;
            }
        }
        // Start the picture once the song's first moment reaches the ears.
        if let Some(at) = self.songs.video_starts_at {
            if Instant::now() < at {
                return;
            }
            self.songs.video_starts_at = None;
            if let Some(mpv) = &mut self.songs.mpv {
                mpv.set_playing(true);
            }
            // The engine has been playing for a moment by now, but give
            // the first check a full interval anyway.
            self.songs.last_sync = Instant::now();
        }
        let heard_delay = self.output_delay_secs();
        let Some(engine) = &self.engine else { return };
        let (pos, dur, playing) = (
            engine.status.seconds(),
            engine.status.duration(),
            engine.status.playing(),
        );
        if self.now_playing.is_some()
            && self.loading.is_none()
            && !playing
            && dur > 0.0
            && pos >= dur - 0.05
        {
            self.now_playing = None;
            self.songs.mpv = None;
            if !self.songs.queue.is_empty() {
                self.play_next();
            } else {
                self.info("End of the queue");
            }
            return;
        }
        if self.songs.last_sync.elapsed() >= Duration::from_millis(200) {
            self.songs.last_sync = Instant::now();
            if let Some(mpv) = &mut self.songs.mpv {
                if mpv.alive() {
                    // Follow the song as it comes out of the speakers or
                    // headphones, not as the app sends it.
                    mpv.sync((pos - heard_delay).max(0.0), playing);
                } else {
                    self.songs.mpv = None;
                }
            }
        }
    }
}
