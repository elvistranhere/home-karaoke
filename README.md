# home-karaoke

A small karaoke app for the Mac terminal. Plug in a mic, pick a song from
YouTube, and everyone hears the music and the singer together, with echo,
reverb, key change and vocal reduction. Record takes to send around.
Everything runs locally; only fetching a new song uses the internet.

![The Stage screen: now playing, live levels, a spectrum of the music above and your voice below, search results and the queue](docs/stage.png)

| Mixer | Effects |
| --- | --- |
| ![Mixer: mic, music and master faders with the output meter](docs/mixer.png) | ![Effects: clean-up, space and song controls with presets and live spectra](docs/effects.png) |

```
mic  ──► voice effects ─┬──► one mix ──► your output: speakers, headphones,
song ──► key · vocals ──┘                or a Multi-Output Device of Bluetooth headphones
```

By default there is **one mix on one output for everyone, the singer
included**. With speakers or wired headphones that is all you need. On
Bluetooth, everyone (the singer too) hears the voice about a quarter of a
second behind the music, because Bluetooth delays everything it plays; the
recordings are still in sync (see [Recording](#recording)). If the singer
wants to hear themselves with no delay, see
[Separate singer headphones](#separate-singer-headphones-optional).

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

1. Plug in a **wired or USB mic**. Not a Bluetooth headset mic: it switches
   the link to a low-quality call mode and adds a long delay.

2. Pick where everyone listens: the Mac's speakers, wired headphones, or
   several Bluetooth headphones at once. For several pairs, open **Audio MIDI
   Setup**, click **+** → **Create Multi-Output Device**, tick each pair, and
   tick **Drift Correction** for all but the first. Start with two pairs: the
   built-in Bluetooth may stutter with three or more.

3. In the app press `4` for **Setup** (Enter opens a device list):
   - **Mic**: your mic.
   - **Output**: the speakers, headphones or Multi-Output Device.
   - **Buffer size**: 128 frames is about 2.7 ms at 48 kHz. Try 64 if it
     plays without crackles. Audio restarts by itself after a change.

   The mic and the output must run at the same sample rate (set both in
   Audio MIDI Setup; 48 kHz is a good choice).

4. Press `c` with a headphone held to the mic (or the mic near the
   speaker). Five clicks measure the **round trip**, which recordings use to
   put your voice back on the beat. Measure again after changing the output.

### Separate singer headphones (optional)

For a singer who wants to hear themselves with no delay while listeners are
on Bluetooth: in Setup, set **Singer hears** to **own wired headphones**.
The singer then gets their own mix on wired headphones (a round trip of
about 10 ms), and the listeners a second mix on the Multi-Output Device with
the song held back by the singer's round trip, so the voice lands on the
beat for them too.

```
mic ──► voice chain ─┬──────────────────────────► singer mix ──► wired headphones (~3 ms buffers)
                     │
song ─► key, vocals ─┼──► song ──────────────────► singer mix
                     │
                     └──► voice ─┐
song ─► delay by round trip ─────┴─► listener mix ─► ring ─► drift resampler ─► Multi-Output Device (Bluetooth)
```

In this mode Setup has a **Listener output** row, `c` measures the singer's
round trip with a wired cup held to the mic, and `b` measures a Bluetooth
pair. The Mixer shows a strip for each mix, and **Dry voice to singer** can
be turned off for interfaces with hardware direct monitoring.

## Using it

Four screens: **Stage** (now playing, levels, spectrum, search and queue),
**Mixer** (mic, music and master faders), **Effects** (voice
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
  up using the measured round trip;
- **(voice)**: just your voice with the effects, for remixing.

They are AAC in `.m4a`, small enough to send in a chat, and open in Music,
QuickTime, GarageBand or any phone. If ffmpeg is missing they stay `.wav`.

## What is in v1

- **Mixer**: mic, music and master volume (for each mix, with separate
  singer headphones).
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
