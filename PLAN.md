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
- **`karpaoke-choreography`:** reads a song's analysis, casts the fish for its
  parts, and decides where each fish's joints should be at each moment. No
  audio or graphics dependencies.
- **`karpaoke-sim`:** the Bevy app with the fish, tuning panel and timeline.

The daemon becomes a fourth crate when passthrough is built.

### Python: the offline analysis worker

The models that make it realistic live here, in `worker/`, run with `uv`.

- **Separation into parts (built):** Demucs splits the song into stems. Its
  four-stem model gives vocals, drums and bass; its six-stem model adds guitar,
  piano and the rest. The drum stem is split again into kick, snare and hi-hat
  by where each hit's energy sits: a hit is a kick when the band below 120 Hz
  rises and a snare when the band from 250 Hz to 5 kHz does, and each has to
  hold its own against the other's spill, since a boomy kick puts a good deal
  into the snare's band. A hit in both keeps a strength in each on the same
  scale, and the choreography gives it to one. Two models take about as long
  as the song lasts on the development machine's CPU.
- **Lead and backing voices (built, first pass):** a karaoke model splits the
  vocal stem into the lead voice and the voices behind it. It runs in its own
  environment through `uvx`, because its dependencies clash with the beat
  tracker's, and adds one to two minutes per song. The split only counts when
  the backing is loud enough against the lead. A singer's own doubled takes
  come out as backing, which is wrong by name but still looks right on fish.
- **Notable moments (built):** every part is described the same way: how much
  of the song it is, its level over time, the spans where it plays, and its
  events (a note, syllable or hit starting). Each event has a salience: sharp,
  loud onsets after a silence stand out most. The choreography never needs to
  know which instrument a part is.
- **Beat and downbeat (built):** the Beat This model. Beats set when the body
  moves; hits on a beat set how far. It adds about ten seconds per song.
- **Structure (later):** verse and chorus detection, to size movement by song
  section.
- **Lyric alignment (later, not needed yet):** WhisperX or the Montreal Forced
  Aligner, optionally seeded with synced lyrics from LRCLIB.

Run it with `uv run --project worker karpaoke-analyse <audio file>`. With
`--stems` it keeps every stem as a WAV file to listen to, and starts from the
kept stems next time, which makes tuning the later steps quick.

### Casting and ensemble

The analysis says what is in the song; a separate step decides which fish does
what. It works for any number of fish.

- **Roles:** a role is a list of voices to sing, in order of preference. A
  fish sings the first of them that is heard and dances when none is.
- **Singers only:** the only roles are lead and backing. No fish plays an
  instrument or the drums; those parts are still analysed, since the drums
  drive the dancing and the rest help find the highlights.
- **Automatic casting:** the first fish sings the lead and every other fish
  the backing voices. A fish on its own sings every voice. Where the song has
  no backing voices the other fish only dance.
- **Ensemble rules:** the fish with the spotlight turns its head out fully
  and the other singers turn less. Every fish dances the same way whenever it
  is not singing.
- **The drums move the bodies:** a kick flaps the tail and a snare nods the
  head. Nothing moves just to keep time, so the fish do what the drummer does
  and are still when the drums stop. Snare hits too close together for the
  head are shared out, head then tail then head, and hits faster than a move
  can be held are each cut short, so a roll reads as separate hits. Only a
  voice turns a head out to sing. A song with no drums at all falls back on a
  small move on each beat.
- **Drums read as rhythm:** which hits count and how big each move is comes
  from reading the drums against the beat, not from how loud each hit came
  out.
  - *Grid:* every hit is given its place in its bar, to a quarter of a beat.
  - *Groove:* a place in the bar that is hit in most of the bars around
    belongs to the pattern the drums are repeating, and a hit there always
    counts. The bars before and the bars after are each tried, so a section
    plays its own pattern from its first bar to its last.
  - *Departures:* a hit outside the groove has to stand out to count.
    Several in one bar are a fill and are played big. A kick and a snare
    that fall together are one hit, kept on the drum whose groove it is in.
  - *Entries:* the few hits that bring the drums in after a bar of rest are
    played big, and then the fish hold still for two beats before picking up
    the groove, so the entry stands on its own.
  - *Metric weight:* a move is sized by where its hit falls in the bar: the
    first beat most, then the middle of the bar, the other beats, the half
    beats and the quarters.
  - *Phrases:* found from where the song changes. Each bar is scored by how
    much the mix changes at its start (a voice starting or stopping, the
    drums coming in), and the song is cut into phrases that start on the
    big changes and are four bars long wherever they can be. In the last
    bar of a phrase, where fills come, a hit outside the groove needs to
    stand out less. The timeline marks where each phrase starts.
  - *Mended bars:* where the beat tracker marks two beats as the start of
    the same bar, so that a bar of four comes out as one and three, the
    pieces are put back together.
- **Figures:** the fish that are dancing do not all make every move. Each
  phrase has a figure: *together* in the fuller half of the phrases, and in
  the ones between either *split* (every other dancer on the kick with its
  tail, the ones between on the snare with their heads) or *trade* (they
  take the bars in turn). A fill is passed around, one hit to each dancer,
  and the hits that bring the drums in are everybody's. A fish dancing on
  its own makes every move. A switch in the panel turns this off, and the
  timeline names each phrase's figure.
- **Beats, not seconds:** anything that describes the music (how long a rest
  is, which hits belong together, how long to hold still) is measured in
  beats of the song's own tempo, taken from the beats around that moment.
  Seconds are kept for what the motors and the analysis can do: how long a
  move is held, how fast the head can nod, timing slack.
- **Smoothed mouth:** the mouth follows a voice's loudness averaged over about
  a tenth of a second, so it shapes syllables without chattering.
- **Highlights:** the beats that outweigh the bars around them: a band hit, a
  section starting, parts coming back in after a stop. A groove that repeats
  has none. On one, a singing fish dips its head, and a dancing fish makes
  the move for that hit a full one. One hit is always one move, and a
  highlight with no drum hit on it moves no dancer.
- **By hand:** the simulator has a part picker per fish, to try other casts.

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

A scrolling view of what the fish act on: a lane per voice (its level and
where it sings, in the colour of the fish cast for it), a lane each for the
kick and the snare (a stem per hit: in the joint's colour for the groove,
white for a fill or an entry, faint when not played), the
beats, and commanded versus simulated joint positions for the selected fish.

### Other requirements

- **File input:** play a local audio file as well as the live sink, to replay
  the same section while tuning.
- **Audio is the clock:** the pose is drawn for the sample being heard, not for
  frame time.
- **Sync offset:** the display adds a frame or two that speakers do not.
  Calibrate with a click track and a flash.
- **Multiple fish (built):** one to six fish in a ring (two side by side,
  three in a triangle, four in a square), each with its own motors, cast
  automatically or by hand.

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

1. **Simulated fish (done):** workspace, actuator model, 3D fish with its
   joints driven by hand from sliders.
2. **File playback (done):** play a local file, with the audio as the clock.
3. **Offline analysis (done):** the worker separates vocals and drums and
   writes the cache; the simulator loads it for the open file.
4. **Choreography (first pass done):** sing during sung phrases, dance between
   them (tail on each beat, head on each bar, sized by the drums), with each
   joint commanded early to cancel its lag. Still to tune by eye and ear.
5. **Debug timeline (done):** the voices, kick and snare, the beats, and wanted versus
   simulated joint positions on a scrolling view. Sync calibration with
   a click track and a flash is still to do; for now there is a manual offset
   slider.
6. **Beats (done) and structure:** beat and downbeat tracking is in. Still to
   do: movement size by song section, and half-time movement on fast songs.
7. **Parts and several fish (first pass done):** every part of the song with
   its notable moments, lead and backing voices, automatic casting onto one to
   six fish. Still to do: judge the separation and the casting by ear on more
   songs, especially one with a real choir, and phrase-level trading.
8. **Passthrough:** the daemon. Virtual sink, delay buffer, forward to speakers,
   no dropouts. The simulator takes its joint targets from the daemon.
9. **Live analysis:** a lighter model for songs heard for the first time,
   scored against the offline analysis.
10. **Streamed songs:** record the first listen for the worker; daemon plays
   cached choreography by song ID and position, from MPRIS or a pushed song ID
   over the control socket.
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
