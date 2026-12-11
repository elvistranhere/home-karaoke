# home-karaoke

A small karaoke app for the Mac terminal. One singer sits at the desk on
wired headphones and hears their voice with a round trip of about 10 ms.
Listeners wear Bluetooth headphones and hear the song and the voice mixed,
with the song held back so the two arrive in sync. Everything runs locally;
only fetching a new song from YouTube uses the internet.

![The Stage screen: now playing, live levels, a spectrum of the music above and your voice below, search results and the queue](docs/stage.png)

| Mixer | Effects |
| --- | --- |
| ![Mixer: faders for the singer and listener mixes with output meters](docs/mixer.png) | ![Effects: clean-up, space and song controls with presets and live spectra](docs/effects.png) |

```
mic ──► voice chain ─┬──────────────────────────► singer mix ──► wired headphones (~3 ms buffers)
                     │
song ─► key, vocals ─┼──► song ──────────────────► singer mix
                     │
                     └──► voice ─┐
song ─► delay by round trip ─────┴─► listener mix ─► ring ─► drift resampler ─► Multi-Output Device (Bluetooth)
```

The singer sings to the song they hear, so their voice reaches the app one
round trip late. The listener mix delays the song by that measured round
trip before adding the voice. Bluetooth then delays both equally, so
listeners hear the take as it was sung (0.15 to 0.35 s after the singer).

## Install

On a Mac, open **Terminal** and paste:

```sh
curl -fsSL https://raw.githubusercontent.com/elvistranhere/home-karaoke/main/install.sh | bash
```

It installs Homebrew if you don't have it (it asks first), the tools the
app uses (yt-dlp, ffmpeg, mpv), and the app itself. Then start it with:

```sh
karaoke
```

Run the same command again to update. To remove the app:
`curl -fsSL https://raw.githubusercontent.com/elvistranhere/home-karaoke/main/install.sh | bash -s -- --uninstall`.

Works on Apple Silicon and Intel Macs (macOS 12 or newer). The first start
asks for microphone access for your terminal app; allow it (or later in
System Settings → Privacy & Security → Microphone).

<details>
<summary>Build it yourself instead</summary>

```sh
brew install rust yt-dlp ffmpeg mpv
git clone https://github.com/elvistranhere/home-karaoke
cd home-karaoke
./install.sh --from-source     # or just: cargo run --release
```

</details>

## Set up the room

1. Plug in **wired headphones** for the singer and a **wired or USB mic**.

2. Make the listener output. Open **Audio MIDI Setup**, click **+** →
   **Create Multi-Output Device**, tick each listener's Bluetooth headphones,
   choose one as the clock source, and tick **Drift Correction** for the
   others. Start with two pairs: the built-in Bluetooth may stutter with
   three or more.

3. In the app's **Setup** screen (key `4`; Enter opens a device list):
   - **Mic**: a wired or USB mic. Never a Bluetooth headset mic: it drops
     the link to a low-quality call mode and adds a long delay.
   - **Singer headphones**: the wired output.
   - **Listener output**: the Multi-Output Device.
   - **Buffer size**: 128 frames is about 2.7 ms at 48 kHz. Try 64 if the
     Mac keeps up without crackles.
   - Audio restarts by itself when you change a device or the buffer.

   The mic and the singer output must run at the same sample rate (set both
   in Audio MIDI Setup, 48 kHz is a good choice). The listener output may
   differ; the app converts.

4. Calibrate, still in Setup:
   - `c`: hold one cup of the wired headphones against the mic. Five clicks
     measure the singer round trip, which sets how far the listener mix
     holds the song back. It is saved for this mic, headphones and buffer
     size; measure again after changing any of them.
   - `b`: hold one Bluetooth headphone against the mic to measure that
     path's delay. It is saved per device for reference (and for matching
     several pairs in a later version).

   If you use an audio interface with hardware direct monitoring, turn
   **Dry voice to singer** off in the Mixer: the singer then hears their
   dry voice from the interface with no delay, and the app adds only the
   echo and reverb.

## Using it

Four screens: **Stage** (now playing, levels, spectrum, search and queue),
**Mixer** (faders for the singer and listener mixes), **Effects** (voice
clean-up, echo and reverb with presets, key and vocal reduction, each with
a live spectrum) and **Setup** (devices, latency, calibration and the signal
path). Press `?` anywhere for the keys.

The mouse works too: click tabs, rows and preset chips; double-click a song
to queue or play it; drag or scroll any fader or slider. Messages appear as
short notices in the bottom-right corner. While the app runs, anything audio
drivers print goes to `~/Library/Caches/home-karaoke/home-karaoke.log`
instead of over the screen.

The colours use 24-bit colour in iTerm2, WezTerm, Ghostty, kitty and
Alacritty, and fall back to the nearest 256 colours in macOS Terminal.

| Key | Where | Does |
| --- | --- | --- |
| `1`–`4`, Tab | anywhere | Stage, Mixer, Effects, Setup |
| `?` | anywhere | help |
| `/` | Stage | search YouTube ("karaoke" is added) or paste a link |
| `o` | Stage | open a local song file (drag it into the terminal) |
| Enter | Stage | queue the selected song; on the queue, play it now |
| `l` | Stage | switch between search results and the offline library |
| ← → | Stage | move between the list and the queue |
| `x` | Stage | remove from the queue |
| `n` / `s` | Stage | next song / stop |
| Space | anywhere | play / pause |
| `[` `]` | anywhere | seek 5 s |
| `+` `-` | anywhere | key up / down a semitone |
| `v` | anywhere | vocal reduction on / off |
| `R` | anywhere | start / stop recording |
| `F` | anywhere | open the folder with your takes |
| ← → / ↑ ↓ | Mixer | pick a fader / move it (Shift for fine steps) |
| ↑ ↓ / ← → | Effects | pick a control / change it |
| `0` | Mixer, Effects | back to the default value |
| `p` | Effects | next voice preset (Dry, Room, Hall, Stage, Karaoke echo) |
| `q` | anywhere | quit (settings and mix are saved) |

Songs from YouTube are saved with their karaoke video (720p, video only) in
`~/Library/Caches/home-karaoke`, and play offline from the library after
that. mpv shows the video with no sound; the app pauses, seeks and nudges
its speed so the picture follows what the singer hears.

Downloading from YouTube may go against YouTube's terms; local song files
work the same way.

## Recording

Press `R` (or click **○ R record** at the top) to record; press it again to
stop. While recording, every song gets its own take, named with the date
and the song, like `2026-12-11 21.03 Dancing Queen.m4a`. Quitting the app
mid-take saves it too.

Each take is two files in `~/Music/home-karaoke` (`F` opens the folder):

- **the take**: the song and your voice with the effects, already lined
  up, the way listeners heard it;
- **(voice)**: just your voice with the effects, for remixing.

They are AAC in `.m4a`, small enough to send in a chat, and open in Music,
QuickTime, GarageBand or any phone. If ffmpeg is missing they stay `.wav`.

## What is in v1

- **Mixer**: mic, music and master volume for each mix, so the singer can
  hear more voice than the listeners.
- **Voice**: noise gate, low cut, 3-band EQ, compressor, echo, reverb.
  The chain runs once and feeds both mixes.
- **Song**: key change of ±6 semitones without changing tempo
  (signalsmith-stretch) and vocal reduction by centre removal above 150 Hz.
  Centre removal is quick but imperfect: it thins anything else in the
  middle and does little on mono songs. Karaoke versions sound better.

## How it is built

| Part | Choice |
| --- | --- |
| Interface | ratatui + crossterm; spectrum via realfft |
| Audio in/out | cpal (CoreAudio), fixed buffer for mic and singer |
| Decoding | symphonia, ffmpeg as a fallback |
| Resampling | rubato: offline sinc for songs, adjustable polynomial for drift |
| Key change | signalsmith-stretch |
| Effects | hand-written (`src/dsp`) |
| Songs and video | yt-dlp, mpv over JSON IPC |

The singer output callback does all mixing (`src/engine/core.rs`): it pulls
the mic from a short lock-free ring, runs the voice chain, plays the song
from memory and pushes the listener mix into a second ring. The listener
callback (`src/engine/listener.rs`) resamples that ring with a ratio steered
to keep 40 ms queued, which absorbs clock drift between the devices. The
audio threads never lock or allocate; songs are freed back on the interface
thread.

Useful checks:

```sh
cargo run --release -- --list-devices   # device names as the app sees them
cargo run --release -- --check-audio    # run the saved setup for 3 s and print levels
cargo test                              # DSP, alignment, drift and calibration tests
cargo test --release -- --ignored --nocapture cpu_load
```

## Later

- One output stream per Bluetooth pair (Windows support, and delaying the
  faster pairs to match the slowest).
- Offline AI stem splitting for better vocal removal.
- A Tauri window over the same engine.
