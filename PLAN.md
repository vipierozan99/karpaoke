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
- The tail and head follow the drums, bar and phrase.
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

### Second listen

A streamed song is performed from the second time it is heard. The daemon
follows the player over MPRIS, and the first time a song plays from start to
end it records the player's own stream. The worker analyses the recording and
the choreography is cached under the player's ID for the song. From then on
the daemon only needs to know which song is playing and where in it.

This needs no delay and puts nothing in the audio path: the daemon listens in
on the player's stream and never sits between it and the speakers. MPRIS says
which song and roughly where; the position is then made exact by matching the
last second or two of what is playing against a compact reference kept with
the analysis. That match also absorbs any offset between the recording and
the player's idea of position.

Built so far: the daemon follows the player, judges whether a listen was whole
(no pause, seek or skip) and keeps the recording if so, then has the worker
analyse it in the background at the lowest CPU priority. A busy machine makes
the player report late; the daemon allows for slow answers and only counts
lag as lost sound once it lasts. On later listens it taps the player's
stream and finds the position by matching the last four seconds against the
recording: spectral flux in 24 bands, every 10 ms, searched within 3 s of
where the player says it is. The samples are timed by counting them from
the earliest arrivals, so a busy machine handing them over late does not
move the clock. Its settings are a TOML file,
`~/.config/karpaoke/daemon.toml`.

The daemon owns the show: the song, the number of fish, the cast and the
style, and the choreographer that turns them into joint targets. Clients
connect to its Unix socket, `$XDG_RUNTIME_DIR/karpaoke/daemon.sock`, and the
two sides write one JSON value per line (`crates/karpaoke-link`):

```
daemon → client  {"show": {song, fish_count, cast, style}}   on connecting, and on change
                 {"frames": {from, step, position, playing, by_sound,
                             poses: 20 steps × fish × [mouth, head, tail]}}   every 50 ms
client → daemon  {"lead": [m, h, t]}  {"style": …}  {"cast": […]}  {"fish_count": n}
```

Each batch of frames covers the next 200 ms, every step stamped with when to
apply it on the monotonic clock the whole machine shares. A client applies
each one on time, so a late batch, on either side, changes nothing. Each
client says how early its motors must be told (its lead), and gets targets
computed that much ahead. A client that cannot take a batch within 20 ms is
dropped. The simulator is one client, a model of the servos; it also keeps
a choreographer of its own, in step with the daemon's cast and style, only
to draw the timeline. `karpaoke-daemon status` is another, which prints what
it gets. Real servos will be the next.

An idea, not built: a flat latency per output device in the settings. The
match is made against the stream as the player sends it, so it cannot see the
lag a Bluetooth speaker adds afterwards. PipeWire reports a latency for some
devices; where it does not, a number set by hand per device would cover it.

### The delay

The delay only matters for a song being heard for the first time, where the
analysis has to run live. There it is the main tuning knob.

- A few hundred milliseconds cancels motor lag and lets the mouth anticipate
  syllables.
- One to two seconds gives better beat tracking, but pause and skip feel laggy
  by the same amount.

### Output abstraction

The daemon emits one stream of timestamped joint targets (mouth, head, tail)
to every client of its socket. Today the clients are the simulator and the
status command; a serial port for real servos will be one more. Nothing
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
- **`karpaoke-choreography`:** reads a song's analysis, casts the fish for its
  voices, reads the drums as rhythm, and decides where each fish's joints
  should be at each moment. No audio or graphics dependencies.
- **`karpaoke-sim`:** the Bevy app with the fish, tuning panel and timeline.

The daemon becomes a fifth crate when passthrough is built.

`./check.sh` runs the formatter, the lints, the type checker and the tests
for both languages.

### Python: the offline analysis worker

The models that make it realistic live here, in `worker/`, run with `uv`.

- **Separation into parts (built):** Demucs splits the song into vocals,
  drums, bass and the rest. The drum stem is split again into kick, snare and
  hi-hat by where each hit's energy sits. It takes about half as long as the
  song lasts on the development machine's CPU, on two cores. Its six-stem
  model, which also gives guitar and piano, was dropped: it took as long
  again, and on six songs the casts, the singing and nearly all the movement
  stayed the same; only the dance figure of some sections changed.
- **Lead and backing voices (built, first pass):** a karaoke model splits the
  vocal stem into the lead voice and the voices behind it. It runs in its own
  environment through `uvx` and adds one to two minutes per song. A singer's
  own doubled takes come out as backing, which is wrong by name but still
  looks right on fish.
- **Notable moments (built):** every part is described the same way: its
  level over time, the spans where it plays, and its events (a note, syllable
  or hit starting), each with a salience. The choreography never needs to
  know which instrument a part is.
- **Beat and downbeat (built):** the Beat This model.
- **Structure (later):** verse and chorus detection, to size movement by song
  section.
- **Lyric alignment (later, not needed yet):** WhisperX or the Montreal Forced
  Aligner, optionally seeded with synced lyrics from LRCLIB.

Run it with `uv run --project worker karpaoke-analyse <audio file>`. With
`--stems` it keeps every stem as a WAV file to listen to, and starts from the
kept stems next time, which makes tuning the later steps quick.

### Casting and choreography

The analysis says what is in the song; the choreography crate decides which
fish does what. It works for any number of fish. All of this is built; the
code and its module docs have the detail.

- **Singers only:** a role is a list of voices to sing, in order of
  preference. The first fish sings the lead and the others the backing
  voices; a fish on its own sings every voice. No fish plays an instrument
  or the drums. Those parts are still analysed, since the drums drive the
  dancing and the rest help find the highlights.
- **Singing:** while its voice is heard a fish turns its head out and its
  mouth follows the voice's smoothed loudness. One singer has the spotlight
  and turns out fully; the others turn less.
- **Dancing to the drums:** a fish dances whenever it is not singing. A kick
  flaps the tail and a snare nods the head. Nothing moves just to keep time,
  so the fish are still when the drums stop. A song with no drums falls back
  on a small move on each beat.
- **Drums read as rhythm:** which hits count and how big each move is comes
  from reading the drums against the beat grid, not from how loud each hit
  came out. Hits in the groove the drums repeat always count, fills and
  entries are played big, and a move is sized by where its hit falls in the
  bar.
- **Phrases:** the bars are grouped into phrases, mostly of four, cut where
  the mix changes.
- **Figures:** the dancing fish do not all make every move. Each phrase has
  a figure: together, split (some on the kick, some on the snare) or trade
  (taking the bars in turn). A fill is passed around, one hit to each dancer.
- **Highlights:** on the beats that outweigh the bars around them, a singing
  fish dips its head and a dancing fish makes its move a full one.
- **Beats, not seconds:** anything that describes the music is measured in
  beats of the song's own tempo. Seconds are kept for what the motors can do.
- **By hand:** the simulator has a voice picker per fish, to try other casts.

Still to do: telling several lead singers apart, so the fish can take turns
at the lead.

### Live analysis

Demucs cannot run live within a 500 ms delay: it needs audio on both sides of
every moment, and far more compute than real time allows. A live path needs a
lighter model, such as a small separator on a short window or a model that
predicts the vocal level straight from the mix. The offline analysis is the
reference to score any live method against, so it is built first.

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

The cache is one JSON file per song. For local files it lives at
`~/.cache/karpaoke/<SHA-256 of the audio file>/analysis.json`, so it follows the
file's content, not its name. How streamed songs map to a cache entry by song ID
is still to be decided.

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

A scrolling view of what the fish act on: a lane per voice, a lane each for
the kick and the snare with a mark per hit, the beats, each phrase start with
the dancers' figure, and commanded versus simulated joint positions for the
selected fish.

### Other requirements

- **File input:** play a local audio file as well as the live sink, to replay
  the same section while tuning.
- **Audio is the clock:** the pose is drawn for the sample being heard, not for
  frame time.
- **Sync offset:** the display adds a frame or two that speakers do not.
  Calibrate with a click track and a flash.
- **Multiple fish (built):** one to six fish in a ring, each with its own
  motors, cast automatically or by hand.

### What it cannot show

Motor noise, slack in the mechanism, and how the rubber skin deforms.

## Parameters to tune

### What the fish listens to

- Vocal stem versus full mix.
- Mouth openness from the vocal loudness envelope and syllable onsets.
- Phonemes from aligned lyrics: closed on "m/b/p", wide on "ah".
- Drums: tail on the kick, head on the snare, sized by place in the bar.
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
- Several fish: which figures the dancers take, and when.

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

1. **Simulated fish (done):** workspace, actuator model, 3D fish with its
   joints driven by hand from sliders.
2. **File playback (done):** play a local file, with the audio as the clock.
3. **Offline analysis (done):** the worker separates vocals and drums and
   writes the cache; the simulator loads it for the open file.
4. **Choreography (first pass done):** sing while the voice is heard, dance
   to the drums the rest of the time, with each joint commanded early to
   cancel its lag. Still to tune by eye and ear.
5. **Debug timeline (done):** the voices, kick and snare, beats, phrases and
   wanted versus simulated joint positions on a scrolling view. Sync
   calibration with a click track and a flash is still to do; for now there
   is a manual offset slider.
6. **Rhythm (done) and structure:** beats and bars, the drums read as groove,
   fills and entries, and phrases found from where the mix changes. Still to
   do: movement size by song section, and half-time movement on fast songs.
7. **Parts and several fish (first pass done):** every part of the song with
   its notable moments, lead and backing voices, automatic casting onto one
   to six fish, and dance figures shared between the dancers. Still to do:
   judge the separation and the casting by ear on more songs, especially one
   with a real choir, and several lead singers taking turns.
8. **Second listen (working):** the daemon records a song the first time it
   is heard whole, the worker analyses it, and on later listens the daemon
   finds the exact position from the sound and the simulator follows it.
   Still to do: drive real servos from the daemon rather than the
   simulator, and a latency per output device.
9. **Pushed song ID:** a control socket for clients that already know what
   is playing.
10. **Live analysis:** a virtual sink with a delay buffer and a lighter
    model, for a song's first listen, scored against the offline analysis.
11. **Lyrics:** phoneme-level mouth shapes from aligned lyrics.
12. **Eva integration:** routing change, direct speech feed, ducking
    normalisation.
13. **Hardware:** serial output, servos, real fish.

## Open questions

- Buy a Billy Bass and refit it with servos, or build a fish from scratch?
- How long a delay is tolerable for pause and skip in daily use?
- How a streamed song's ID maps to a cache entry.
- Control socket transport and message format: a Unix socket with JSON lines is
  the simplest start; D-Bus is the alternative.
