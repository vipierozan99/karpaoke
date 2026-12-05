//! `karpaoke-daemon status`: connect to a running daemon and print what it
//! sends, the show whenever it changes and the fish once a second.

use std::io::{BufRead, BufReader};
use std::os::unix::net::UnixStream;

use karpaoke_core::Joint;
use karpaoke_link::{Message, Show, monotonic_secs, socket_path};

/// Print what the daemon sends until it goes away.
///
/// # Errors
///
/// If there is no daemon to connect to. The error is a message fit to show
/// the user.
pub fn run() -> Result<(), String> {
    let path = socket_path();
    let stream = UnixStream::connect(&path)
        .map_err(|e| format!("No daemon is listening on {}: {e}", path.display()))?;
    let mut last_printed = f64::NEG_INFINITY;
    for text in BufReader::new(stream).lines() {
        let text = text.map_err(|e| format!("Lost the daemon: {e}"))?;
        let message: Message =
            serde_json::from_str(&text).map_err(|e| format!("Could not read the daemon: {e}"))?;
        match message {
            Message::Show(show) => print_show(&show),
            Message::Frames(frames) => {
                if frames.from - last_printed < 1.0 {
                    continue;
                }
                last_printed = frames.from;
                let lateness = (monotonic_secs() - frames.from) * 1000.0;
                let fish: Vec<String> = frames.poses[0]
                    .iter()
                    .enumerate()
                    .map(|(index, pose)| {
                        let joints: Vec<String> = Joint::ALL
                            .iter()
                            .map(|joint| {
                                format!("{} {:.2}", &joint.name()[..1], pose[joint.index()])
                            })
                            .collect();
                        format!("fish {}: {}", index + 1, joints.join(" "))
                    })
                    .collect();
                println!(
                    "{:7.2} s {} by {:6} | {} | read {lateness:+.1} ms after due",
                    frames.position,
                    if frames.playing { "playing" } else { "paused " },
                    if frames.by_sound { "sound" } else { "player" },
                    fish.join(" | "),
                );
            }
        }
    }
    println!("The daemon has stopped.");
    Ok(())
}

fn print_show(show: &Show) {
    if show.from_other_code() {
        println!(
            "The daemon was built from other shared code ({}) than this command ({}).",
            if show.code.is_empty() {
                "older"
            } else {
                &show.code
            },
            karpaoke_link::CODE
        );
    }
    match &show.song {
        Some(song) => println!(
            "Show: {} - {}, {} fish",
            song.artist, song.title, show.fish_count
        ),
        None => println!("Show: no song, {} fish", show.fish_count),
    }
    for (index, role) in show.cast.iter().enumerate() {
        let sings = if role.sings.is_empty() {
            "dances".to_owned()
        } else {
            format!("sings {}", role.sings.join(", then "))
        };
        println!("  fish {}: {sings}", index + 1);
    }
}
