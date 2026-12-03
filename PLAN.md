# Karpaoke: plan

A carp doing karaoke: an animatronic fish (Billy Bass style) that sings and dances
along to whatever music is playing, realistically enough that the mouth follows
the vocals and the body follows the beat.

This is a standalone project. It is not part of eva-assistant, but it should
coexist with it.

## Goal

Existing builds open the mouth whenever the volume crosses a threshold. The fish
then "sings" drums and guitar solos, lags the sound, and ignores the beat. This
project closes that gap:

- The mouth follows the vocals only, with proportional opening.
- The tail and head follow beat, downbeat and phrase.
- Movement starts on time, because the fish sees the audio before it is heard.
- Movement size follows the song's energy and structure.

## Prior art

- **Big Mouth Billy Bass (1999):** three motions (mouth, head turn, tail flap),
  choreographed by hand to two fixed songs.
- **Alexa-compatible Billy Bass (2018):** lip-syncs to Alexa, dances to Amazon
  Music.
- **Maker hacks:** many Arduino and Raspberry Pi builds driving the mouth from
  audio amplitude; some LLM voice-assistant versions.
- **Tooling:** Bottango (keyframed servo animation against audio), Rhubarb Lip
  Sync (mouth shapes from recorded speech).

These are from memory and have not been checked for anything newer.

## Architecture

```
music app ──► virtual sink "fish" ──► daemon ──(delayed audio)──► speakers
                                        │
                                        ├─ live analysis (envelope, beats)
                                        ├─ cached analysis per track (if any)
                                        │    ▲
                                        │    └─ song ID: MPRIS, or pushed by a client
                                        │
                                        └─ joint targets ──► simulator  (now)
                                                         └─► serial/servos (later)
```

1. The daemon creates a virtual PipeWire sink.
2. Music is routed to that sink instead of the speakers.
3. The daemon captures the sink's monitor, analyses the audio as it arrives, and
   holds it in a ring buffer.
4. After a fixed delay it plays the audio to the real output, and emits joint
   targets timed against that delayed output.

### The delay

The delay is the main tuning knob.

- A few hundred milliseconds cancels motor lag and lets the mouth anticipate
  syllables.
- One to two seconds gives better beat tracking, but pause and skip feel laggy
  by the same amount.

### Output abstraction

The daemon emits one stream of timestamped joint targets (mouth, head, tail).
The stream goes to either the on-screen simulator or a serial port. Nothing
upstream knows which. Adding hardware later means writing one new output.

## Languages

### Rust: the daemon and simulator

Long-running, must never drop audio.

- **Audio:** `cpal` for output and `symphonia` for decoding files in the
  simulator; `pipewire` bindings for the virtual sink once the daemon needs it.
- **Delay line:** `rtrb` or `ringbuf`.
- **Live analysis:** a hand-rolled RMS envelope first, `rustfft` for onsets,
  `aubio` bindings for beat tracking.
- **Simulator:** Bevy (3D), with `bevy_egui` and `egui_plot` for the tuning
  panel and the debug timeline.
- **Hardware, later:** `serialport` to a microcontroller driving servos.

One Cargo workspace:

- **`karpaoke-core`:** the joint target type and the joint list. No audio or
  graphics dependencies.
- **`karpaoke-actuator`:** the actuator model, as plain deterministic code.
- **`karpaoke-sim`:** the Bevy app with the fish, tuning panel and timeline.

The daemon becomes a fourth crate when passthrough is built.

### Python: the offline analysis worker

The models that make it realistic live here.

- **Vocal separation:** Demucs.
- **Beat, downbeat, structure:** madmom, BeatNet, librosa.
- **Lyric alignment:** WhisperX or the Montreal Forced Aligner, optionally
  seeded with synced lyrics from LRCLIB.

### How they join

1. The daemon learns the song ID and position of the current song, from MPRIS
   or from a client that pushes it (see below).
2. If a cached analysis exists for the song, it plays that choreography in sync
   with the position.
3. If not, it falls back to live envelope and beat tracking. The worker analyses
   the song in the background for next time.

### Song ID sources

The daemon accepts the current song ID from two sources:

- **MPRIS (default):** the daemon reads track ID and position from the player
  itself. Needs no cooperation from anything else.
- **Pushed song ID:** a client tells the daemon which song is playing, over a
  local control socket. This covers players without usable MPRIS metadata, and
  lets a client that already knows the song (Eva, a script) say so directly.

A pushed message carries:

- **Song ID (required):** an opaque string, used as the cache key. A Spotify
  track ID or URI is the expected case.
- **Position and the time it was measured (optional):** if absent, the daemon
  takes position from MPRIS, and failing that assumes the song started when the
  message arrived.

Rules:

- A pushed song ID overrides MPRIS until the client clears it or the audio
  stops. After that the daemon goes back to MPRIS.
- The song ID describes what is entering the sink now. The daemon applies its
  own delay, so clients do not need to know about it.
- Both sources must produce the same ID for the same song, or the cache splits.
  The daemon normalises IDs to one form before lookup.

The worker needs the full audio. Spotify only provides the stream as it plays,
so the daemon records the first listen through the sink and the worker analyses
that recording.

The cache is a file per song ID (format to be decided, JSON is fine to start).

## Simulator

Built first, before any hardware is bought.

### Fish model

A simple 3D fish of three hinged segments on a plaque. The head turning out
towards the viewer reads poorly in flat 2D, which is the reason for 3D.

### Actuator model

Sits between the joint target and the drawn pose, so the screen does not flatter
the choreography.

The hardware will most likely be servos, so the model is two numbers per joint:

- **Delay:** a fixed time before movement starts.
- **Maximum speed:** a hobby servo takes roughly 0.1 to 0.2 s to swing 60°.

Inertia, torque limits and overshoot are left out until there is a real servo
to measure. The model sits behind a small interface (target in, position out)
so a fuller one can replace it then.

The model runs at a fixed step, independent of frame rate.

### Debug timeline

A scrolling view of the vocal envelope, detected beats, and commanded versus
simulated joint positions.

### Other requirements

- **File input:** play a local audio file as well as the live sink, to replay
  the same section while tuning.
- **Audio is the clock:** the pose is drawn for the sample being heard, not for
  frame time.
- **Sync offset:** the display adds a frame or two that speakers do not.
  Calibrate with a click track and a flash.
- **Multiple fish:** supported from the start, to try one fish per stem.

### What it cannot show

Motor noise, slack in the mechanism, and how the rubber skin deforms.

## Parameters to tune

### What the fish listens to

- Vocal stem versus full mix.
- Mouth openness from the vocal loudness envelope and syllable onsets.
- Phonemes from aligned lyrics: closed on "m/b/p", wide on "ah".
- Beat and downbeat: tail on the beat, head on downbeats or phrase starts.
- Structure and energy: small in verses, big in choruses, idle in breaks.
- Tempo: half-time movement on fast songs.

### Timing

- Lookahead length.
- Per-joint lead time to cancel actuator lag.
- A "breath" before each vocal phrase.

### How it moves

- Easing, acceleration limits, overshoot and settle.
- Jaw quiver on held notes.
- Idle behaviour: small twitches, turning to the audience at phrase starts.
- Randomised variation so it never loops identically.
- Extra joints: eyes, fins, gills, body bend.
- Several fish: lead, backing vocals, bass line.

## Coexisting with eva-assistant

- **Routing:** Eva moves Spotify's stream onto its echo-cancel sink, which would
  pull it off the fish sink. The chain must be Spotify → fish sink → echo-cancel
  sink → speakers, so Eva has to move the fish daemon's output stream instead of
  Spotify's.
- **Eva's voice:** must not pass through the delay. If the fish should lip-sync
  Eva, Eva sends it the speech audio directly, ahead of playback.
- **Ducking:** when Eva lowers Spotify's volume, the fish hears quieter audio.
  The analysis must normalise levels.

## Known limits

- **Video:** anything with picture routed through the sink will have late audio.
  Route music only.
- **First listen:** a new track only gets the live fallback until its analysis
  is cached.
- **Spotify audio analysis API:** believed closed to new apps, so all analysis
  is local. Not verified.

## Milestones

The simulator comes first. It runs from a local audio file, so it does not need
the daemon.

1. **Simulated fish:** workspace, actuator model, 3D fish with its joints
   driven by hand from sliders.
2. **File playback:** play a local file, loudness envelope drives the mouth,
   audio as the clock, sync calibration.
3. **Live analysis and timeline:** envelope, onsets and beats drawn on the debug
   timeline, with commanded versus simulated joint positions.
4. **Live choreography:** mapping from live analysis to joints, tuned on screen.
5. **Passthrough:** the daemon. Virtual sink, delay buffer, forward to speakers,
   no dropouts. The simulator takes its joint targets from the daemon.
6. **Offline worker:** record first listen, separate vocals, track beats and
   structure, write the cache; daemon plays cached choreography by song ID and
   position, from MPRIS or a pushed song ID over the control socket.
7. **Lyrics:** phoneme-level mouth shapes from aligned lyrics.
8. **Eva integration:** routing change, direct speech feed, ducking
   normalisation.
9. **Hardware:** serial output, servos, real fish.

## Open questions

- Buy a Billy Bass and refit it with servos, or build a fish from scratch?
- How long a delay is tolerable for pause and skip in daily use?
- Cache format and where it lives.
- Control socket transport and message format: a Unix socket with JSON lines is
  the simplest start; D-Bus is the alternative.
