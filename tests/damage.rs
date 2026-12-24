//! Archives made by other programs (see `files/README.md`), whole and with every kind of
//! damage: one byte changed, or cut off. Whatever is wrong with them, "complete" may only be
//! said when every file in them came out as it went in.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use verify_backup::archive::{self, Archive, Looked};

fn lines(n: usize) -> String {
    let line = |i| format!("line {i} of {n}: {}\n", i * 7919 % 1000);
    (0..n).map(line).collect()
}

fn hashes() -> HashSet<blake3::Hash> {
    ["one".into(), lines(120), lines(77)]
        .map(|text: String| blake3::hash(text.as_bytes()))
        .into_iter()
        .collect()
}

const ALL: [&str; 7] = [
    "bsdtar.tar.gz",
    "bsdtar.tar.bz2",
    "bsdtar.tar.xz",
    "bsdtar.tar.zst",
    "node-two-frames.tar.zst",
    "bsdtar.zip",
    "bsdtar.7z",
];

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/files")
            .join(name),
    )
    .unwrap()
}

/// The hashes of what is in it, when nothing at all is said to be wrong.
fn complete(read: &Result<Archive, String>) -> Option<HashSet<blake3::Hash>> {
    match &read.as_ref().ok()?.looked {
        Looked::Single { broken, .. } => broken.is_none().then(HashSet::new),
        Looked::Files(c) => (c.broken.is_none() && c.blocked.is_empty())
            .then(|| c.files.values().map(|r| r.hash).collect()),
    }
}

struct Place(tempfile::TempDir);

impl Place {
    fn read(&self, name: &str, bytes: &[u8]) -> Result<Archive, String> {
        let path: PathBuf = self.0.path().join(name);
        std::fs::write(&path, bytes).unwrap();
        archive::read(&path, &mut |_| {})
    }
}

fn damaged(name: &str) {
    let place = Place(tempfile::tempdir().unwrap());
    let whole = fixture(name);
    let read = place.read(name, &whole);
    assert_eq!(complete(&read), Some(hashes()), "{name}: {read:?}");
    assert!(read.unwrap().has_checksums, "{name}");

    let mut missed = Vec::new();
    for end in (1..whole.len()).step_by(3) {
        if complete(&place.read(name, &whole[..end])).is_some() {
            missed.push(format!("cut at {end}"));
        }
    }
    for at in 0..whole.len() {
        // everything near the ends, where the headers are, and some of what is between
        if at % 5 != 0 && (300..whole.len().saturating_sub(300)).contains(&at) {
            continue;
        }
        for bit in [0x01, 0x80] {
            let mut bytes = whole.clone();
            bytes[at] ^= bit;
            let read = place.read(name, &bytes);
            // A zip does not protect its names, so a folder can turn into an empty file.
            if complete(&read).is_some_and(|found| !found.is_superset(&hashes())) {
                missed.push(format!("byte {at} ^ {bit}"));
            }
        }
    }
    assert!(
        missed.is_empty(),
        "{name} ({} bytes): {missed:?}",
        whole.len()
    );
}

macro_rules! each {
    ($($test:ident $n:expr;)*) => { $(#[test] fn $test() { damaged(ALL[$n]); })* };
}
each! { gzip 0; bzip2 1; xz 2; zstd 3; zstd_in_two_frames 4; zip 5; sevenz 6; }

#[test]
fn zeros_where_the_middle_was() {
    let place = Place(tempfile::tempdir().unwrap());
    for name in ALL {
        let mut bytes = fixture(name);
        let middle = bytes.len() / 2;
        bytes[middle..middle + 64].fill(0);
        let read = place.read(name, &bytes);
        assert_ne!(complete(&read), Some(hashes()), "{name}");
    }
}

#[test]
fn a_7z_that_was_never_finished() {
    let place = Place(tempfile::tempdir().unwrap());
    let mut bytes = fixture("bsdtar.7z");
    bytes[8..32].fill(0);
    let Looked::Files(c) = place.read("a.7z", &bytes).unwrap().looked else {
        panic!()
    };
    assert!(c.broken.unwrap().contains("never finished"));
}
