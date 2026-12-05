"""Analyse a song offline: split it into parts, find each part's notable
moments, and find the beat.

The result is one JSON file per song, keyed by the audio file's content, that
the simulator loads alongside the audio. Every part (vocals, drums, bass and
so on) is described the same way, so whatever turns the analysis into movement
does not need to know which instrument it is looking at.
"""

import argparse
import hashlib
import json
import os
import subprocess
import sys
import tempfile
import time
import wave
from dataclasses import dataclass
from pathlib import Path

import numpy as np

# Bump when the JSON layout or the meaning of a field changes.
FORMAT_VERSION = 4

# The sample rate and channel count Demucs works at. The song is decoded to
# this once and every step reads that copy.
SAMPLE_RATE = 44100
CHANNELS = 2

# Values per second in every level list, and the time grid events sit on.
ENVELOPE_RATE = 100

# Which Demucs model each stem is taken from. The four-stem model separates
# vocals, drums and bass best; only the six-stem model knows guitar and piano.
# "other" comes from the six-stem model so that it excludes those two.
STEM_MODELS = {
    "htdemucs": ("vocals", "drums", "bass"),
    "htdemucs_6s": ("guitar", "piano", "other"),
}

# The tool that splits the vocal stem into the lead voice and the voices
# behind it, and the model it uses. It runs in its own environment because
# its dependencies clash with the beat tracker's.
VOICE_SPLITTER = [
    "uvx",
    "--python",
    "3.12",
    "--with",
    "audioread",
    "--from",
    "audio-separator[cpu]==0.49.1",
    "audio-separator",
]
VOICE_SPLIT_MODEL = "UVR_MDXNET_KARA_2.onnx"
# The song has backing voices when what the split puts behind the lead is at
# least this loud against the lead. Below it, that is only the lead's echo.
MIN_BACKING_RATIO = 0.25

# The drum stem is split into these parts by where a hit's energy sits, in Hz.
# The kick is the only drum with much below 120 Hz. Between there and 250 Hz
# the kick's body and the snare's are about as loud as each other, so that
# stretch is left out as telling nothing.
DRUM_BANDS = {
    "kick": (30, 120),
    "snare": (250, 5000),
    "hihat": (7000, 16000),
}
# A hit's energy in a band is how far the band rises from its quietest in
# the frames just before the hit to its loudest in the frames just after. A
# kick's low end takes a few frames to swell after its click.
DRUM_RISE_FRAMES_BEFORE = 3
DRUM_RISE_FRAMES_AFTER = 5
# Kick and snare are measured against the same loud hit, so that a hit heard
# in both can be given to the louder. A loud hit is this percentile of the
# hits that are not faint, and a faint one is under this share of the
# loudest. The hi-hat, far quieter, is measured against its own.
DRUM_LOUD_PERCENTILE = 90
DRUM_FAINT_SHARE = 0.1
# A drum event is a hit of a band when its strength there, from 0 to 1
# against a loud hit, is at least this.
DRUM_HIT_THRESHOLD = 0.3
# Every drum spills into the other's band, so a kick or a snare is only
# heard where its band has at least this share of the other's energy. A
# snare puts next to nothing in the kick's band. A kick puts up to half as
# much in the snare's as in its own, more the boomier it is.
KICK_OVER_SNARE = 0.25
SNARE_OVER_KICK = 0.4

# A part is "present" when its share of the song's loudness is at least this.
# Stems of instruments that are not in the song come out as faint noise.
MIN_PRESENCE = 0.08

# A part's level is measured against its own loud passages, so 1.0 means
# "about as loud as this part gets". This percentile of the non-silent frames
# is that reference.
REFERENCE_PERCENTILE = 95
# Frames quieter than this, relative to the part's peak, are left out when
# finding the reference, so long silences do not drag it down.
SILENCE_FLOOR = 0.01

# A part becomes active when its level rises above START and stops when it
# falls below STOP. Two thresholds stop it flickering around one.
ACTIVE_START_LEVEL = 0.15
ACTIVE_STOP_LEVEL = 0.05
# Gaps shorter than this inside a part's playing are breaths or rests, not
# the end of a span.
SPAN_GAP_SECS = 1.5
# Shorter bursts are bleed from other instruments into the stem.
MIN_SPAN_SECS = 0.3

# Two events closer than this count as one.
MIN_EVENT_SPACING_SECS = 0.08
# An event must stand this far above the average of the second around it.
EVENT_THRESHOLD = 0.08
# An event after a silence this long, or longer, is as notable as an entry
# gets.
ENTRY_GAP_SECS = 2.0

FFT_SIZE = 2048


@dataclass
class Event:
    """One notable moment in a part: a note, a syllable or a hit starting."""

    time: float
    # How sharp the onset is, from 0 to 1 against the part's sharpest.
    strength: float
    # How much it stands out, from 0 to 1: a sharp, loud onset after a silence
    # scores highest.
    salience: float


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("audio", type=Path, help="audio file to analyse")
    parser.add_argument(
        "--out",
        type=Path,
        help="where to write the analysis (default: the cache directory)",
    )
    parser.add_argument(
        "--stems",
        action="store_true",
        help="keep every stem as a WAV file next to the analysis, to listen to, "
        "and start from the kept stems if they are already there",
    )
    parser.add_argument(
        "--no-voice-split",
        action="store_true",
        help="do not try to tell the lead voice from the backing voices",
    )
    args = parser.parse_args()

    out = args.out or cache_dir(args.audio) / "analysis.json"
    out.parent.mkdir(parents=True, exist_ok=True)

    rate = SAMPLE_RATE
    mix = decode(args.audio, rate, CHANNELS)
    duration = mix.shape[0] / rate

    started = time.monotonic()
    kept = load_stems(out.parent, len(mix)) if args.stems else None
    if kept is None:
        stems = separate(mix, rate)
        report(f"Separated {duration:.0f} s of audio in {elapsed(started)} s.")
    else:
        stems = kept
        report("Starting from the stems kept by an earlier run.")

    started = time.monotonic()
    beat_times, downbeat_times = beats(mix, rate)
    report(f"Found {len(beat_times)} beats in {elapsed(started)} s.")

    started = time.monotonic()
    parts = {name: describe(stem, mix, rate) for name, stem in stems.items()}
    parts.update(drum_parts(stems["drums"], parts["drums"], rate))
    report(f"Described {len(parts)} parts in {elapsed(started)} s.")

    voices = {}
    if parts["vocals"]["events"] and not args.no_voice_split:
        started = time.monotonic()
        voices = split_voices(stems["vocals"], rate, cache_root() / "models")
        if voices:
            report(f"Split the voices in {elapsed(started)} s.")
            parts.update(voice_parts(voices, mix, rate))

    for name, part in parts.items():
        state = "present" if part["presence"] >= MIN_PRESENCE else "absent"
        report(
            f"  {name:8} {state:8} share {part['presence']:.2f}, "
            f"{len(part['spans'])} spans, {len(part['events'])} events"
        )

    analysis = {
        "version": FORMAT_VERSION,
        "file": args.audio.name,
        "duration": round(duration, 3),
        "envelope_rate": ENVELOPE_RATE,
        "beats": {
            "times": [round(t, 3) for t in beat_times],
            "downbeats": [round(t, 3) for t in downbeat_times],
        },
        "parts": parts,
    }
    out.write_text(json.dumps(analysis, separators=(",", ":")))
    report(f"Wrote {out}")

    if args.stems:
        # Stems read back from disk are left as they are: writing them again
        # would round them a second time.
        to_keep = voices if kept is not None else stems | voices
        for name, stem in to_keep.items():
            path = out.parent / f"{name}.wav"
            write_wav(path, stem, rate)
            report(f"Wrote {path}")


def report(message: str) -> None:
    print(message, file=sys.stderr)


def elapsed(started: float) -> str:
    return f"{time.monotonic() - started:.0f}"


def cache_dir(audio: Path) -> Path:
    """The directory holding everything derived from this audio file.

    Keyed by content, so renaming or moving the file keeps its analysis and
    editing it does not reuse a stale one.
    """
    digest = hashlib.sha256(audio.read_bytes()).hexdigest()
    return cache_root() / digest


def cache_root() -> Path:
    base = Path(os.environ.get("XDG_CACHE_HOME") or Path.home() / ".cache")
    return base / "karpaoke"


def decode(audio: Path, rate: int, channels: int) -> np.ndarray:
    """Decode any audio file with ffmpeg. Returns (frames, channels)."""
    command = ["ffmpeg", "-v", "error", "-i", str(audio), "-vn"]
    command += ["-ar", str(rate), "-ac", str(channels), "-f", "f32le", "-"]
    raw = subprocess.run(command, check=True, capture_output=True).stdout
    return np.frombuffer(raw, dtype=np.float32).reshape(-1, channels).copy()


def separate(mix: np.ndarray, rate: int) -> dict[str, np.ndarray]:
    """Split the song into stems with Demucs.

    `mix` and each returned stem are shaped (frames, channels).
    """
    # Imported here so --help does not wait for PyTorch to load.
    import torch
    from demucs.apply import apply_model
    from demucs.pretrained import get_model

    # Demucs expects the mix scaled to zero mean and unit variance.
    signal = torch.from_numpy(mix.T)
    reference = signal.mean(0)
    mean, std = reference.mean(), reference.std()
    scaled = ((signal - mean) / std)[None]

    stems = {}
    for model_name, wanted in STEM_MODELS.items():
        model = get_model(model_name)
        model.eval()
        if (model.samplerate, model.audio_channels) != (rate, mix.shape[1]):
            raise ValueError("the song was not decoded to the format Demucs expects")
        # Demucs shifts the audio by a random amount before separating it. A
        # fixed seed makes the same file give the same analysis every time.
        torch.manual_seed(0)
        with torch.no_grad():
            separated = apply_model(model, scaled, device="cpu", progress=True)[0]
        separated = separated * std + mean
        for name, stem in zip(model.sources, separated, strict=True):
            if name in wanted:
                stems[name] = stem.T.contiguous().numpy()
    return stems


def load_stems(directory: Path, frames: int) -> dict[str, np.ndarray] | None:
    """The stems an earlier run kept in `directory`, if all of them are there
    and they are as long as the song.
    """
    stems = {}
    for names in STEM_MODELS.values():
        for name in names:
            path = directory / f"{name}.wav"
            if not path.exists():
                return None
            stems[name] = read_wav(path)
            if stems[name].shape != (frames, CHANNELS):
                return None
    return stems


def split_voices(vocals: np.ndarray, rate: int, models: Path) -> dict[str, np.ndarray]:
    """Split the vocal stem into the lead voice and the voices behind it.

    Returns "lead" and "backing", each shaped like `vocals`, or nothing if
    the splitter could not be run: the analysis is still good without them.
    """
    with tempfile.TemporaryDirectory() as scratch:
        source = Path(scratch) / "vocals.wav"
        write_wav(source, vocals, rate)
        command = [*VOICE_SPLITTER, str(source), "--model_filename", VOICE_SPLIT_MODEL]
        command += ["--model_file_dir", str(models), "--output_dir", scratch]
        command += ["--output_format", "WAV"]
        try:
            subprocess.run(command, check=True, capture_output=True, text=True)
        except FileNotFoundError:
            report("Not splitting the voices: uvx is not installed.")
            return {}
        except subprocess.CalledProcessError as error:
            last_line = (error.stderr.strip().splitlines() or ["no output"])[-1]
            report(f"Not splitting the voices: the splitter failed ({last_line}).")
            return {}

        # The model was made to strip the lead voice out of a karaoke track,
        # so it calls the lead "Vocals" and everything else "Instrumental".
        voices = {}
        for name, label in (("lead", "(Vocals)"), ("backing", "(Instrumental)")):
            found = [path for path in Path(scratch).glob("*.wav") if label in path.name]
            if len(found) != 1:
                report(f"Not splitting the voices: the splitter wrote no {label} file.")
                return {}
            voice = read_wav(found[0])
            if voice.shape[1] != vocals.shape[1]:
                report("Not splitting the voices: the splitter changed the channels.")
                return {}
            # Same length as every other stem, so their frames line up.
            fitted = np.zeros_like(vocals)
            count = min(len(voice), len(vocals))
            fitted[:count] = voice[:count]
            voices[name] = fitted
        return voices


def voice_parts(voices: dict[str, np.ndarray], mix: np.ndarray, rate: int) -> dict[str, dict]:
    """Describe the lead and backing voices, if the song has both.

    A song with one voice keeps it whole, as "vocals": what the split puts
    behind a lone singer is their own reverb and doubled takes.
    """
    lead, backing = (loudness_share(voices[name], mix) for name in ("lead", "backing"))
    if lead <= 0 or backing / lead < MIN_BACKING_RATIO:
        return {"lead": absent_part(0.0), "backing": absent_part(0.0)}
    return {name: describe(voice, mix, rate) for name, voice in voices.items()}


def beats(mix: np.ndarray, rate: int) -> tuple[list[float], list[float]]:
    """Find the beats and the downbeats (the first beat of each bar), in
    seconds, with the Beat This model.
    """
    from beat_this.inference import Audio2Beats

    tracker = Audio2Beats(checkpoint_path="final0", device="cpu", dbn=False)
    beat_times, downbeat_times = tracker(mix, rate)
    return [float(t) for t in beat_times], [float(t) for t in downbeat_times]


def describe(stem: np.ndarray, mix: np.ndarray, rate: int) -> dict:
    """Everything the analysis says about one part."""
    presence = loudness_share(stem, mix)
    if presence < MIN_PRESENCE:
        # Not in the song. What the stem holds is separation noise, and
        # describing it would invent events.
        return absent_part(presence)

    part_level = level(stem, rate)
    events = find_events(onset_curve(spectrogram(stem)), part_level)
    return {
        "presence": round(presence, 3),
        "level": rounded(part_level),
        "spans": [[round(a, 2), round(b, 2)] for a, b in spans(part_level)],
        "events": events_json(events),
    }


def absent_part(presence: float) -> dict:
    """A part that is not in the song, however faintly its stem sounds."""
    return {"presence": round(presence, 3), "level": [], "spans": [], "events": []}


def drum_parts(drums: np.ndarray, whole: dict, rate: int) -> dict[str, dict]:
    """Split the drum part's events into kick, snare and hi-hat.

    Each event is given to the drums whose bands rise at that moment. A kick
    and a snare struck together count for both, with strengths on the same
    scale, so whoever reads them can tell which was louder.
    """
    names = list(DRUM_BANDS)
    events = [Event(**event) for event in whole["events"]]
    by_band: dict[str, list[Event]] = {name: [] for name in names}
    if events:
        spec = spectrogram(drums)
        bin_hz = rate / FFT_SIZE
        frames = [round(event.time * ENVELOPE_RATE) for event in events]
        rises = {}
        for name, (low, high) in DRUM_BANDS.items():
            band = spec[:, int(low / bin_hz) : int(high / bin_hz) + 1].astype(np.float64)
            energy = (band**2).sum(axis=1)
            rises[name] = np.array(
                [
                    energy[frame : frame + DRUM_RISE_FRAMES_AFTER + 1].max(initial=0.0)
                    - energy[max(frame - DRUM_RISE_FRAMES_BEFORE, 0) : frame + 1].min(initial=0.0)
                    for frame in frames
                ]
            ).clip(min=0.0)

        kick, snare, hihat = rises["kick"], rises["snare"], rises["hihat"]
        loud = loud_hit(np.maximum(kick, snare))
        heard = {
            "kick": (kick, loud, kick >= KICK_OVER_SNARE * snare),
            "snare": (snare, loud, snare >= SNARE_OVER_KICK * kick),
            "hihat": (hihat, loud_hit(hihat), np.ones(len(events), dtype=bool)),
        }
        for name, (rise, reference, clear) in heard.items():
            if reference <= 0:
                continue
            # Energy to loudness, so a hit half as loud is half as strong.
            strengths = np.sqrt(np.minimum(rise / reference, 1.0))
            for event, strength, is_clear in zip(events, strengths, clear, strict=True):
                if is_clear and strength >= DRUM_HIT_THRESHOLD:
                    by_band[name].append(Event(event.time, float(strength), 0.0))

    parts = {}
    for name in names:
        scored = score(by_band[name], level=None)
        parts[name] = {
            # A drum band has no stem of its own to weigh; it is as present
            # as the drums are, if it has any hits at all.
            "presence": whole["presence"] if scored else 0.0,
            "level": [],
            "spans": whole["spans"] if scored else [],
            "events": events_json(scored),
        }
    return parts


def loud_hit(rises: np.ndarray) -> float:
    """The rise of a loud hit among `rises`, leaving the faint ones out."""
    if rises.size == 0 or rises.max() <= 0:
        return 0.0
    clear = rises[rises >= DRUM_FAINT_SHARE * rises.max()]
    return float(np.percentile(clear, DRUM_LOUD_PERCENTILE))


def loudness_share(stem: np.ndarray, mix: np.ndarray) -> float:
    """How loud a stem is against the whole song, from 0 to about 1."""
    mix_loudness = float(np.sqrt(np.mean(mix.astype(np.float64) ** 2)))
    if mix_loudness <= 0:
        return 0.0
    return float(np.sqrt(np.mean(stem.astype(np.float64) ** 2))) / mix_loudness


def rms(stem: np.ndarray, rate: int, window_secs: float) -> np.ndarray:
    """Loudness of a stem, ENVELOPE_RATE times a second.

    Value `i` is the root mean square of a window centred on `i /
    ENVELOPE_RATE` seconds.
    """
    mono = stem.mean(axis=1).astype(np.float64)
    hop = rate / ENVELOPE_RATE
    half = int(window_secs * rate / 2)
    count = int(len(mono) / hop)
    centres = (np.arange(count) * hop).astype(int)

    # Sum of squares over any window is a difference of two running totals.
    totals = np.concatenate([[0.0], np.cumsum(mono**2)])
    starts = np.clip(centres - half, 0, len(mono))
    ends = np.clip(centres + half, 0, len(mono))
    return np.sqrt((totals[ends] - totals[starts]) / np.maximum(ends - starts, 1))


def level(stem: np.ndarray, rate: int) -> np.ndarray:
    """A stem's loudness scaled so 1.0 is about as loud as the stem gets."""
    loudness = rms(stem, rate, window_secs=0.03)
    audible = loudness[loudness > loudness.max() * SILENCE_FLOOR]
    if audible.size == 0:
        return np.zeros_like(loudness)
    return loudness / np.percentile(audible, REFERENCE_PERCENTILE)


def spans(part_level: np.ndarray) -> list[tuple[float, float]]:
    """Stretches where the part is playing, as (start, end) in seconds."""
    notes = []
    start = None
    for i, value in enumerate(part_level):
        if start is None and value >= ACTIVE_START_LEVEL:
            start = i
        elif start is not None and value < ACTIVE_STOP_LEVEL:
            notes.append((start / ENVELOPE_RATE, i / ENVELOPE_RATE))
            start = None
    if start is not None:
        notes.append((start / ENVELOPE_RATE, len(part_level) / ENVELOPE_RATE))

    merged: list[tuple[float, float]] = []
    for begin, end in notes:
        if merged and begin - merged[-1][1] < SPAN_GAP_SECS:
            merged[-1] = (merged[-1][0], end)
        else:
            merged.append((begin, end))
    return [(a, b) for a, b in merged if b - a >= MIN_SPAN_SECS]


def spectrogram(stem: np.ndarray) -> np.ndarray:
    """How loud each frequency is over time, shaped (frames, frequencies),
    with one frame per envelope value.
    """
    mono = stem.mean(axis=1).astype(np.float32)
    hop = SAMPLE_RATE // ENVELOPE_RATE
    count = len(mono) // hop
    # Centre each window on its frame's moment.
    padded = np.pad(mono, (FFT_SIZE // 2, FFT_SIZE))
    window = np.hanning(FFT_SIZE).astype(np.float32)
    spec = np.empty((count, FFT_SIZE // 2 + 1), dtype=np.float32)
    # In blocks, so the windowed copy of the song stays small.
    block = 2000
    for first in range(0, count, block):
        starts = np.arange(first, min(first + block, count)) * hop
        frames = padded[starts[:, None] + np.arange(FFT_SIZE)[None, :]] * window
        spec[first : first + len(starts)] = np.abs(np.fft.rfft(frames, axis=1))
    return spec


def onset_curve(spec: np.ndarray) -> np.ndarray:
    """How much new sound starts in each frame.

    New energy is counted on a compressed scale, so a quiet note starting
    counts for about as much as a loud one.
    """
    if spec.size == 0 or spec.max() <= 0:
        return np.zeros(spec.shape[0])
    compressed = np.log1p(100 * spec / spec.max())
    rise = np.maximum(np.diff(compressed, axis=0, prepend=compressed[:1]), 0)
    curve = rise.sum(axis=1).astype(np.float64)
    top = np.percentile(curve, 99)
    return curve / top if top > 0 else curve


def find_events(curve: np.ndarray, part_level: np.ndarray | None) -> list[Event]:
    """Pick the moments where new sound stands out from what surrounds it."""
    spacing = int(MIN_EVENT_SPACING_SECS * ENVELOPE_RATE)
    # The average over the surrounding second: an event must stand out from
    # it, so a dense passage does not turn into an event on every frame.
    recent = np.convolve(curve, np.ones(ENVELOPE_RATE) / ENVELOPE_RATE, mode="same")
    found: list[int] = []
    for i in range(len(curve)):
        window = curve[max(0, i - spacing) : i + spacing + 1]
        stands_out = curve[i] == window.max() and curve[i] > recent[i] + EVENT_THRESHOLD
        if stands_out and (not found or i - found[-1] >= spacing):
            found.append(i)
    if not found:
        return []

    sharpest = np.percentile(curve[found], REFERENCE_PERCENTILE)
    events = [Event(i / ENVELOPE_RATE, float(min(curve[i] / sharpest, 1.0)), 0.0) for i in found]
    return score(events, part_level)


def score(events: list[Event], level: np.ndarray | None) -> list[Event]:
    """Fill in each event's salience: how much it stands out.

    Half comes from how sharp the onset is, the rest from how long the part
    was quiet before it and how loud the part is just after it.
    """
    scored = []
    previous = None
    for event in events:
        gap = ENTRY_GAP_SECS if previous is None else event.time - previous
        entry = min(gap / ENTRY_GAP_SECS, 1.0)
        if level is None:
            loud = event.strength
        else:
            # The loudest the part gets in the tenth of a second it starts.
            frame = int(event.time * ENVELOPE_RATE)
            after = level[frame : frame + ENVELOPE_RATE // 10]
            loud = float(min(after.max(), 1.0)) if after.size else 0.0
        salience = 0.5 * event.strength + 0.3 * entry + 0.2 * loud
        scored.append(Event(event.time, event.strength, salience))
        previous = event.time
    return scored


def events_json(events: list[Event]) -> list[dict]:
    return [
        {
            "time": round(event.time, 3),
            "strength": round(event.strength, 3),
            "salience": round(event.salience, 3),
        }
        for event in events
    ]


def rounded(values: np.ndarray) -> list[float]:
    return [round(float(v), 3) for v in values]


def read_wav(path: Path) -> np.ndarray:
    """A 16-bit WAV file, shaped (frames, channels)."""
    with wave.open(str(path), "rb") as source:
        if source.getsampwidth() != 2:
            raise ValueError(f"{path} is not a 16-bit WAV file")
        raw = source.readframes(source.getnframes())
        pcm = np.frombuffer(raw, dtype="<i2").reshape(-1, source.getnchannels())
    return pcm.astype(np.float32) / 32768


def write_wav(path: Path, stem: np.ndarray, rate: int) -> None:
    # The same scale `read_wav` divides by, so a stem comes back as it went.
    pcm = np.clip(np.round(stem * 32768), -32768, 32767).astype("<i2")
    with wave.open(str(path), "wb") as out:
        out.setnchannels(stem.shape[1])
        out.setsampwidth(2)
        out.setframerate(rate)
        out.writeframes(pcm.tobytes())


if __name__ == "__main__":
    main()
