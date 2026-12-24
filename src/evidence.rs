//! Two files of the same size and date differ. Usually nobody can say which one is damaged,
//! but sometimes the files can.

use crate::archive::{self, Looked};
use crate::read;
use std::io::{Read, Seek, SeekFrom};
use std::path::Path;

/// Drives lose data in whole blocks.
const BLOCK: u64 = 4096;

/// What speaks for one of the two, when they first differ at `at`.
pub fn which(original: &Path, backup: &Path, at: u64) -> Option<String> {
    let intact = (intact(original), intact(backup));
    if let (Some(a), Some(b)) = intact
        && a != b
    {
        let (good, bad) = names(b);
        return Some(format!(
            "the {bad} is the damaged one: its own checksums do not fit, those of the {good} do"
        ));
    }
    match (only_zeros(original, at)?, only_zeros(backup, at)?) {
        (true, false) => Some(zeros("original")),
        (false, true) => Some(zeros("backup")),
        _ => None,
    }
}

fn names(backup_is_good: bool) -> (&'static str, &'static str) {
    if backup_is_good {
        ("backup", "original")
    } else {
        ("original", "backup")
    }
}

fn zeros(side: &str) -> String {
    format!("the {side} has only zeros there, so it is probably the damaged one")
}

/// Whether the checksums inside a file fit: zip, which many documents, apps and books are, 7z,
/// gzip and the like. None for a file without any.
pub fn intact(path: &Path) -> Option<bool> {
    let mut head = [0; 6];
    let mut file = read::open_from_drive(path).ok()?;
    file.read_exact(&mut head).ok()?;
    const KINDS: [&[u8]; 6] = [
        b"PK\x03\x04",
        b"\x1f\x8b\x08",
        b"\xfd7zXZ\0",
        b"\x28\xb5\x2f\xfd",
        b"BZh",
        b"7z\xbc\xaf\x27\x1c",
    ];
    if !KINDS.iter().any(|kind| head.starts_with(kind)) {
        return None;
    }
    let found = archive::read(path, &mut |_| {}).ok()?;
    let is_broken = match &found.looked {
        Looked::Single { broken, .. } => broken.is_some(),
        // An encrypted part says nothing either way.
        Looked::Files(c) if c.broken.is_none() && !c.blocked.is_empty() => {
            if c.has_damage {
                true
            } else {
                return None;
            }
        }
        Looked::Files(c) => c.broken.is_some(),
    };
    (is_broken || found.has_checksums).then_some(!is_broken)
}

fn only_zeros(path: &Path, at: u64) -> Option<bool> {
    let mut file = read::open_from_drive(path).ok()?;
    file.seek(SeekFrom::Start(at / BLOCK * BLOCK)).ok()?;
    let mut block = Vec::new();
    file.take(BLOCK).read_to_end(&mut block).ok()?;
    // A few zeros at the end of a file mean nothing.
    Some(block.len() >= 512 && block.iter().all(|b| *b == 0))
}
