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
music app ─────────────────────────────────────────────► speakers
    │  MPRIS: which song, roughly where      │ its stream, tapped (pw-record)
    ▼                                        ▼
  karpaoke-daemon (systemd user service, tray icon)
    ├─ first whole listen: record it ──► worker ──► analysis, cached per track
    ├─ later listens: the exact place, by matching the sound
    ├─ choreographer: song, cast and style ──► joint targets, 200 ms ahead
    └─ Unix socket ──► simulator, `karpaoke-daemon status`, the fish over USB (planned)
```

The daemon never sits in the audio path: the music goes straight from the
player to the speakers, with no delay, and the daemon only listens in on it.
A song is performed from its second listen on. There is no live analysis for
a song's first listen; that was decided against (see below).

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
analyse it in the background, one song at a time, on two cores at the lowest
CPU priority. A busy machine makes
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
daemon → client  {"show": {song, fish_count, cast, style, limits, code}}   on connecting, and on change
                 {"frames": {from, step, position, playing, by_sound,
                             poses: 20 steps × fish × [mouth, head, tail]}}   every 50 ms
client → daemon  {"rig": {delay: [m, h, t], limits}}  {"style": …}  {"cast": […]}  {"fish_count": n}
```

Each batch of frames covers the next 200 ms, every step stamped with when to
apply it on the monotonic clock the whole machine shares. A client applies
each one on time, so a late batch, on either side, changes nothing. Each
client says what its motors are like (its rig): how early each joint must
be told (its delay), and gets targets computed that much ahead, and what
the joints can do (their limits), and the show moves within the strictest
limits of all the clients. A client that cannot take a batch within 20 ms is
dropped. The show carries `code`, a fingerprint of the shared crates
(core, actuator, choreography, link) the daemon was built from; the
simulator and `karpaoke-daemon status` warn when theirs differs, since the
fish may then not move as the simulator shows. An installed daemon that is
behind the checkout is the usual cause. The simulator is one client, a model of the servos; it also keeps
a choreographer of its own, in step with the daemon's cast and style, only
to draw the timeline. `karpaoke-daemon status` is another, which prints what
it gets. A real fish will be the next output, inside the daemon rather than
on the socket (see Hardware below).

### Sync calibration (planned)

Three delays stand between the daemon hearing a moment of the song and the
fish showing it, besides the motors' lag, which the per-joint delay already
covers:

- **The output device.** The match is made against the stream as the player
  sends it, before the output device buffers it: 10 to 50 ms on wired
  speakers, 150 to 300 ms on Bluetooth, and whatever a monitor or TV adds
  over HDMI. The sound comes late, so the fish look early. This belongs in
  the daemon, per output device, since real servos have it too.
- **The display.** The simulator's picture comes a frame or two late, 15 to
  50 ms. This belongs in the simulator only.

PipeWire does not measure latency: each node of the graph declares its own,
and PipeWire adds them up. That is exact up to the cable for wired outputs.
It misses what a monitor or TV does inside. Over Bluetooth it knows its own
encoding and buffering, and the headset's delay only when the headset reports
it (A2DP delay reporting): most recent headphones do, and many speakers and
older headsets do not, which can leave it 100 ms or more short. A port's
latency offset, set by hand or by a tool, is added to what it reports.

The plan, in order:

1. The daemon adds PipeWire's latency for the output device playing the song
   to every client's delay. A change of device is then followed on its own.
2. `karpaoke-daemon calibrate` plays a few clicks through the output device,
   records them with the microphone and lines the two up, to measure the
   real delay. It is kept as that port's PipeWire latency offset, so video
   players are put right too.
3. The simulator's sync slider becomes a click-and-flash screen: a click on
   each beat while the fish snap, nudged until the two look at once. People
   notice the sound coming first from about 45 ms, and the picture first from
   about 125 ms.

### Hardware (planned)

The daemon decides what the fish express and when; the firmware decides how
the motors do it. The daemon knows a joint's limits as a few numbers and
nothing else: not whether it is a servo or a DC motor, not the PWM, the
control gains or the sensor readings. The firmware knows the motors and
nothing of songs, beats or casts.

```
                         karpaoke-daemon
┌──────────────────────────────────────────────────────────────────┐
│  stage / choreographer: the music, and for each output its rig    │
│        │                (the joints' limits and delay)            │
│        ▼ frames(now, rig) for every output                        │
│  ┌──────────────┬───────────────┬─────────────────────────────┐  │
│  │ socket client│ socket client │ device output               │  │
│  │ (simulator)  │ (status)      │  UDP, found by mDNS         │  │
│  │              │               │  frames → binary            │  │
│  │              │               │  clock offset (ping/pong)   │  │
│  │              │               │  Hello → rig                │  │
│  └──────┬───────┴───────┬───────┴──────────────┬──────────────┘  │
└─────────┼───────────────┼──────────────────────┼─────────────────┘
          ▼ Unix socket   ▼                      ▼ Wi-Fi (UDP)
       simulator       status          firmware: calibration, control
                                       loop, safety, its own clock
```

**No separate bridge.** Talking to the device is transport, like the Unix
socket, not knowledge of the hardware, so it lives in the daemon: one
module (`device.rs`) that `send_all` treats like any other client, with a
UDP socket where a socket client has a stream. A separate process would
add a unit to supervise, a hop on a timing path, and a way round for the
tray to hear of faults. The fish is on Wi-Fi, so it already need not sit
next to the computer.

**The rig.** What a device tells the daemon about itself, and all the
choreographer may know of the hardware:

- Per joint: `max_speed` (travels a second), `max_accel` (travels a second
  squared), `delay` (seconds before it starts to move; it replaces the
  lead), and optionally `max_hold` (how long it may be held away from rest).
  Speed and acceleration describe a servo and a DC motor with a sensor
  alike; the shortest time for a move of size A is about A/v + v/a, which
  is what limits short moves on a geared motor.
- Per device: how many fish and which joints each has, joints that cannot
  move at once (`[[head, tail]]` on the Billy Bass models with one motor
  for both), protocol version and device ID.

`max_hold` is for a DC motor held against its return spring: a head turned
out for a whole chorus is a stalled motor heating up, and only the
choreographer can ease off or take turns. The firmware measures the rest
at startup, by running each joint end to end, and reports what it found.

**Limits are applied in the daemon, and again in the firmware for
safety.** The firmware can only clip what it is given; the choreographer
sees ahead, so it starts a move early enough to land on the beat, or makes
it smaller when there is no time:

```
 wanted: a full flap on the kick      firmware alone: late and short
 1.0 ┤        ┌──┐                    1.0 ┤
     │        │  │                        │          ╱╲
 0.0 ┼────────┘  └────                0.0 ┼────────╱    ╲──
              ▲ kick                                ▲ kick

 shaped in the daemon: started early, peak on the kick
 1.0 ┤        ╱╲
     │      ╱    ╲
 0.0 ┼────╱        ╲──
              ▲ kick
```

The fitting (built) is the motor model run backwards in time, from the
end of a stretch to its start: the limits read the same both ways, so the
path it gives is one the motor can follow, and it arrives at every target
on time instead of after it. A move too short for the motor comes out
smaller. The daemon fits each batch over its 200 ms and on past them, far
enough for the joint to cross its travel twice, and the simulator fits its
own playback the same way. With several outputs the show takes the
strictest limits; each output keeps its own delay. `Show` carries the
limits in use. Over the test songs, fitting keeps as much of each move as
commanding it on time does, and lands it on time where the tail would
otherwise be 50 to 110 ms late on a motor of 100 to 200 travels/s².

The choreographer knows the limits too (built):

- **Move lengths:** a flap or a nod is held as long as the style says, or
  as long as the motor takes to make it, whichever is longer, and snare hits
  closer than the time to nod and come back are shared with the tail. With
  the default servo nothing changes.
- **Joints that cannot move at once:** a joint gives way to one before it
  in mouth, head, tail order, so a tail on the head's motor keeps still
  while the head is out.
- **Hold:** a singing head with a hold limit rests just under half its
  travel for half the limit before it has been out for the whole limit,
  then turns out again while the singing lasts. A rest starts at a phrase
  start if one comes in the second half of the hold, and ends at one if one
  comes soon enough after, so the head turns with the song. A resting fish
  gives up the spotlight, and a dancer free for the whole rest sings its
  part meanwhile, head out, so the singing passes along the fish. Seen in
  the simulator on "Your Love" with a 6 s limit: the lead rests on a phrase
  start and a backing singer takes the spotlight.

On the test songs, a motor of 4 travels/s and 100 travels/s² or better makes
95 to 99% of every move this way, on time. Slower ones lose most where the
hits come close together, which longer moves cannot help; dancing such a
passage at half time could.

**Timing.** The frames as they are suit hardware: 10 ms steps, 200 ms
ahead, sent every 50 ms. Each step is sent four times, so a lost batch
changes nothing, and the daemon can stall for about 150 ms before a fish
notices. Six fish come to about 720 bytes a batch, 15 kB/s, and a 7 kB
buffer on the device. A batch replaces everything from its start on, so a
seek or a pause needs nothing more. The firmware interpolates the steps for
a 1 kHz control loop.

Over Wi-Fi the fish's power saving must be off: on, it holds incoming
packets for 100 to 300 ms; off, they take 1 to 5 ms, with the odd spike
past 100 ms that the 150 ms of steps in hand rides out. UDP, not TCP: a
lost datagram costs nothing, where TCP would hold back everything behind
it.

**Clocks.** The firmware knows only its own clock. The daemon pings it
every few seconds in short bursts, keeps the pings with the shortest round
trip, takes the offset from them and smooths it, and stamps each batch in
device time. Over Wi-Fi this is good to about 1 ms, well within a 10 ms
step. Crystal drift, up to about 36 ms an hour, is taken up by the pings.

```
 firmware                         daemon (device output)
    │ startup: runs each joint end to end, finds limits and centre
    │── Hello{ver, fish, joints, limits, exclusive} ─►│ rig → choreographer
    │◄─ Ping{t_host} ─────────────────────────────────│
    │── Pong{t_dev} ─────────────────────────────────►│ clock offset
    │◄─ Frames{from in t_dev, step, poses} every 50 ms│
    │── Status{buffered_until, faults} ──────────────►│ tray: "fish 2 stalled"
    │── Positions{t, pos}, ~20 Hz, optional ─────────►│ timeline: wanted vs measured
    │ no frames for 300 ms: eases to rest, then motors off
    │   (never freezes: a head stopped out is a stalled motor)
```

**Inside the firmware:**

```
 Frames ─► [ring buffer] ─► [interpolate, 1 kHz] ─► [safety limiter]
                                                         │ target
             ┌───────────────────────────────────────────▼
             │  [PID] ─► [H-bridge, PWM at 25 kHz, above hearing]
             │    ▲                      │
             │    └── [hall sensor → 0..1, from calibration]
             │
  [watchdog] [stall and current check] [heat budget per joint]
```

**What the choreography asks of a joint** (measured with
`cargo run --release -p karpaoke-choreography --example demands`, over 11
songs, 36 minutes, three fish; positions are fractions of a joint's travel):

| | Mouth | Head | Tail |
|---|---|---|---|
| Moves a minute, per fish | 50–160 | 7–70 | 120–190 |
| Window before the target turns back, p50 / p1 | 210 / 80 ms | 690 / 80 ms | 190 / 70 ms |
| Speed needed, p90 / p99 (travels/s) | 3.7 / 5.6 | 2.2 / 7.5 | 4.5 / 9.4 |
| Longest hold past half travel, median / worst | 1.4 / 3.1 s | 18 / 150 s | 0.2 / 0.3 s |

- A joint with a top speed of about 6.7 travels/s (the default servo) and
  200 travels/s² makes 97–100% of every move. At 100 travels/s² the tail
  makes 97% but reaches each flap about 80 ms late; that is what the
  daemon's early start has to cover. Below 4 travels/s the tail loses more
  than a tenth of every move.
- **The head is held out for tens of seconds**, and in one song for 150 s
  (a fish singing nearly throughout). A DC motor held against its spring
  that long needs either a mechanism that holds without power or a
  `max_hold` the choreographer respects. This decides option C.
- **Head and tail move together:** 54% of tail moves come while the head is
  out (73% with one fish). On the Billy Bass models with one motor for both,
  the choreographer keeps the tail still while the head is out, which loses
  those moves; hence the three-motor model below.

**The fish.** A used original Big Mouth Billy Bass, 1999 to 2005 (copyright
year on the back), which has a motor for each of mouth, head and tail. The
15th anniversary edition (2014) and the fish sold since have one motor for
head and tail, turning the head one way and flapping the tail the other;
they would work, with `[[head, tail]]` exclusive. The Alexa model's (2018)
layout is unconfirmed. What builders have measured or found:

- **A spring returns every joint.** The motor drives it out, through a
  plastic pinion on the motor shaft, to a hard stop; there is no clutch and
  no sensing. Holding the head out stalls its motor, at about **0.8 A at
  6 V**, hence `max_hold`; with a sensor the firmware can also cut the
  current to what the spring needs. The pinions crack or slip, stalling
  seems to cause it, so buy a spare fish.
- **Full travel at 6 V:** head 0.4 s out, 0.35 s back; tail and mouth 0.25
  s out, 0.2 s back. Close to the limits the simulator is tried with.
- **Power:** the motors want 6 to 7.5 V, and at 5 V the head and tail
  barely move. A 6 V wall supply, the motors on their own rail and the 3.3 V
  logic behind a regulator and a bulk capacitor: an ESP32 build on one of
  these fish restarted when the motors pulled the supply down.
- **Room:** the head and tail motor is easy to reach inside the case; the
  mouth motor is deeper in the body. A magnet and a hall sensor at each
  pivot looks feasible; the board likely sits in the base or outside it.

**The board and the link.** An ESP32-C3 on Wi-Fi: cheap, Espressif keeps its
Rust Wi-Fi stack (`esp-hal`, `esp-radio` with Embassy), and it has PWM and
ADC enough for three joints. Two dual H-bridges (TB6612 or DRV8833) drive the
three motors. Bluetooth LE was ruled out: on Linux the host sets the
connection interval, the throughput margin is thin, and there is no
discovery or ping for free. The Pico 2 W is the fallback, its Wi-Fi driver
being less proven. Sources: Ian Renton's Big Mouth Phatt Bass,
automateeverything's Billy Bass hack, erepairmusings' teardown, the
rubberfish wiki, and Espressif's Wi-Fi power-save guide.

**Protocol changes:**

- Socket (`karpaoke-link`, done): `Command::Lead` became `Command::Rig
  {delay, limits}`, the limits being each joint's speed, acceleration and
  hold, and the joints that cannot move at once; `Show` gained `limits`,
  the strictest of the clients'. Still to come: the number of fish a
  device has, and an optional `Positions` for a client to send measured
  positions back for the timeline.
- Device: binary, `postcard`, one message to a UDP datagram (so no
  framing), carrying `Hello`, `Ping`/`Pong`, `Frames`, `Status`,
  `Positions` and `Rest`, in a small `no_std` crate (`karpaoke-wire`) that
  the firmware builds too. Each `Frames` carries a sequence number, so a
  late datagram never overwrites a newer one. The fish announces itself
  over mDNS (`edge-mdns`), or failing that by a UDP broadcast the daemon
  listens for. USB stays for flashing and logs.

## Languages

### Rust: the daemon and simulator

Long-running, must never drop audio.

- **Audio:** `cpal` for output and `symphonia` for decoding files in the
  simulator. The daemon records and taps the player's stream with
  `pw-record`, and reads the recordings with `hound`.
- **Sound matching:** `rustfft`, for the spectral flux the daemon matches.
- **Player and tray:** `zbus` for MPRIS, `ksni` for the tray icon.
- **Simulator:** Bevy (3D), with `bevy_egui` and `egui_plot` for the tuning
  panel and the debug timeline.
- **Hardware (planned):** a UDP socket in the daemon's device output, and
  `postcard` datagrams to the firmware. Firmware in Rust with Embassy on an
  ESP32-C3 (`esp-hal`, `esp-radio`, `edge-mdns`), sharing the
  `karpaoke-wire` crate.

One Cargo workspace:

- **`karpaoke-core`:** the joint target type and the joint list. No audio or
  graphics dependencies.
- **`karpaoke-actuator`:** the actuator model, as plain deterministic code.
- **`karpaoke-choreography`:** reads a song's analysis, casts the fish for its
  voices, reads the drums as rhythm, and decides where each fish's joints
  should be at each moment. No audio or graphics dependencies.
- **`karpaoke-sim`:** the Bevy app with the fish, tuning panel and timeline.
- **`karpaoke-daemon`:** follows the player, records, has the worker analyse,
  finds the place by sound, and runs the show for its clients.
- **`karpaoke-link`:** what the daemon and its clients say over the socket.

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
- **Structure (built, from what is there):** each phrase's intensity comes
  from the part levels already in the analysis, in the choreography crate;
  the worker does not label verses and choruses.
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
- **Half time:** in bars faster than a set tempo (145 beats a minute by
  default), each drum moves the fish at most once in each half of the bar,
  on its strongest hit there. Fills and entries are played whole.
- **Section intensity:** each phrase is as intense as the band is full in
  it, against the song's fullest phrases, and the dancing shrinks with it, as
  far as the style's section dynamics say: a thin intro or verse is danced
  smaller than a full chorus. The size changes where the phrase starts.
  Singing is not scaled.
- **Highlights:** on the beats that outweigh the bars around them, a singing
  fish dips its head and a dancing fish makes its move a full one.
- **Beats, not seconds:** anything that describes the music is measured in
  beats of the song's own tempo. Seconds are kept for what the motors can do.
- **By hand:** the simulator has a voice picker per fish, to try other casts.

An extra, not needed now: telling several lead singers apart, so the fish
can take turns at the lead.

### A song's first listen

A song is not performed the first time it plays: it is recorded, and the
worker analyses it in the background, a few minutes later. Performing a first
listen would need the music routed through the daemon with a delay of half a
second or more, to give a lighter live model time to hear ahead, and Demucs
cannot run live at all. That delay would make every pause and skip feel late,
and would put the daemon between the player and the speakers. The second
listen covers the songs that get played again, which are the ones that
matter, so live analysis is not planned.

### Song ID sources

- **MPRIS (built):** the daemon reads the track ID and position from the
  player itself, and needs no cooperation from anything else.
- **Pushed song ID (planned):** a client tells the daemon which song is
  playing, over the daemon's socket. This covers players without usable MPRIS
  metadata, and lets a client that already knows the song (Eva, a script) say
  so. It carries the song ID, and optionally the position and when it was
  measured; without them, MPRIS gives the position. A pushed ID overrides
  MPRIS until the client clears it or the song stops. Both sources must give
  the same ID for the same song, or the cache splits.

Streamed songs are cached by the player's track ID, at
`~/.cache/karpaoke/tracks/<track ID>/`: the recording, its analysis and the
details of the track. Local files opened in the simulator are cached by the
SHA-256 of their content, at `~/.cache/karpaoke/<hash>/analysis.json`.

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
so a fuller one can replace it then. With the rig (see Hardware), the model
is the rig's three numbers per joint, delay, top speed and acceleration,
whatever drives the real joint.

The model runs at a fixed step, independent of frame rate.

### Debug timeline

A scrolling view of what the fish act on: a lane per voice, a lane each for
the kick and the snare with a mark per hit, the beats, each phrase start with
the dancers' figure, its intensity and whether it is at half time, and
commanded versus simulated joint positions for the selected fish.

### Other requirements

- **File input:** play a local audio file as well as following the daemon, to
  replay the same section while tuning.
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

- **Routing:** nothing to do. The daemon taps the player's stream wherever it
  goes, so Eva can move it onto its echo-cancel sink.
- **Eva's voice:** if the fish should lip-sync Eva, Eva sends the speech, or
  its analysis, to the daemon ahead of playing it.
- **Ducking:** when Eva lowers the music, the stream the daemon taps gets
  quieter. The sound matching compares the shape of the sound, not its level,
  so it should hold; this is not verified.

## Known limits

- **First listen:** a new song is not performed until it has played once from
  start to end and been analysed, a few minutes later.
- **Bluetooth and other lag after the player:** the match is made against the
  stream as the player sends it, so it cannot see lag a device adds later,
  until sync calibration is built.
- **Spotify audio analysis API:** believed closed to new apps, so all analysis
  is local. Not verified.

## Milestones

The simulator came first. It runs from a local audio file, or follows the
daemon.

1. **Simulated fish (done):** workspace, actuator model, 3D fish with its
   joints driven by hand from sliders.
2. **File playback (done):** play a local file, with the audio as the clock.
3. **Offline analysis (done):** the worker separates the parts and writes the
   cache; the simulator loads it for the open file.
4. **Choreography (first pass done):** sing while the voice is heard, dance
   to the drums the rest of the time, with each joint commanded early to
   cancel its lag. Still to do: tune it by eye and ear on real songs.
5. **Debug timeline (done):** the voices, kick and snare, beats, phrases and
   wanted versus simulated joint positions on a scrolling view. Still to do:
   sync calibration, as above: PipeWire's latency per output device, a
   microphone measurement to correct it, and a click-and-flash screen for
   the display.
6. **Rhythm and structure (done):** beats and bars, the drums read as
   groove, fills and entries, phrases found from where the mix changes, the
   dancing sized by each phrase's intensity, and half time where the song
   is fast.
7. **Parts and several fish (done):** every part of the song with its
   notable moments, lead and backing voices, automatic casting onto one to
   six fish, and dance figures shared between the dancers.
8. **Second listen (done):** the daemon follows the player, records a song
   the first time it is heard whole, has the worker analyse it, and on later
   listens finds the exact place from the sound and runs the show over its
   socket. It runs as a systemd user service, started from a launcher, with
   a tray icon to control it.
9. **Pushed song ID:** the daemon's socket takes the song from clients that
   already know what is playing.
10. **Lyrics:** phoneme-level mouth shapes from aligned lyrics.
11. **Eva integration:** a direct speech feed, so the fish can lip-sync Eva.
12. **Hardware:** what the choreography asks of each joint is measured (see
    Hardware). The software comes first, and none of it depends on the
    motors chosen:
    1. The rig in the protocol (done): a client's delay and limits replace its
       lead, and the show carries the strictest limits.
    2. The simulator sends its rig and models top speed, acceleration and
       delay (done).
    3. Fitted paths (done): the daemon fits each joint's path to the
       limits, so moves start early and land on time.
    4. The choreographer reads the limits (done): move lengths,
       joints that cannot move at once, and how long the head may be held
       out.
    5. The device output in the daemon and the `karpaoke-wire` crate,
       tested against a pretend device on a local UDP port.
    6. The firmware's core (buffer, interpolation, safety limiter,
       watchdog) as a `no_std` library tested on the host.

    Then the fish itself, with no bench motor first: a used fish costs
    about what the bench parts would, and only the fish has the spring,
    the gears and the stops that decide the hold. First its motors open
    loop through their own wires, measuring travel times and stall current,
    then a hall sensor at each joint and the control loop. A detailed DC
    motor model in the simulator was dropped: the control loop, the spring
    and the heat are the firmware's business, and the fish measures them
    better than a model with guessed numbers.

Extras, not needed now:

- Several lead singers taking turns at the lead.
- Judging the separation and the casting by ear on more songs, especially one
  with a real choir.

## Open questions

- Whether a magnet and a hall sensor fit at each pivot of the 1999 to 2005
  fish, the mouth's especially, and whether its motors run well closed loop
  or should stay open loop, or give way to servos in the same shell.
- How long the head may be held out: what current holds it against the
  spring, and how long the motor and its pinion take that. This sets
  `max_hold`, which the choreographer already keeps to.
- Whether Wi-Fi's odd long spike is rare enough on a home network, or the
  daemon should send further ahead.
- Whether the microphone measurement of the output delay is steady enough
  across rooms and volumes to keep one number per device.
