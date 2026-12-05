//! Fingerprints the code the daemon and its clients share, so that each can
//! tell when the other was built from different code: the crates that decide
//! how the fish move and what is said over the socket.
//!
//! The fingerprint is FNV-1a over every file in their `src` folders and their
//! manifests, so it is the same for the same code whoever builds it, and
//! changes with any edit, committed or not.

use std::fs;
use std::path::{Path, PathBuf};

/// The shared crates, as folders beside this one.
const SHARED: [&str; 4] = [
    "karpaoke-core",
    "karpaoke-actuator",
    "karpaoke-choreography",
    "karpaoke-link",
];

fn main() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("the crates folder")
        .to_owned();
    let mut files = Vec::new();
    for name in SHARED {
        let dir = crates.join(name);
        println!("cargo:rerun-if-changed={}", dir.join("src").display());
        println!(
            "cargo:rerun-if-changed={}",
            dir.join("Cargo.toml").display()
        );
        files.push(dir.join("Cargo.toml"));
        collect(&dir.join("src"), &mut files);
    }
    files.sort();
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for file in &files {
        let relative = file.strip_prefix(&crates).unwrap_or(file);
        let name = relative.to_string_lossy();
        let contents = fs::read(file).unwrap_or_default();
        for &byte in name.as_bytes().iter().chain([0].iter()).chain(&contents) {
            hash ^= u64::from(byte);
            hash = hash.wrapping_mul(0x0100_0000_01b3);
        }
    }
    println!("cargo:rustc-env=KARPAOKE_CODE={hash:016x}");
}

/// Every file under `dir`, at any depth.
fn collect(dir: &Path, files: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for path in entries.flatten().map(|entry| entry.path()) {
        if path.is_dir() {
            collect(&path, files);
        } else {
            files.push(path);
        }
    }
}
