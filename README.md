<p align="center">
  <img src="karpaoke-icon.svg" alt="Karpaoke icon" width="160">
</p>

# Karpaoke 🐟🎤

**A carp doing karaoke.** An animatronic singing fish, in the spirit of Big
Mouth Billy Bass, that sings and dances along to whatever music is playing.
It aims to be realistic: the mouth follows the vocals and the body follows the
drums.

Most builds open the mouth whenever the volume crosses a threshold. So the fish
"sings" drum fills and guitar solos, lags behind the sound, and ignores the
beat. Karpaoke does better:

- **The mouth follows the vocals only**, and opens in proportion to them.
- **The tail and head follow the drums**: the tail flaps on the kick and the
  head nods on the snare, read as a rhythm and not as loud moments.
- **Movement starts on time**, because each joint is commanded early enough to
  make up for its motor's lag.
- **Several fish make a group**: a lead singer and backing singers, cast
  automatically from the song. Whoever is not singing dances, and the dancers
  share the dance out between them.

> **Status:** early, with no hardware yet. The fish live in a 3D simulator,
> which plays local audio files analysed offline or follows the daemon, which
> performs the songs playing in the media player. See
> [PLAN.md](PLAN.md) for the full design and milestones.

## How it works

```
audio file ──────────────────┐
media player ──► daemon ─────┤ (records a song's first whole listen)
                             ▼
                 worker (Python, offline) ──► analysis.json (cached per song)
                                                   │
                                                   ▼
        choreography: cast voices onto fish, read the drums, compute joint
        targets; run by the simulator for a file, or by the daemon for the
        song playing, which finds its place by sound and sends the targets
                                                   │
                                                   ▼
        simulator (Rust): actuator model (delay, top speed, accel),
        3D fish, tuning panel, debug timeline
```

1. **Analysis (offline).** The worker splits the song into stems with
   [Demucs]: vocals, drums, bass and the rest. It splits the
   drums into kick, snare and hi-hat, and can separate the lead voice from the
   backing voices. Then it finds beats and downbeats with [Beat This].
   Every part is described the same way: its level over time, the spans where
   it plays, and its events (notes, syllables, hits), each with a salience.
2. **Casting.** Each fish gets a role: the voices it sings, in order of
   preference. The first fish sings the lead and the others the backing
   voices. No fish plays an instrument; the other parts are there to dance to.
3. **Choreography.** A fish sings while its voice is heard: head turned out,
   mouth following the voice. The rest of the time it dances to the drums. The
   drums are read against the beat grid, as a groove that repeats, the fills
   and entries that depart from it, and the phrases the bars fall into. The
   dancing fish change figure from phrase to phrase: all together, split
   between kick and snare, or trading bars. They dance smaller in the thinner
   sections of the song, and at half time where it is fast.
4. **Actuators.** The joint targets pass through a motor model (a start
   delay, a top speed and an acceleration) before they are drawn, so the
   screen doesn't make the choreography look better than real motors would.
   The simulator tells the daemon these limits, as a real fish will.

[Demucs]: https://github.com/facebookresearch/demucs
[Beat This]: https://github.com/CPJKU/beat_this

## Repository layout

| Path                            | What it is                                                        |
| ------------------------------- | ----------------------------------------------------------------- |
| `crates/karpaoke-core`          | Joint and joint-target types. No audio or graphics dependencies.  |
| `crates/karpaoke-actuator`      | Deterministic, fixed-step motor model.                            |
| `crates/karpaoke-choreography`  | Loads an analysis, casts fish, reads the rhythm, computes joints. |
| `crates/karpaoke-sim`           | The Bevy app: 3D fish ring, audio player, tuning panel, timeline. |
| `crates/karpaoke-daemon`        | Follows your media player, records, and performs songs by sound.  |
| `crates/karpaoke-link`          | What the daemon and its clients say over its socket.              |
| `worker/`                       | Python offline analyser (Demucs, Beat This), run with `uv`.       |
| `check.sh`                      | Formatting, lints, type checks and tests for both languages.      |
| `PLAN.md`                       | Design notes, architecture and milestones.                        |

## Getting started

### Prerequisites

- **Rust** (edition 2024), via [rustup](https://rustup.rs).
- **[mold]** linker. `.cargo/config.toml` uses it on x86-64 Linux to keep
  rebuilds fast (`sudo dnf install mold` or `sudo apt install mold`).
- **[uv]** for the Python worker. Python 3.12 is installed for you.
- **ffmpeg** on your `PATH`, for decoding audio in the worker.
- **PipeWire** with its `pw-record` and `pw-dump` tools, for the daemon.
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
weights. On a CPU it takes about as long as the song.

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

If the song has been analysed, the fish sing and dance to it. If not, you can
move their joints by hand with sliders. Started with no file, it follows the
media player through the daemon (see below); a file opened from its audio
panel takes over from that.

- **Left-drag** to orbit the camera, **middle-drag** to slide the view,
  **scroll** to zoom.
- Pick **one to six fish**, which hang in a ring. Let them cast themselves, or
  choose each fish's voice by hand.
- The **debug timeline** shows a lane per voice, the kick and snare hits, the
  beats, each phrase start with the dancers' figure, its intensity and
  whether it is at half time, and the wanted and actual joint positions for
  the selected fish.
- The **style** panel tunes the movement, including how much smaller the
  thinner sections are danced and the tempo above which a song goes to half
  time.

To try it unattended, the environment can set the motors' limits, start the
song part way in and save a screenshot, then quit. With `PIPEWIRE_NODE`
pointing at a null sink, nothing is heard:

```sh
pactl load-module module-null-sink sink_name=karpaoke_quiet
PIPEWIRE_NODE=karpaoke_quiet KARPAOKE_PLAY_FROM=40 \
KARPAOKE_LIMITS='{"joints":[{"max_speed":6.7,"max_accel":300},
  {"max_speed":2,"max_accel":50,"max_hold":6},{"max_speed":3,"max_accel":60}]}' \
KARPAOKE_SCREENSHOT=/tmp/sim.png KARPAOKE_SCREENSHOT_AFTER=14 \
cargo run -p karpaoke-sim -- path/to/song.mp3
```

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

### 3. Follow your media player

```sh
cargo run -p karpaoke-daemon
```

The daemon watches a media player (Spotify by default) over MPRIS. The first
time a song plays from start to end without a pause, seek or skip, it records
the player's own stream with `pw-record` to
`~/.cache/karpaoke/tracks/<track id>/recording.wav`, then has the worker
analyse it in the background into `analysis.json` next to it: one song at a
time, at the lowest CPU priority, on two cores (`threads` under `[analysis]`
in the settings).

On later listens it runs the show. It follows the song by its sound,
matching the last few seconds of the player's stream against the recording to
find the position to about a hundredth of a second, works out what every fish
does, and sends the joint targets a fraction of a second ahead to whoever
connects to its socket, `$XDG_RUNTIME_DIR/karpaoke/daemon.sock`.

The simulator is one such client. It starts following the media player, so
its fish (three, at first) perform the song playing there; opening a file in
it stops that, and **Follow the media player** in its audio panel starts it
again. The number of fish, the cast and the style set in its panels go to the
daemon, which keeps the number of fish and the style for next time in
`~/.local/state/karpaoke/show.json`.

```sh
cargo run -p karpaoke-sim
cargo run -p karpaoke-daemon -- status   # print what the daemon sends
```

Settings live in `~/.config/karpaoke/daemon.toml`; see
[`daemon.example.toml`](crates/karpaoke-daemon/daemon.example.toml). Run it with
`RUST_LOG=debug` to see more of what it is doing.

To run it in the background, install it as a systemd user service, with a
**Karpaoke Daemon** launcher in the app menu that starts it. It does not start
at login; stop it from its tray icon. Run the same script again after changing
the daemon to rebuild it, which restarts it if it is running:

```sh
crates/karpaoke-daemon/systemd/install.sh              # build and install
systemctl --user start karpaoke-daemon                 # or use the launcher
journalctl --user -u karpaoke-daemon -f                # its log
crates/karpaoke-daemon/systemd/install.sh --uninstall  # stop and remove it
```

To have it start at login after all: `systemctl --user enable karpaoke-daemon`.

Reinstall it after changing the code: the simulator and `karpaoke-daemon
status` warn when the daemon was built from other shared code than they
were, since the fish may then not move as the simulator shows.

The installed daemon runs the worker from this checkout, so keep the checkout
where it is or set `worker` under `[analysis]` in the settings. Only one daemon
can run at a time: stop the service (`systemctl --user stop karpaoke-daemon`)
before running one with `cargo run`.

The daemon puts a fish in the system tray: in colour while a song plays,
faded otherwise. Its menu says what the daemon is following and doing, and
turns on and off the recording of new songs and the sending of the
choreography (off, the fish are sent their rest pose); both come back on when
the daemon next starts. It also opens the simulator (once its desktop entry
is installed) and stops the daemon. KDE shows it as is. GNOME needs the
AppIndicator extension, which installs without root or logging out:

```sh
gdbus call --session --dest org.gnome.Shell.Extensions \
  --object-path /org/gnome/Shell/Extensions \
  --method org.gnome.Shell.Extensions.InstallRemoteExtension \
  appindicatorsupport@rgcjonas.gmail.com
```

The icon appears as soon as the extension is on; the daemon need not restart.
Set `tray = false` in the settings to go without it.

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

Done so far: the simulated fish, file playback, offline analysis, beat
tracking, casting singers onto several fish, dancing to the drums read as
rhythm, phrases, shared dance figures, dancing sized by how intense each
section is and at half time on fast songs, the debug timeline, and the
second listen: the daemon performs a streamed song from the second time it
plays, in step with its sound.

Next:

- **Tuning:** tune the choreography by eye and ear on more songs.
- **Sync calibration:** allow for the delay the output device adds
  (PipeWire's figure, corrected with a microphone measurement, which matters
  most for Bluetooth), and for the display's, with a click track and a flash.
- **Pushed song ID:** let a client tell the daemon what is playing.
- **Lyrics:** mouth shapes from aligned phonemes.
- **Hardware:** a real fish, an original Billy Bass with a motor per joint.
  The firmware owns the motors and reports each joint's limits (top speed,
  acceleration, delay), and the daemon fits the choreography to them and
  sends it over Wi-Fi. See `PLAN.md`.

A song's first listen is not performed, by choice: that would need a delay in
the audio path.

See [PLAN.md](PLAN.md#milestones) for details.
