//! The real-time mixer. `SingerCore` runs inside the singer's output
//! callback: it pulls the mic, runs the voice chain, plays the song and
//! writes the singer mix. Nothing here allocates or locks.

use std::sync::Arc;

use std::sync::atomic::Ordering::Relaxed;

use rtrb::{Consumer, Producer};

use super::calibrate::{self, Job, Target};
use super::params::{Params, db_to_gain};
use super::song::Song;
use super::status::{Status, publish_peak};
use crate::dsp::song_fx::{KeyShift, VocalReducer};
use crate::dsp::voice::VoiceChain;

/// Messages from the interface to the audio thread.
pub enum Command {
    Load(Arc<Song>),
    Unload,
    Play,
    Pause,
    /// Jump to a frame position.
    Seek(usize),
    /// Start a click-test measurement. Mutes everything else meanwhile.
    Calibrate(Box<Job>),
    /// Start recording into this ring (mix L/R, voice L/R per frame), or
    /// stop with None.
    Record(Option<Producer<f32>>),
}

/// Messages from the audio thread back to the interface.
pub enum Reply {
    /// A song the audio thread no longer needs. It is sent back so the
    /// (possibly large) memory is freed outside the audio callback.
    Retire(Arc<Song>),
    /// A finished measurement, with the mic recording filled in.
    Calibrated(Box<Job>),
    /// A recording ring the audio thread is done with. Dropping it here
    /// tells the take writer the take has ended.
    RecordingStopped(Producer<f32>),
}

/// Stereo delay line used to hold the song back for the listener mix.
pub struct DelayLine {
    l: Vec<f32>,
    r: Vec<f32>,
    write: usize,
}

impl DelayLine {
    pub fn new(max_frames: usize) -> Self {
        let len = max_frames + MAX_BLOCK + 1;
        Self {
            l: vec![0.0; len],
            r: vec![0.0; len],
            write: 0,
        }
    }

    pub fn max_delay(&self) -> usize {
        self.l.len() - MAX_BLOCK - 1
    }

    /// Writes one frame and returns the frame from `delay` frames ago.
    #[inline]
    pub fn tick(&mut self, l: f32, r: f32, delay: usize) -> (f32, f32) {
        let len = self.l.len();
        self.l[self.write] = l;
        self.r[self.write] = r;
        let read = (self.write + len - delay.min(len - 1)) % len;
        self.write = (self.write + 1) % len;
        (self.l[read], self.r[read])
    }
}

/// Plays the loaded song from memory.
pub struct SongPlayer {
    song: Option<Arc<Song>>,
    pos: usize,
    playing: bool,
    /// Silence to play after the last frame so the song effects' delay
    /// drains and the end of the song is heard.
    tail: usize,
}

impl SongPlayer {
    pub fn new() -> Self {
        Self {
            song: None,
            pos: 0,
            playing: false,
            tail: 0,
        }
    }

    /// Writes the next `l.len()` frames. Silence when paused or past the end.
    pub fn render(&mut self, l: &mut [f32], r: &mut [f32]) {
        l.fill(0.0);
        r.fill(0.0);
        let Some(song) = &self.song else { return };
        if !self.playing {
            return;
        }
        let total = song.frames();
        let start = self.pos.min(total);
        let n = l.len().min(total - start);
        let src = &song.samples[start * 2..(start + n) * 2];
        for (i, f) in src.as_chunks::<2>().0.iter().enumerate() {
            l[i] = f[0];
            r[i] = f[1];
        }
        self.pos += l.len();
        if self.pos >= total + self.tail {
            self.pos = total + self.tail;
            self.playing = false;
        }
    }
}

/// Largest block processed in one pass; callbacks bigger than this are split.
pub const MAX_BLOCK: usize = 1024;

/// Mic samples travel from the input callback to the singer output callback
/// through a ring buffer. This keeps that ring short so the voice is never
/// held back by more than about two buffers.
pub struct MicFeed {
    rx: Consumer<f32>,
    /// Frames to keep waiting in the ring as a cushion against jitter.
    cushion: usize,
    started: bool,
}

impl MicFeed {
    pub fn new(rx: Consumer<f32>, buffer_frames: usize) -> Self {
        Self {
            rx,
            cushion: buffer_frames,
            started: false,
        }
    }

    /// Fills `out` with the next mic samples. Returns false on underrun
    /// (the missing part is silence).
    pub fn read(&mut self, out: &mut [f32]) -> bool {
        let n = out.len();
        let avail = self.rx.slots();
        if !self.started {
            if avail < self.cushion {
                out.fill(0.0);
                return true;
            }
            self.started = true;
        }
        // Too much queued means the voice is running late: drop the excess.
        let limit = n + 2 * self.cushion;
        if avail > limit {
            let drop = avail - (n + self.cushion);
            if let Ok(chunk) = self.rx.read_chunk(drop) {
                chunk.commit_all();
            }
        }
        let take = self.rx.slots().min(n);
        if let Ok(chunk) = self.rx.read_chunk(take) {
            let (a, b) = chunk.as_slices();
            out[..a.len()].copy_from_slice(a);
            out[a.len()..a.len() + b.len()].copy_from_slice(b);
            chunk.commit_all();
        }
        if take < n {
            out[take..].fill(0.0);
            self.started = false;
            return false;
        }
        true
    }
}

pub struct SingerCore {
    params: Arc<Params>,
    status: Arc<Status>,
    mic: MicFeed,
    commands: Consumer<Command>,
    replies: Producer<Reply>,
    player: SongPlayer,
    calibration: Option<Box<Job>>,
    /// Ring to the listener output, if one is open.
    listener: Option<Producer<f32>>,
    /// Lossy tap of (song, voice) frames for the interface's visualizer.
    scope: Option<Producer<f32>>,
    /// The take being recorded, if any.
    recorder: Option<Producer<f32>>,
    /// One output for everyone: recordings use the singer mix levels.
    shared_output: bool,
    /// Listener mix of the current block, kept for the recorder.
    mix_l: Vec<f32>,
    mix_r: Vec<f32>,
    song_delay: DelayLine,
    rate: u32,
    voice: VoiceChain,
    key_shift: KeyShift,
    vocal_reducer: VocalReducer,
    mic_buf: Vec<f32>,
    dry: Vec<f32>,
    wet_l: Vec<f32>,
    wet_r: Vec<f32>,
    song_l: Vec<f32>,
    song_r: Vec<f32>,
    /// Click to play this block on the calibration target.
    click: Vec<f32>,
}

impl SingerCore {
    pub fn new(
        params: Arc<Params>,
        status: Arc<Status>,
        mic: MicFeed,
        commands: Consumer<Command>,
        replies: Producer<Reply>,
        listener: Option<Producer<f32>>,
        rate: u32,
    ) -> Self {
        Self {
            listener,
            scope: None,
            recorder: None,
            shared_output: false,
            mix_l: vec![0.0; MAX_BLOCK],
            mix_r: vec![0.0; MAX_BLOCK],
            // Up to a second of round trip, the slider's limit: enough for
            // a Bluetooth output in shared mode.
            song_delay: DelayLine::new(rate as usize),
            rate,
            params,
            status,
            mic,
            commands,
            replies,
            player: SongPlayer::new(),
            calibration: None,
            voice: VoiceChain::new(rate as f32),
            key_shift: KeyShift::new(rate, MAX_BLOCK),
            vocal_reducer: VocalReducer::new(rate as f32),
            mic_buf: vec![0.0; MAX_BLOCK],
            dry: vec![0.0; MAX_BLOCK],
            wet_l: vec![0.0; MAX_BLOCK],
            wet_r: vec![0.0; MAX_BLOCK],
            song_l: vec![0.0; MAX_BLOCK],
            song_r: vec![0.0; MAX_BLOCK],
            click: vec![0.0; MAX_BLOCK],
        }
    }

    /// True when everyone listens on one output (the default). Then the
    /// recording takes the singer mix levels; otherwise the listener mix.
    pub fn set_shared_output(&mut self, shared: bool) {
        self.shared_output = shared;
    }

    /// Sends interleaved (song, voice) frames to the visualizer.
    pub fn set_scope(&mut self, tx: Producer<f32>) {
        self.scope = Some(tx);
    }

    fn handle_commands(&mut self) {
        while let Ok(cmd) = self.commands.pop() {
            match cmd {
                Command::Load(song) => {
                    self.status.song_frames.store(song.frames() as u64, Relaxed);
                    if let Some(old) = self.player.song.replace(song) {
                        let _ = self.replies.push(Reply::Retire(old));
                    }
                    self.player.pos = 0;
                    self.player.playing = false;
                }
                Command::Unload => {
                    if let Some(old) = self.player.song.take() {
                        let _ = self.replies.push(Reply::Retire(old));
                    }
                    self.status.song_frames.store(0, Relaxed);
                    self.player.playing = false;
                    self.player.pos = 0;
                }
                Command::Play => self.player.playing = self.player.song.is_some(),
                Command::Pause => self.player.playing = false,
                Command::Seek(frame) => {
                    let total = self.player.song.as_ref().map_or(0, |s| s.frames());
                    // Seek to what the singer will hear, ahead of the shifter's delay.
                    self.player.pos = (frame + self.key_shift.latency()).min(total);
                    self.key_shift.reset();
                }
                Command::Record(tx) => {
                    if let Some(old) = std::mem::replace(&mut self.recorder, tx) {
                        let _ = self.replies.push(Reply::RecordingStopped(old));
                    }
                }
                Command::Calibrate(job) => {
                    if let Some(old) = self.calibration.replace(job) {
                        let _ = self.replies.push(Reply::Calibrated(old));
                    }
                }
            }
        }
    }

    /// Fills an interleaved output buffer with `channels` channels.
    pub fn process(&mut self, out: &mut [f32], channels: usize) {
        self.handle_commands();
        let channels = channels.max(1);
        self.status
            .singer_frames
            .fetch_add((out.len() / channels) as u64, Relaxed);
        for chunk in out.chunks_mut(MAX_BLOCK * channels) {
            self.process_block(chunk, channels);
        }
    }

    fn process_block(&mut self, out: &mut [f32], channels: usize) {
        let n = out.len() / channels;
        let p = &self.params;
        let mic = &mut self.mic_buf[..n];
        if !self.mic.read(mic) {
            self.status.mic_underruns.fetch_add(1, Relaxed);
        }
        let mic_peak = mic.iter().fold(0f32, |m, s| m.max(s.abs()));
        publish_peak(&self.status.mic_peak, mic_peak);

        // Click test: record the mic, play clicks, and nothing else.
        let click = &mut self.click[..n];
        let mut calibrating = None;
        if let Some(job) = &mut self.calibration {
            let start = job.written;
            for (i, c) in click.iter_mut().enumerate() {
                let k = start + i;
                if k < job.recorded.len() {
                    job.recorded[k] = mic[i];
                    *c = calibrate::click_sample(k % job.window);
                } else {
                    *c = 0.0;
                }
            }
            job.written = (start + n).min(job.recorded.len());
            calibrating = Some(job.target);
            if job.done()
                && let Some(job) = self.calibration.take()
            {
                let _ = self.replies.push(Reply::Calibrated(job));
            }
        }
        if let Some(target) = calibrating {
            let mut peak = 0f32;
            for (i, frame) in out.chunks_mut(channels).enumerate() {
                let c = if target == Target::Singer {
                    click[i]
                } else {
                    0.0
                };
                peak = peak.max(c.abs());
                write_frame(frame, c, c);
            }
            publish_peak(&self.status.singer_peak, peak);
            if let Some(tx) = &mut self.listener {
                let listener_click = target == Target::Listener;
                push_listener(tx, n, |i| {
                    let c = if listener_click { click[i] } else { 0.0 };
                    (c, c)
                });
            }
            return;
        }

        let (dry, wet_l, wet_r) = (
            &mut self.dry[..n],
            &mut self.wet_l[..n],
            &mut self.wet_r[..n],
        );
        self.voice.process(p, mic, dry, wet_l, wet_r);
        let (song_l, song_r) = (&mut self.song_l[..n], &mut self.song_r[..n]);
        self.player.render(song_l, song_r);
        let reduce = p.vocal_reduction.get();
        if reduce > 0.0 {
            for i in 0..n {
                (song_l[i], song_r[i]) = self.vocal_reducer.tick(song_l[i], song_r[i], reduce);
            }
        }
        self.key_shift.process(song_l, song_r, p.key_shift.get());
        // Report the position of what the singer hears now, which trails
        // the player by the key shifter's delay.
        let latency = self.key_shift.latency();
        self.player.tail = latency;
        let total = self.player.song.as_ref().map_or(0, |s| s.frames());
        self.status.song_latency.store(latency as u32, Relaxed);
        self.status.position.store(
            self.player.pos.saturating_sub(latency).min(total) as u64,
            Relaxed,
        );
        self.status.playing.store(self.player.playing, Relaxed);

        let master = db_to_gain(p.master_singer.get());
        let mic_gain = db_to_gain(p.mic_singer.get()) * master;
        let music_gain = db_to_gain(p.music_singer.get()) * master;
        // With hardware direct monitoring the singer already hears the dry
        // voice with zero delay, so only the effects are added.
        let dry_gain = if p.singer_dry_voice.get() >= 0.5 {
            1.0
        } else {
            0.0
        };
        let mut peak = 0f32;
        for (i, frame) in out.chunks_mut(channels).enumerate() {
            let v = dry[i] * dry_gain;
            let l = (v + wet_l[i]) * mic_gain + song_l[i] * music_gain;
            let r = (v + wet_r[i]) * mic_gain + song_r[i] * music_gain;
            peak = peak.max(l.abs()).max(r.abs());
            write_frame(frame, l, r);
        }
        publish_peak(&self.status.singer_peak, peak);

        // Visualizer tap. Drops frames if the interface is not reading.
        if let Some(tx) = &mut self.scope {
            let n_fit = (tx.slots() / 2).min(n);
            if let Ok(mut chunk) = tx.write_chunk(n_fit * 2) {
                let (a, b) = chunk.as_mut_slices();
                let mut it = a.iter_mut().chain(b.iter_mut());
                for i in 0..n_fit {
                    if let (Some(x), Some(y)) = (it.next(), it.next()) {
                        *x = 0.5 * (song_l[i] + song_r[i]);
                        *y = dry[i] + 0.5 * (wet_l[i] + wet_r[i]);
                    }
                }
                chunk.commit_all();
            }
        }

        // Listener mix: the voice arrives one round trip after the singer
        // heard the song, so hold the song back by that much.
        let delay = ((p.round_trip.get() * self.rate as f32 / 1000.0) as usize)
            .min(self.song_delay.max_delay());
        // With one shared output the room hears the singer mix, so a take
        // uses those levels; the song is still held back so it lines up.
        let (mic_l, music_l) = if self.shared_output {
            (mic_gain, music_gain)
        } else {
            let master_l = db_to_gain(p.master_listener.get());
            (
                db_to_gain(p.mic_listener.get()) * master_l,
                db_to_gain(p.music_listener.get()) * master_l,
            )
        };
        let (mix_l, mix_r) = (&mut self.mix_l[..n], &mut self.mix_r[..n]);
        for i in 0..n {
            let (sl, sr) = self.song_delay.tick(song_l[i], song_r[i], delay);
            mix_l[i] = (dry[i] + wet_l[i]) * mic_l + sl * music_l;
            mix_r[i] = (dry[i] + wet_r[i]) * mic_l + sr * music_l;
        }
        if let Some(tx) = &mut self.listener {
            push_listener(tx, n, |i| (mix_l[i], mix_r[i]));
        }

        // Recording: the listener mix (song and voice lined up) and the
        // voice alone, at the listener mic level.
        if let Some(tx) = &mut self.recorder {
            if let Ok(mut chunk) = tx.write_chunk(n * crate::recorder::CHANNELS) {
                let (a, b) = chunk.as_mut_slices();
                let mut it = a.iter_mut().chain(b.iter_mut());
                for i in 0..n {
                    let frame = [
                        mix_l[i],
                        mix_r[i],
                        (dry[i] + wet_l[i]) * mic_l,
                        (dry[i] + wet_r[i]) * mic_l,
                    ];
                    for v in frame {
                        if let Some(slot) = it.next() {
                            *slot = v;
                        }
                    }
                }
                chunk.commit_all();
            } else {
                self.status.record_dropped.fetch_add(n as u64, Relaxed);
            }
        }
    }
}

/// Pushes `n` stereo frames into the listener ring. If the listener side
/// has stalled and the ring is full, the frames are dropped.
fn push_listener(tx: &mut Producer<f32>, n: usize, mut frame: impl FnMut(usize) -> (f32, f32)) {
    let Ok(mut chunk) = tx.write_chunk(n * 2) else {
        return;
    };
    let (a, b) = chunk.as_mut_slices();
    let mut i = 0;
    let mut it = a.iter_mut().chain(b.iter_mut());
    while let (Some(l), Some(r)) = (it.next(), it.next()) {
        let (fl, fr) = frame(i);
        *l = fl;
        *r = fr;
        i += 1;
    }
    chunk.commit_all();
}

/// Writes a stereo frame to an output with any channel count.
#[inline]
fn write_frame(frame: &mut [f32], l: f32, r: f32) {
    match frame.len() {
        0 => {}
        1 => frame[0] = 0.5 * (l + r),
        _ => {
            frame[0] = l;
            frame[1] = r;
            frame[2..].fill(0.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mic_feed_waits_for_cushion_then_passes_samples_in_order() {
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(4096);
        let mut feed = MicFeed::new(rx, 4);
        let mut out = [9.0f32; 4];
        // Nothing queued yet: silence while the cushion fills.
        assert!(feed.read(&mut out));
        assert_eq!(out, [0.0; 4]);
        for i in 0..8 {
            tx.push(i as f32).unwrap();
        }
        assert!(feed.read(&mut out));
        assert_eq!(out, [0.0, 1.0, 2.0, 3.0]);
    }

    /// Runs the singer core with its output fed back to the mic after
    /// `path` frames, as if a headphone cup were held to the mic.
    pub(crate) fn loopback(
        core: &mut SingerCore,
        mic_tx: &mut Producer<f32>,
        path: &mut std::collections::VecDeque<f32>,
        blocks: usize,
        block: usize,
    ) -> Vec<f32> {
        let mut all = Vec::new();
        let mut out = vec![0.0f32; block * 2];
        for _ in 0..blocks {
            // The input callback delivers the mic block first.
            for _ in 0..block {
                let s = path.pop_front().unwrap_or(0.0);
                mic_tx.push(s).unwrap();
            }
            core.process(&mut out, 2);
            for f in out.chunks(2) {
                path.push_back(f[0] * 0.2);
                all.push(f[0]);
            }
        }
        all
    }

    #[test]
    fn click_test_measures_simulated_round_trip() {
        let block = 128;
        let (mut mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(8192);
        let (mut cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(8);
        let (reply_tx, mut reply_rx) = rtrb::RingBuffer::<Reply>::new(8);
        let status = Arc::new(Status::default());
        let mut core = SingerCore::new(
            Arc::new(Params::default()),
            status,
            MicFeed::new(mic_rx, block),
            cmd_rx,
            reply_tx,
            None,
            48_000,
        );
        // 7 ms of air and converter delay on top of the buffering.
        let mut path: std::collections::VecDeque<f32> = std::iter::repeat_n(0.0, 336).collect();
        loopback(&mut core, &mut mic_tx, &mut path, 20, block);
        cmd_tx
            .push(Command::Calibrate(Box::new(Job::new(
                Target::Singer,
                48_000,
            ))))
            .unwrap();
        let mut job = None;
        for _ in 0..3000 {
            loopback(&mut core, &mut mic_tx, &mut path, 1, block);
            if let Ok(Reply::Calibrated(j)) = reply_rx.pop() {
                job = Some(j);
                break;
            }
        }
        let m = calibrate::analyse(&job.expect("measurement finished")).unwrap();
        // In lockstep the mic ring is drained every block, so the
        // measurement is exactly the simulated path.
        let expected_ms = 336.0 / 48.0;
        assert!(
            (m.delay_ms - expected_ms).abs() < 0.1,
            "{m:?} vs {expected_ms}"
        );
    }

    /// Plays a song with one short burst through a loopback, returns the
    /// singer output and the left channel of the listener mix.
    fn run_burst(set: impl Fn(&Params)) -> (Vec<f32>, Vec<f32>) {
        let block = 128;
        let path_frames = 336; // 7 ms headphone-to-mic path
        let (mut mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(8192);
        let (mut cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(8);
        let (reply_tx, _reply_rx) = rtrb::RingBuffer::<Reply>::new(8);
        let (listener_tx, mut listener_rx) = rtrb::RingBuffer::<f32>::new(1 << 16);
        let params = Arc::new(Params::default());
        params.mic_singer.set(-60.0); // keep the loop from feeding back
        params.music_singer.set(0.0);
        params.round_trip.set(7.0);
        params.echo_mix.set(0.0);
        params.reverb_mix.set(0.0);
        params.comp_ratio.set(1.0);
        params.eq_high.set(0.0);
        set(&params);
        let mut core = SingerCore::new(
            params,
            Arc::new(Status::default()),
            MicFeed::new(mic_rx, block),
            cmd_rx,
            reply_tx,
            Some(listener_tx),
            48_000,
        );
        // Silent except for a 10 ms, 1 kHz burst at frame 4800.
        let mut samples = vec![0.0f32; 48_000 * 2];
        for i in 0..480 {
            let s = if (i / 24) % 2 == 0 { 0.5 } else { -0.5 };
            samples[(4800 + i) * 2] = s;
            samples[(4800 + i) * 2 + 1] = s;
        }
        let song = Song {
            title: "beat".into(),
            samples,
        };
        cmd_tx.push(Command::Load(Arc::new(song))).unwrap();
        cmd_tx.push(Command::Play).unwrap();
        let mut path: std::collections::VecDeque<f32> =
            std::iter::repeat_n(0.0, path_frames).collect();
        let singer = loopback(&mut core, &mut mic_tx, &mut path, 100, block);
        let mut listener = Vec::new();
        while let Ok(s) = listener_rx.pop() {
            listener.push(s);
        }
        (singer, listener.chunks(2).map(|f| f[0]).collect())
    }

    fn onset(v: &[f32], threshold: f32) -> usize {
        v.iter()
            .position(|s| s.abs() > threshold)
            .expect("signal present")
    }

    #[test]
    fn listener_mix_lines_up_voice_with_song() {
        // Song only, then voice only, in the listener mix.
        let (singer, song_only) = run_burst(|p| {
            p.mic_listener.set(-60.0);
            p.music_listener.set(0.0);
        });
        let (_, voice_only) = run_burst(|p| {
            p.mic_listener.set(0.0);
            p.music_listener.set(-60.0);
        });
        let heard = onset(&singer, 0.05);
        let song_at = onset(&song_only, 0.05);
        let voice_at = onset(&voice_only, 0.02);
        // The song is held back by exactly the round trip...
        assert_eq!(song_at, heard + 336);
        // ...so the voice (singing along to what the singer heard) lands on
        // it, give or take the noise gate opening (under 1 ms).
        assert!(
            voice_at.abs_diff(song_at) <= 48,
            "song {song_at}, voice {voice_at}"
        );
    }

    #[test]
    fn song_end_is_reported_after_the_effects_delay_drains() {
        let (_mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(64);
        let (mut cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(8);
        let (reply_tx, _r) = rtrb::RingBuffer::<Reply>::new(8);
        let status = Arc::new(Status::default());
        let mut core = SingerCore::new(
            Arc::new(Params::default()),
            status.clone(),
            MicFeed::new(mic_rx, 16),
            cmd_rx,
            reply_tx,
            None,
            48_000,
        );
        let frames = 4800;
        let samples = vec![0.25f32; frames * 2];
        cmd_tx
            .push(Command::Load(Arc::new(Song {
                title: "x".into(),
                samples,
            })))
            .unwrap();
        cmd_tx.push(Command::Play).unwrap();
        let mut out = vec![0.0f32; 256];
        let mut last_loud = 0;
        for b in 0..200 {
            core.process(&mut out, 2);
            if out.iter().any(|s| s.abs() > 0.01) {
                last_loud = b;
            }
        }
        assert!(!status.playing());
        assert_eq!(status.position.load(Relaxed), frames as u64);
        // The song's last frames were heard, not stuck in the delay.
        let heard_until = (last_loud + 1) * 128;
        assert!(heard_until >= frames, "{heard_until}");
    }

    #[test]
    fn records_the_listener_mix_and_voice_until_stopped() {
        let (_mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(64);
        let (mut cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(8);
        let (reply_tx, mut reply_rx) = rtrb::RingBuffer::<Reply>::new(8);
        let params = Arc::new(Params::default());
        params.music_listener.set(0.0);
        let mut core = SingerCore::new(
            params,
            Arc::new(Status::default()),
            MicFeed::new(mic_rx, 16),
            cmd_rx,
            reply_tx,
            None,
            48_000,
        );
        cmd_tx
            .push(Command::Load(Arc::new(Song {
                title: "x".into(),
                samples: vec![0.25; 48_000 * 2],
            })))
            .unwrap();
        cmd_tx.push(Command::Play).unwrap();
        let (rec_tx, mut rec_rx) = rtrb::RingBuffer::<f32>::new(1 << 18);
        cmd_tx.push(Command::Record(Some(rec_tx))).unwrap();
        let mut out = vec![0.0f32; 256];
        // Half a second: past the key shifter's delay and the round trip.
        for _ in 0..200 {
            core.process(&mut out, 2);
        }
        cmd_tx.push(Command::Record(None)).unwrap();
        core.process(&mut out, 2);
        // 200 blocks of 128 frames, four samples per frame.
        assert_eq!(rec_rx.slots(), 200 * 128 * crate::recorder::CHANNELS);
        let mut got = Vec::new();
        while let Ok(s) = rec_rx.pop() {
            got.push(s);
        }
        // Once the song has passed the delays, the mix carries it; the
        // voice channels stay silent with no mic input.
        let last = &got[got.len() - 4..];
        assert!(last[0] > 0.2 && last[1] > 0.2, "{last:?}");
        assert_eq!(&last[2..], &[0.0, 0.0]);
        assert!(matches!(reply_rx.pop(), Ok(Reply::RecordingStopped(_))));
    }

    #[test]
    fn mic_feed_drops_excess_to_bound_latency() {
        let (mut tx, rx) = rtrb::RingBuffer::<f32>::new(4096);
        let mut feed = MicFeed::new(rx, 4);
        for i in 0..100 {
            tx.push(i as f32).unwrap();
        }
        let mut out = [0.0f32; 4];
        feed.read(&mut out);
        // Keeps only one cushion behind the newest sample.
        assert_eq!(out, [92.0, 93.0, 94.0, 95.0]);
    }
}

#[cfg(test)]
mod bench {
    use super::*;

    /// `cargo test --release -- --ignored --nocapture cpu_load`
    #[test]
    #[ignore]
    fn cpu_load() {
        let block = 128;
        let (mut mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(8192);
        let (mut cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(8);
        let (reply_tx, _r) = rtrb::RingBuffer::<Reply>::new(8);
        let (listener_tx, mut listener_rx) = rtrb::RingBuffer::<f32>::new(1 << 16);
        let params = Arc::new(Params::default());
        params.key_shift.set(3.0);
        params.vocal_reduction.set(1.0);
        let mut core = SingerCore::new(
            params,
            Arc::new(Status::default()),
            MicFeed::new(mic_rx, block),
            cmd_rx,
            reply_tx,
            Some(listener_tx),
            48_000,
        );
        let samples: Vec<f32> = (0..48_000 * 20)
            .map(|i| ((i as f32) * 0.01).sin() * 0.3)
            .collect();
        cmd_tx
            .push(Command::Load(Arc::new(Song {
                title: "x".into(),
                samples,
            })))
            .unwrap();
        cmd_tx.push(Command::Play).unwrap();
        let mut out = vec![0.0f32; block * 2];
        let secs = 10.0;
        let blocks = (48_000.0 * secs / block as f32) as usize;
        let t = std::time::Instant::now();
        for b in 0..blocks {
            for i in 0..block {
                let _ = mic_tx.push(((b * block + i) as f32 * 0.03).sin() * 0.2);
            }
            core.process(&mut out, 2);
            while listener_rx.pop().is_ok() {}
        }
        let used = t.elapsed().as_secs_f32();
        println!(
            "processed {secs} s of audio in {used:.3} s: {:.1}% of one core",
            used / secs * 100.0
        );
    }
}
