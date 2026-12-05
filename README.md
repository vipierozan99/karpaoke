<p align="center">
  <img src="karpaoke-icon.svg" alt="Karpaoke icon" width="160">
</p>

# Karpaoke 🐟🎤

**A carp doing karaoke.** An animatronic singing fish, in the spirit of Big
Mouth Billy Bass, that sings and dances along to whatever music is playing.
It aims to be realistic: the mouth follows the vocals and the body follows the
beat.

Most builds open the mouth whenever the volume crosses a threshold. So the fish
"sings" drum fills and guitar solos, lags behind the sound, and ignores the
beat. Karpaoke does better:

- **The mouth follows the vocals only**, and opens in proportion to them.
- **The tail and head follow the beat**, the downbeat and the song's highlights.
- **Movement starts on time**, because each joint is commanded early enough to
  make up for its motor's lag.
- **Several fish make a band**: a lead singer, backing singers and a rhythm
  section, cast automatically from the song.

> **Status:** early, and simulator only. There is no hardware yet. The fish
> lives in a 3D simulator that plays local audio files analysed offline. See
> [PLAN.md](PLAN.md) for the full design and milestones.

## How it works

```
audio file ──► worker (Python, offline) ──► analysis.json (cached per song)
                                                 │
                                                 ▼
               simulator (Rust) ◄── choreography: cast parts onto fish,
                  │                 turn each part into joint targets
                  ├─ actuator model (servo delay + top speed)
                  └─ 3D fish, tuning panel, debug timeline
```

1. **Analysis (offline).** The worker splits the song into stems with
   [Demucs]: vocals, drums, bass, guitar, piano and the rest. It splits the
   drums into kick, snare and hi-hat, and can separate the lead voice from the
   backing voices. Then it finds beats and downbeats with [Beat This].
   Every part is described the same way: its level over time, the spans where
   it plays, and its events (notes, syllables, hits), each with a salience.
2. **Casting.** Each fish gets a role: a list of parts to sing, in order of
   preference, plus a part whose hits set how big the dancing is. Roles go out
   in this order: lead voice, backing voices, then rhythm.
3. **Choreography.** A fish sings while its part plays and dances when it
   doesn't. The tail flaps on the beat, the head nods on the bar, and a singing
   fish dips its head on the song's highlights. The fish in the spotlight turns
   out to face the audience.
4. **Actuators.** The joint targets pass through a servo model (a start delay
   and a top speed) before they are drawn, so the screen doesn't make the
   choreography look better than real motors would.

[Demucs]: https://github.com/facebookresearch/demucs
[Beat This]: https://github.com/CPJKU/beat_this

## Repository layout

| Path                            | What it is                                                        |
| ------------------------------- | ----------------------------------------------------------------- |
| `crates/karpaoke-core`          | Joint and joint-target types. No audio or graphics dependencies.  |
| `crates/karpaoke-actuator`      | Deterministic, fixed-step servo model.                            |
| `crates/karpaoke-choreography`  | Loads an analysis, casts fish and computes joint positions.       |
| `crates/karpaoke-sim`           | The Bevy app: 3D fish ring, audio player, tuning panel, timeline. |
| `worker/`                       | Python offline analyser (Demucs, Beat This), run with `uv`.       |
| `PLAN.md`                       | Design notes, architecture and milestones.                        |

## Getting started

### Prerequisites

- **Rust** (edition 2024), via [rustup](https://rustup.rs).
- **[mold]** linker. `.cargo/config.toml` uses it on x86-64 Linux to keep
  rebuilds fast (`sudo dnf install mold` or `sudo apt install mold`).
- **[uv]** for the Python worker. Python 3.12 is installed for you.
- **ffmpeg** on your `PATH`, for decoding audio in the worker.
- Linux with X11 or Wayland. The worker's lock file only covers Linux, and it
  uses CPU-only PyTorch.

[mold]: https://github.com/rui314/mold
[uv]: https://docs.astral.sh/uv/

### 1. Analyse a song

```sh
uv run --project worker karpaoke-analyse path/to/song.mp3
```

This writes the analysis to `~/.cache/karpaoke/<sha256 of the file>/analysis.json`.
The key is the file's content, not its name. The first run downloads the model
weights. On a CPU, separation takes about as long as the song.

Useful flags:

- `--stems`: keep every stem as a WAV file next to the analysis, so you can
  listen to it, and reuse the kept stems on the next run. Handy while tuning.
- `--no-voice-split`: skip separating the lead voice from the backing voices.
  This step runs through `uvx` and adds a minute or two.
- `--out FILE`: write the analysis somewhere else.

### 2. Run the simulator

```sh
cargo run -p karpaoke-sim -- path/to/song.mp3
```

You can also start it with no argument and open a file from the audio panel.
If the song has been analysed, the fish sing and dance to it. If not, you can
move their joints by hand with sliders.

- **Drag** to orbit the camera, **scroll** to zoom.
- Pick **one to six fish**, which hang in a ring. Let them cast themselves, or
  choose each fish's parts by hand.
- The **debug timeline** shows one lane per part, the beats, and the commanded
  and simulated joint positions for the selected fish.

The dev build links Bevy dynamically for quick iteration. To build a binary
you can hand to someone else:

```sh
cargo build -p karpaoke-sim --release --no-default-features
```

The window sets its own icon on X11 and Windows. On Wayland, the desktop
looks the icon up by the window's app ID instead, so install the desktop
entry once. It also adds Karpaoke to the app grid and search, launched with
`cargo run` from this checkout:

```sh
crates/karpaoke-sim/desktop/install.sh
```

### Tests and checks

```sh
./check.sh
```

This runs everything a change should pass: `cargo fmt`, `cargo clippy` with
the lints set in `Cargo.toml`, the tests, and for the worker `ruff` and the
`ty` type checker. It needs rustfmt and clippy, which come with rustup
(`rustup component add rustfmt clippy`) or as packages (`sudo dnf install
rustfmt clippy`). To run only the tests:

```sh
cargo test --workspace
```

## Roadmap

Done so far: the simulated fish, file playback, offline analysis, a first pass
at choreography, the debug timeline, beat tracking, and multi-fish casting.

Next:

- **Structure:** size movement by song section (small verses, big choruses).
- **Passthrough daemon:** a virtual PipeWire sink and a delay buffer, so the
  fish can watch the audio a moment before you hear it.
- **Live analysis:** a lighter model for songs heard for the first time.
- **Streamed songs:** identify the track via MPRIS or a pushed song ID, and play
  its cached choreography.
- **Lyrics:** mouth shapes from aligned phonemes.
- **Hardware:** serial output to servos in a real fish.

See [PLAN.md](PLAN.md#milestones) for details.
