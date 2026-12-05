//! What the choreography asks of each joint, to choose hardware by.
//!
//! Plays every cached analysis through the choreographer at the daemon's
//! 10 ms step and reports, per joint: how big the moves are and how long
//! each has before the target turns back, how long a joint is held away
//! from rest, how often the head and tail of one fish are out at once, and
//! how much of each move a joint with a given top speed and acceleration
//! would make: commanded on time; with its path fitted to its limits as
//! the daemon does; and fitted, with the choreographer also knowing the
//! limits, so that it holds each move long enough for the motor.
//!
//! ```text
//! cargo run --release -p karpaoke-choreography --example demands -- [--fish N] [analysis.json ...]
//! ```
//!
//! With no files it reads every analysis under `~/.cache/karpaoke`.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::{env, fs};

use karpaoke_choreography::{Analysis, Choreographer};
use karpaoke_core::{Joint, JointLimits, Limits};

/// The daemon's step, in seconds.
const STEP: f32 = 0.01;
/// The follower is advanced this many times per step.
const SUBSTEPS: usize = 10;
/// A change smaller than this is not a move.
const DEADBAND: f32 = 0.1;
/// Within this of an extreme, the target is still held there.
const HELD: f32 = 0.02;
/// Further from rest than this, a joint is out.
const OUT: f32 = 0.2;
/// Further from rest than this, a joint is held hard: what heats a DC motor
/// pushing against its return spring.
const HARD: f32 = 0.5;

/// Top speeds to try, in full travels a second. 6.7 is the simulator's
/// default servo, which crosses its travel in 0.15 s.
const SPEEDS: [f32; 5] = [2.0, 4.0, 6.7, 10.0, 15.0];
/// Accelerations to try, in full travels a second squared. The last stands
/// for a servo, which reaches its top speed almost at once.
const ACCELS: [f32; 5] = [25.0, 50.0, 100.0, 200.0, 10_000.0];

fn main() {
    let (fish, files) = arguments();
    let songs: Vec<Song> = files
        .iter()
        .filter_map(|path| Song::play(path, fish))
        .collect();
    if songs.is_empty() {
        eprintln!("No analyses to read.");
        std::process::exit(1);
    }
    print!("{}", report(&songs, fish));
}

/// The fish count and the analyses to read.
fn arguments() -> (usize, Vec<PathBuf>) {
    let mut fish = 3;
    let mut files = Vec::new();
    let mut args = env::args().skip(1);
    while let Some(arg) = args.next() {
        if arg == "--fish" {
            fish = args
                .next()
                .and_then(|n| n.parse().ok())
                .filter(|&n| n > 0)
                .unwrap_or_else(|| {
                    eprintln!("--fish takes a number of fish");
                    std::process::exit(2);
                });
        } else {
            files.push(PathBuf::from(arg));
        }
    }
    if files.is_empty() {
        files = cached_analyses();
    }
    (fish, files)
}

/// Every `analysis.json` up to two folders deep in the cache.
fn cached_analyses() -> Vec<PathBuf> {
    let cache = env::var_os("XDG_CACHE_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .map_or_default(|cache| cache.join("karpaoke"));
    let mut found = Vec::new();
    let mut folders = vec![(cache, 0)];
    while let Some((folder, depth)) = folders.pop() {
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for path in entries.flatten().map(|entry| entry.path()) {
            if path.is_dir() && depth < 2 {
                folders.push((path, depth + 1));
            } else if path.file_name().is_some_and(|name| name == "analysis.json") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

/// One song played through the choreographer.
struct Song {
    title: String,
    duration: f32,
    analysis: Analysis,
    /// For each fish, for each joint, the target at every step.
    targets: Vec<[Vec<f32>; Joint::COUNT]>,
}

impl Song {
    fn play(path: &Path, fish: usize) -> Option<Self> {
        let analysis = fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|json| Analysis::from_json(&json));
        let analysis = match analysis {
            Ok(analysis) => analysis,
            Err(e) => {
                eprintln!("Skipping {}: {e}", path.display());
                return None;
            }
        };
        let duration = analysis.duration;
        let mut choreographer = Choreographer::new(analysis.clone(), fish);
        let steps = (duration / STEP) as usize;
        let targets = (0..fish)
            .map(|f| {
                Joint::ALL.map(|joint| {
                    (0..steps)
                        .map(|i| choreographer.target(f, joint, i as f32 * STEP))
                        .collect()
                })
            })
            .collect();
        Some(Self {
            title: title(path),
            duration,
            analysis,
            targets,
        })
    }

    /// Each fish's targets for `joint` with the choreographer knowing that
    /// every joint moves within `limits`.
    fn targets_within(&self, joint: Joint, limits: JointLimits) -> Vec<Vec<f32>> {
        let mut choreographer = Choreographer::new(self.analysis.clone(), self.targets.len());
        choreographer.limits = Some(Limits {
            joints: [limits; Joint::COUNT],
            exclusive: Vec::new(),
        });
        let steps = self.targets.first().map_or(0, |fish| fish[0].len());
        (0..self.targets.len())
            .map(|fish| {
                (0..steps)
                    .map(|i| choreographer.target(fish, joint, i as f32 * STEP))
                    .collect()
            })
            .collect()
    }
}

/// The song's title and artist from the `track.json` beside the analysis,
/// or the folder's name.
fn title(path: &Path) -> String {
    let folder = path.parent().unwrap_or(path);
    let track = fs::read_to_string(folder.join("track.json"))
        .ok()
        .and_then(|json| serde_json::from_str::<serde_json::Value>(&json).ok());
    let field = |name| {
        track
            .as_ref()
            .and_then(|track| track.get(name))
            .and_then(serde_json::Value::as_str)
            .map(str::to_owned)
    };
    match (field("title"), field("artist")) {
        (Some(title), Some(artist)) => format!("{title} – {artist}"),
        (Some(title), None) => title,
        _ => {
            let name = folder.file_name().unwrap_or_default().to_string_lossy();
            format!("file {}", &name[..name.len().min(12)])
        }
    }
}

/// A place where the target stops going one way: the extreme it reached,
/// and the first and last steps it is held there.
#[derive(Clone, Copy, Debug)]
struct Turn {
    value: f32,
    first: usize,
    last: usize,
}

/// The turning points of `targets`, ignoring changes under [`DEADBAND`].
fn turns(targets: &[f32]) -> Vec<Turn> {
    let Some(&start) = targets.first() else {
        return Vec::new();
    };
    let mut turns = Vec::new();
    let mut extreme = Turn {
        value: start,
        first: 0,
        last: 0,
    };
    let mut direction = 0.0_f32;
    for (i, &x) in targets.iter().enumerate().skip(1) {
        let ahead = (x - extreme.value) * direction;
        let new = Turn {
            value: x,
            first: i,
            last: i,
        };
        if direction == 0.0 {
            if (x - extreme.value).abs() > DEADBAND {
                turns.push(extreme);
                direction = (x - extreme.value).signum();
                extreme = new;
            } else if (x - extreme.value).abs() <= HELD {
                extreme.last = i;
            }
        } else if ahead > HELD {
            extreme = new;
        } else if ahead >= -HELD {
            extreme.last = i;
        } else if -ahead > DEADBAND {
            turns.push(extreme);
            direction = -direction;
            extreme = new;
        }
    }
    turns.push(extreme);
    turns
}

/// One move from a turning point to the next.
#[derive(Clone, Copy, Debug)]
struct Move {
    from: Turn,
    to: Turn,
}

impl Move {
    fn size(self) -> f32 {
        (self.to.value - self.from.value).abs()
    }

    /// Seconds from the target leaving `from` to it leaving `to`: all the
    /// time the joint has to make the move before it is asked back.
    fn window(self) -> f32 {
        (self.to.last + 1 - self.from.last) as f32 * STEP
    }

    /// The average speed the move needs, in travels a second, with any
    /// acceleration.
    fn speed(self) -> f32 {
        self.size() / self.window()
    }

    /// The acceleration the move needs, in travels a second squared, with
    /// any top speed: from rest, covering the size in the window.
    fn accel(self) -> f32 {
        2.0 * self.size() / (self.window() * self.window())
    }
}

fn moves(targets: &[f32]) -> Vec<Move> {
    turns(targets)
        .windows(2)
        .map(|pair| Move {
            from: pair[0],
            to: pair[1],
        })
        .collect()
}

fn limits(max_speed: f32, max_accel: f32) -> JointLimits {
    JointLimits {
        max_speed,
        max_accel,
        max_hold: None,
    }
}

/// Where a joint with `limits` is at each step, chasing `targets` as fast as
/// it can without overshooting. It is commanded on time; its delay is left
/// to the lead.
fn follow(targets: &[f32], limits: &JointLimits) -> Vec<f32> {
    let dt = STEP / SUBSTEPS as f32;
    let mut position = targets.first().copied().unwrap_or_default();
    let mut velocity = 0.0_f32;
    targets
        .iter()
        .map(|&target| {
            for _ in 0..SUBSTEPS {
                (position, velocity) =
                    karpaoke_actuator::chase(position, velocity, target, limits, dt);
            }
            position
        })
        .collect()
}

/// How much of `step`'s size the joint at `positions` covers before the
/// target turns back, from 0.0 to 1.0, and how many seconds after the
/// target arrives it gets within a tenth of the way, if it does.
fn made(step: Move, positions: &[f32]) -> (f32, Option<f32>) {
    let way = (step.to.value - step.from.value).signum();
    let end = (step.to.last + 1).min(positions.len());
    let progress = |i: usize| (positions[i] - step.from.value) * way / step.size();
    let share = (step.from.last..end)
        .map(progress)
        .fold(0.0_f32, f32::max)
        .clamp(0.0, 1.0);
    let late = (step.to.first..end)
        .find(|&i| progress(i) >= 0.9)
        .map(|i| (i - step.to.first) as f32 * STEP);
    (share, late)
}

/// The value `share` of the way up `values`, which must be sorted.
fn percentile(values: &[f32], share: f32) -> f32 {
    if values.is_empty() {
        return f32::NAN;
    }
    values[((values.len() - 1) as f32 * share).round() as usize]
}

fn sorted(mut values: Vec<f32>) -> Vec<f32> {
    values.sort_by(f32::total_cmp);
    values
}

/// The longest stretch, in seconds, that `targets` stays above `level`.
fn longest_above(targets: &[f32], level: f32) -> f32 {
    let mut longest = 0;
    let mut run = 0;
    for &x in targets {
        run = if x > level { run + 1 } else { 0 };
        longest = longest.max(run);
    }
    longest as f32 * STEP
}

fn report(songs: &[Song], fish: usize) -> String {
    let mut out = String::new();
    let minutes: f32 = songs.iter().map(|song| song.duration).sum::<f32>() / 60.0;
    let _ = writeln!(
        out,
        "{} songs, {minutes:.0} minutes, {fish} fish, {:.0} ms steps\n",
        songs.len(),
        STEP * 1000.0
    );
    songs_table(&mut out, songs);
    moves_table(&mut out, songs);
    holds_table(&mut out, songs);
    together_table(&mut out, songs);
    for joint in Joint::ALL {
        rig_table(&mut out, songs, joint);
    }
    out
}

/// Every move of `joint`, of every fish in every song.
fn all_moves(songs: &[Song], joint: Joint) -> Vec<Move> {
    songs
        .iter()
        .flat_map(|song| &song.targets)
        .flat_map(|fish| moves(&fish[joint.index()]))
        .collect()
}

fn songs_table(out: &mut String, songs: &[Song]) {
    let _ = writeln!(out, "Moves a minute, per fish");
    let _ = writeln!(
        out,
        "{:<44} {:>6} {:>6} {:>6}",
        "song", "mouth", "head", "tail"
    );
    for song in songs {
        let per_minute = |joint: Joint| {
            let count: usize = song
                .targets
                .iter()
                .map(|f| moves(&f[joint.index()]).len())
                .sum();
            count as f32 / song.targets.len() as f32 / (song.duration / 60.0)
        };
        let mut title = song.title.clone();
        if title.chars().count() > 44 {
            title = title.chars().take(43).collect::<String>() + "…";
        }
        let _ = writeln!(
            out,
            "{title:<44} {:>6.0} {:>6.0} {:>6.0}",
            per_minute(Joint::Mouth),
            per_minute(Joint::Head),
            per_minute(Joint::Tail)
        );
    }
    let _ = writeln!(out);
}

fn moves_table(out: &mut String, songs: &[Song]) {
    let _ = writeln!(
        out,
        "Moves: size (travel), window before the target turns back (ms), and what\n\
         that needs: speed with any acceleration (travels/s), acceleration with\n\
         any speed (travels/s²). p50 / p90 / p99 over all moves; windows p50 / p10 / p1."
    );
    let _ = writeln!(
        out,
        "{:<6} {:>7} {:>16} {:>16} {:>16} {:>18}",
        "joint", "moves", "size", "window", "speed", "accel"
    );
    for joint in Joint::ALL {
        let all = all_moves(songs, joint);
        let size = sorted(all.iter().map(|m| m.size()).collect());
        let window = sorted(all.iter().map(|m| m.window() * 1000.0).collect());
        let speed = sorted(all.iter().map(|m| m.speed()).collect());
        let accel = sorted(all.iter().map(|m| m.accel()).collect());
        let high = |v: &[f32], digits: usize| {
            format!(
                "{:.d$}/{:.d$}/{:.d$}",
                percentile(v, 0.5),
                percentile(v, 0.9),
                percentile(v, 0.99),
                d = digits
            )
        };
        let low = format!(
            "{:.0}/{:.0}/{:.0}",
            percentile(&window, 0.5),
            percentile(&window, 0.1),
            percentile(&window, 0.01)
        );
        let _ = writeln!(
            out,
            "{:<6} {:>7} {:>16} {:>16} {:>16} {:>18}",
            joint.name(),
            all.len(),
            high(&size, 2),
            low,
            high(&speed, 1),
            high(&accel, 0)
        );
    }
    let _ = writeln!(out);
}

fn holds_table(out: &mut String, songs: &[Song]) {
    let _ = writeln!(
        out,
        "Holding: share of the time out past {OUT} and past {HARD}, and the longest\n\
         stretch past {HARD} (s): median over fish and songs, and the worst."
    );
    let _ = writeln!(
        out,
        "{:<6} {:>8} {:>8} {:>14} {:>8}",
        "joint", "out", "hard", "longest p50", "worst"
    );
    for joint in Joint::ALL {
        let series: Vec<&[f32]> = songs
            .iter()
            .flat_map(|song| &song.targets)
            .map(|fish| fish[joint.index()].as_slice())
            .collect();
        let samples: usize = series.iter().map(|s| s.len()).sum();
        let share = |level: f32| {
            let count: usize = series
                .iter()
                .map(|s| s.iter().filter(|&&x| x > level).count())
                .sum();
            count as f32 / samples as f32 * 100.0
        };
        let longest = sorted(series.iter().map(|s| longest_above(s, HARD)).collect());
        let _ = writeln!(
            out,
            "{:<6} {:>7.0}% {:>7.0}% {:>14.1} {:>8.1}",
            joint.name(),
            share(OUT),
            share(HARD),
            percentile(&longest, 0.5),
            longest.last().copied().unwrap_or_default()
        );
    }
    let _ = writeln!(out);
}

fn together_table(out: &mut String, songs: &[Song]) {
    let mut both = 0;
    let mut samples = 0;
    let (mut tail_moves, mut tail_with_head) = (0, 0);
    let (mut head_moves, mut head_with_tail) = (0, 0);
    for fish in songs.iter().flat_map(|song| &song.targets) {
        let head = &fish[Joint::Head.index()];
        let tail = &fish[Joint::Tail.index()];
        samples += head.len();
        both += head
            .iter()
            .zip(tail)
            .filter(|&(&h, &t)| h > OUT && t > OUT)
            .count();
        for step in moves(tail) {
            tail_moves += 1;
            tail_with_head += usize::from(head[step.to.first] > OUT);
        }
        for step in moves(head) {
            head_moves += 1;
            head_with_tail += usize::from(tail[step.to.first] > OUT);
        }
    }
    let percent = |part: usize, whole: usize| part as f32 / whole.max(1) as f32 * 100.0;
    let _ = writeln!(
        out,
        "Head and tail of one fish (one motor for both can do only one at a time):\n\
         \x20 both out past {OUT}: {:.0}% of the time\n\
         \x20 tail moves made with the head out: {:.0}% of {tail_moves}\n\
         \x20 head moves made with the tail out: {:.0}% of {head_moves}\n",
        percent(both, samples),
        percent(tail_with_head, tail_moves),
        percent(head_with_tail, head_moves),
    );
}

fn rig_table(out: &mut String, songs: &[Song], joint: Joint) {
    let _ = writeln!(
        out,
        "{}: average share of each move made: commanded on time / fitted to\n\
         the limits / fitted, with the choreography knowing the limits; and\n\
         the median time after the target arrives that the joint commanded\n\
         on time gets within a tenth (fitted, it is there on time).\n\
         Rows: top speed (travels/s); columns: acceleration (travels/s²).",
        joint.name()
    );
    let _ = write!(out, "{:>8}", "");
    for accel in ACCELS {
        let label = if accel >= 10_000.0 {
            "servo".to_owned()
        } else {
            format!("{accel:.0}")
        };
        let _ = write!(out, " {label:>19}");
    }
    let _ = writeln!(out);
    for speed in SPEEDS {
        let _ = write!(out, "{speed:>8.1}");
        for accel in ACCELS {
            let cell = rig_cell(songs, joint, limits(speed, accel));
            let _ = write!(out, " {cell}");
        }
        let _ = writeln!(out);
    }
    let _ = writeln!(out);
}

/// One cell of [`rig_table`], worked out song by song on every core.
fn rig_cell(songs: &[Song], joint: Joint, limits: JointLimits) -> String {
    let per_song: Vec<[Vec<f32>; 4]> = std::thread::scope(|scope| {
        let handles: Vec<_> = songs
            .iter()
            .map(|song| scope.spawn(move || song_shares(song, joint, limits)))
            .collect();
        handles
            .into_iter()
            .map(|handle| handle.join().expect("no panics"))
            .collect()
    });
    let all = |k: usize| -> Vec<f32> { per_song.iter().flat_map(|s| s[k].clone()).collect() };
    let mean = |values: Vec<f32>| values.iter().sum::<f32>() / values.len().max(1) as f32 * 100.0;
    let late = percentile(&sorted(all(3)), 0.5) * 1000.0;
    format!(
        "{:>3.0}/{:>3.0}/{:>3.0}% {late:>3.0}ms",
        mean(all(0)),
        mean(all(1)),
        mean(all(2))
    )
}

/// For one song's moves of `joint`: the share made commanded on time,
/// fitted, and fitted with the choreography knowing `limits`, and how late
/// the joint commanded on time is.
fn song_shares(song: &Song, joint: Joint, limits: JointLimits) -> [Vec<f32>; 4] {
    let mut shares: [Vec<f32>; 4] = Default::default();
    let within = song.targets_within(joint, limits);
    for (fish, targets_within) in song.targets.iter().zip(&within) {
        let targets = &fish[joint.index()];
        let positions = follow(targets, &limits);
        let fitted = karpaoke_actuator::fit(targets, &limits, STEP);
        let fitted_within = karpaoke_actuator::fit(targets_within, &limits, STEP);
        for step in moves(targets) {
            let (share, late) = made(step, &positions);
            shares[0].push(share);
            shares[1].push(made(step, &fitted).0);
            shares[2].push(made(step, &fitted_within).0);
            shares[3].extend(late);
        }
    }
    shares
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_held_flap_is_one_move_out_and_one_back() {
        let mut targets = vec![0.0; 10];
        targets.extend([1.0; 18]);
        targets.extend([0.0; 10]);
        let steps = moves(&targets);
        assert_eq!(steps.len(), 2);
        assert_eq!(steps[0].size(), 1.0);
        // From the last step at rest to the last step held out.
        assert!((steps[0].window() - 0.19).abs() < 1e-4);
    }

    #[test]
    fn a_fast_joint_makes_the_whole_flap_and_a_slow_one_part() {
        let mut targets = vec![0.0; 10];
        targets.extend([1.0; 18]);
        targets.extend([0.0; 30]);
        let out = moves(&targets)[0];
        assert!(made(out, &follow(&targets, &limits(15.0, 10_000.0))).0 > 0.99);
        let (share, late) = made(out, &follow(&targets, &limits(2.0, 10_000.0)));
        assert!((share - 0.38).abs() < 0.03, "{share}");
        assert_eq!(late, None);
    }
}
