//! The audio engine: device streams, the real-time mixer and its effects.

pub mod calibrate;
pub mod core;
pub mod devices;
pub mod listener;
pub mod params;
pub mod song;
pub mod status;

use std::sync::Arc;
use std::sync::atomic::Ordering;

use anyhow::{Context, Result, bail};
use cpal::traits::{DeviceTrait, StreamTrait};
use cpal::{BufferSize, Stream, StreamConfig};

use self::core::{Command, MicFeed, Reply, SingerCore};
use self::params::Params;
use self::song::Song;
use self::status::Status;
use crate::config::Settings;

/// A problem reported by an audio stream.
#[derive(Debug, Clone)]
pub struct StreamError {
    /// True when the stream stopped (device gone, permission refused);
    /// false for a glitch it recovered from (an xrun, a route change).
    pub serious: bool,
    pub text: String,
}

/// Running audio streams. Dropping it stops the audio.
pub struct Engine {
    _streams: Vec<Stream>,
    commands: rtrb::Producer<Command>,
    replies: rtrb::Consumer<Reply>,
    /// Finished click-test measurements, collected by `poll`.
    pub calibrations: Vec<(calibrate::Target, Result<calibrate::Measurement, String>)>,
    pub status: Arc<Status>,
    pub sample_rate: u32,
    pub buffer_frames: u32,
    /// Sample rate of the listener output, if one is open.
    pub listener_rate: Option<u32>,
    /// Interleaved (song, voice) frames for the visualizer.
    pub scope: rtrb::Consumer<f32>,
    pub errors: Arc<std::sync::Mutex<Vec<StreamError>>>,
}

impl Engine {
    pub fn start(settings: &Settings, params: Arc<Params>) -> Result<Self> {
        let mic_dev = devices::find_input(settings.mic_device.as_deref())?;
        let singer_dev = devices::find_output(settings.singer_device.as_deref())?;

        let out_default = singer_dev
            .default_output_config()
            .context("singer output has no usable format")?;
        let in_default = mic_dev
            .default_input_config()
            .context("mic has no usable format")?;
        let rate = out_default.sample_rate();
        if in_default.sample_rate() != rate {
            bail!(
                "mic runs at {} Hz but the singer output at {} Hz; set both to the same rate in Audio MIDI Setup",
                in_default.sample_rate(),
                rate
            );
        }
        let buffer = settings.buffer_frames.max(16);
        let out_channels = out_default.channels() as usize;
        let in_channels = in_default.channels() as usize;
        let mic_channel = settings.mic_channel.min(in_channels - 1);

        let status = Arc::new(Status::default());
        status.sample_rate.store(rate, Ordering::Relaxed);
        let errors = Arc::new(std::sync::Mutex::new(Vec::new()));

        // Mic ring: one second is far more than ever needed; MicFeed keeps
        // it nearly empty.
        let (mut mic_tx, mic_rx) = rtrb::RingBuffer::<f32>::new(rate as usize);

        let err_sink = errors.clone();
        let hiccups = status.clone();
        let on_error = move |e: cpal::Error| {
            use cpal::ErrorKind::*;
            let serious = !matches!(
                e.kind(),
                Xrun | DeviceChanged | RealtimeDenied | BackendError | Other
            );
            if !serious {
                // A glitch the stream recovered from: count it, keep going.
                hiccups.stream_hiccups.fetch_add(1, Ordering::Relaxed);
            }
            if let Ok(mut v) = err_sink.lock() {
                v.push(StreamError {
                    serious,
                    text: e.to_string(),
                });
            }
        };

        let in_cfg = StreamConfig {
            channels: in_channels as u16,
            sample_rate: rate,
            buffer_size: BufferSize::Fixed(buffer),
        };
        let mic_stream = mic_dev
            .build_input_stream::<f32, _, _>(
                in_cfg,
                move |data: &[f32], _| {
                    let frames = data.len() / in_channels;
                    let n = frames.min(mic_tx.slots());
                    if let Ok(mut chunk) = mic_tx.write_chunk(n) {
                        let (a, b) = chunk.as_mut_slices();
                        let mut src = data.chunks(in_channels).map(|f| f[mic_channel]);
                        for s in a.iter_mut().chain(b.iter_mut()) {
                            *s = src.next().unwrap_or(0.0);
                        }
                        chunk.commit_all();
                    }
                },
                on_error.clone(),
                None,
            )
            .context("opening the mic (is microphone access allowed for the terminal?)")?;

        // Listener output: its own device, clock and (maybe) sample rate.
        let mut listener_stream = None;
        let mut listener_tx = None;
        let mut listener_rate = None;
        let listener_name = if settings.separate_singer {
            settings.listener_device.as_deref()
        } else {
            None
        };
        if let Some(name) = listener_name {
            let dev = devices::find_output(Some(name))?;
            let cfg = dev
                .default_output_config()
                .context("listener output has no usable format")?;
            let out_rate = cfg.sample_rate();
            let channels = cfg.channels() as usize;
            let (tx, rx) = rtrb::RingBuffer::<f32>::new(rate as usize * 2);
            let mut out = listener::ListenerOut::new(rx, status.clone(), rate, out_rate)?;
            let stream = dev
                .build_output_stream::<f32, _, _>(
                    StreamConfig {
                        channels: channels as u16,
                        sample_rate: out_rate,
                        buffer_size: BufferSize::Default,
                    },
                    move |data: &mut [f32], _| out.process(data, channels),
                    on_error.clone(),
                    None,
                )
                .context("opening the listener output")?;
            listener_stream = Some(stream);
            listener_tx = Some(tx);
            listener_rate = Some(out_rate);
        }

        let (cmd_tx, cmd_rx) = rtrb::RingBuffer::<Command>::new(64);
        let (reply_tx, reply_rx) = rtrb::RingBuffer::<Reply>::new(64);
        let mut core = SingerCore::new(
            params.clone(),
            status.clone(),
            MicFeed::new(mic_rx, buffer as usize),
            cmd_rx,
            reply_tx,
            listener_tx,
            rate,
        );
        core.set_shared_output(!settings.separate_singer);
        let (scope_tx, scope_rx) = rtrb::RingBuffer::<f32>::new(16_384);
        core.set_scope(scope_tx);
        let out_cfg = StreamConfig {
            channels: out_channels as u16,
            sample_rate: rate,
            buffer_size: BufferSize::Fixed(buffer),
        };
        let singer_stream = singer_dev
            .build_output_stream::<f32, _, _>(
                out_cfg,
                move |data: &mut [f32], _| core.process(data, out_channels),
                on_error.clone(),
                None,
            )
            .context("opening the singer output")?;

        mic_stream.play()?;
        singer_stream.play()?;
        let mut streams = vec![mic_stream, singer_stream];
        if let Some(s) = listener_stream {
            s.play()?;
            streams.push(s);
        }

        Ok(Self {
            listener_rate,
            scope: scope_rx,
            _streams: streams,
            commands: cmd_tx,
            replies: reply_rx,
            calibrations: Vec::new(),
            status,
            sample_rate: rate,
            buffer_frames: buffer,
            errors,
        })
    }

    fn send(&mut self, cmd: Command) {
        // The queue only fills if the audio thread has stalled.
        let _ = self.commands.push(cmd);
    }

    pub fn load(&mut self, song: Arc<Song>) {
        self.send(Command::Load(song));
    }
    pub fn unload(&mut self) {
        self.send(Command::Unload);
    }
    pub fn play(&mut self) {
        self.send(Command::Play);
    }
    pub fn pause(&mut self) {
        self.send(Command::Pause);
    }
    pub fn seek_seconds(&mut self, secs: f64) {
        let frame = (secs.max(0.0) * self.sample_rate as f64) as usize;
        self.send(Command::Seek(frame));
    }

    /// Starts recording into `tx`, or stops with None. A take is complete
    /// once the engine hands the ring back (see `poll`).
    pub fn record(&mut self, tx: Option<rtrb::Producer<f32>>) {
        self.send(Command::Record(tx));
    }

    /// Starts a click test on the singer or listener output.
    pub fn calibrate(&mut self, target: calibrate::Target) {
        let job = Box::new(calibrate::Job::new(target, self.sample_rate));
        self.send(Command::Calibrate(job));
    }

    /// Handles messages from the audio thread. Call it regularly.
    pub fn poll(&mut self) {
        while let Ok(reply) = self.replies.pop() {
            match reply {
                Reply::Retire(song) => drop(song),
                Reply::RecordingStopped(tx) => drop(tx),
                Reply::Calibrated(job) => {
                    let result = calibrate::analyse(&job);
                    self.calibrations.push((job.target, result));
                }
            }
        }
    }

    /// One-way latency of one buffer, in ms.
    pub fn buffer_ms(&self) -> f32 {
        self.buffer_frames as f32 * 1000.0 / self.sample_rate as f32
    }
}
