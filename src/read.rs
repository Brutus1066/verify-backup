//! Reads file contents, and notices when a file changes meanwhile.

use crate::walk::Stat;
use std::fs::File;
use std::io::{self, Read};
use std::path::Path;
use std::sync::mpsc::sync_channel;

const CHUNK: usize = 1024 * 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Content {
    Same,
    /// With the first byte that differs, when the sizes are equal.
    Differs(Option<u64>),
    /// There is only one file, under two names.
    OneFile,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Original,
    Copy,
}

pub type Failed = (Side, String);

/// Compares byte by byte. Returns the sizes and dates at that moment, because
/// the folders may have been listed hours ago.
pub fn compare(original: &Path, copy: &Path) -> Result<(Content, Stat, Stat), Failed> {
    let on = |side| move |e: io::Error| (side, e.to_string());
    let (mut a, a_stat) = open(original).map_err(on(Side::Original))?;
    let (mut b, b_stat) = open(copy).map_err(on(Side::Copy))?;
    if is_one_file(&a, &b) {
        return Ok((Content::OneFile, a_stat, b_stat));
    }
    if a_stat.size != b_stat.size {
        return Ok((Content::Differs(None), a_stat, b_stat));
    }
    let difference = if a_stat.size <= CHUNK as u64 {
        compare_small(&mut a, &mut b)?
    } else {
        compare_large(&mut a, &mut b)?
    };
    let Some(at) = difference else {
        return Ok((Content::Same, a_stat, b_stat));
    };
    // An edit during the check is no damage.
    unchanged(&a, a_stat).map_err(on(Side::Original))?;
    unchanged(&b, b_stat).map_err(on(Side::Copy))?;
    Ok((Content::Differs(Some(at)), a_stat, b_stat))
}

pub fn hash(path: &Path) -> io::Result<(blake3::Hash, Stat)> {
    let (mut file, stat) = open(path)?;
    let mut hasher = blake3::Hasher::new();
    let mut length = 0;
    loop {
        let chunk = next(&mut file)?;
        hasher.update(&chunk);
        length += chunk.len() as u64;
        if chunk.len() < CHUNK {
            break;
        }
    }
    unchanged(&file, stat)?;
    if length != stat.size {
        return Err(io::Error::other("its size and its content do not agree"));
    }
    Ok((hasher.finalize(), stat))
}

/// Opens a file so that its content comes from the drive. The system keeps what was just
/// written in memory, and reading that would say nothing about the drive.
#[cfg(windows)]
pub fn open_from_drive(path: &Path) -> io::Result<File> {
    use std::os::windows::fs::OpenOptionsExt;
    const NO_BUFFERING: u32 = 0x2000_0000;
    // Opening it this way once makes Windows write out and forget what it holds of the file.
    // Not possible everywhere, and then the file is read as usual.
    drop(
        File::options()
            .read(true)
            .custom_flags(NO_BUFFERING)
            .open(path),
    );
    File::open(path)
}

#[cfg(target_os = "linux")]
pub fn open_from_drive(path: &Path) -> io::Result<File> {
    let file = File::open(path)?;
    let _ = rustix::fs::fadvise(&file, 0, None, rustix::fs::Advice::DontNeed);
    Ok(file)
}

/// macOS keeps what it has in memory, and only does not add to it.
#[cfg(not(any(windows, target_os = "linux")))]
pub fn open_from_drive(path: &Path) -> io::Result<File> {
    File::open(path)
}

/// Linux only forgets what is already on the drive, so everything has to get there first.
pub fn write_out(folder_or_file: &Path) {
    #[cfg(target_os = "linux")]
    if let Ok(file) = File::open(folder_or_file) {
        let _ = rustix::fs::syncfs(&file);
    }
    #[cfg(not(target_os = "linux"))]
    let _ = folder_or_file;
}

fn open(path: &Path) -> io::Result<(File, Stat)> {
    let file = open_from_drive(path)?;
    let stat = Stat::of(&file.metadata()?)?;
    Ok((file, stat))
}

fn unchanged(file: &File, before: Stat) -> io::Result<()> {
    if Stat::of(&file.metadata()?)? == before {
        Ok(())
    } else {
        Err(io::Error::other("it changed while it was being read"))
    }
}

fn is_one_file(a: &File, b: &File) -> bool {
    let id = |file: &File| same_file::Handle::from_file(file.try_clone()?);
    matches!((id(a), id(b)), (Ok(a), Ok(b)) if a == b)
}

/// A full chunk, or less at the end of the file.
fn next(file: &mut File) -> io::Result<Vec<u8>> {
    let mut chunk = Vec::with_capacity(CHUNK);
    file.take(CHUNK as u64).read_to_end(&mut chunk)?;
    Ok(chunk)
}

fn compare_small(a: &mut File, b: &mut File) -> Result<Option<u64>, Failed> {
    let a_bytes = next(a).map_err(|e| (Side::Original, e.to_string()))?;
    let b_bytes = next(b).map_err(|e| (Side::Copy, e.to_string()))?;
    Ok(first_difference(&a_bytes, &b_bytes))
}

/// Reads both at the same time, since they are usually on two drives.
fn compare_large(a: &mut File, b: &mut File) -> Result<Option<u64>, Failed> {
    std::thread::scope(|scope| {
        let (sender, receiver) = sync_channel(2);
        scope.spawn(move || {
            loop {
                let chunk = next(b);
                let is_last = chunk.as_ref().map_or(true, |chunk| chunk.len() < CHUNK);
                // Fails once the other side has seen enough.
                if sender.send(chunk).is_err() || is_last {
                    break;
                }
            }
        });
        let mut offset = 0;
        loop {
            let a_chunk = next(a).map_err(|e| (Side::Original, e.to_string()))?;
            let b_chunk = receiver
                .recv()
                .map_err(|e| (Side::Copy, e.to_string()))?
                .map_err(|e| (Side::Copy, e.to_string()))?;
            if let Some(at) = first_difference(&a_chunk, &b_chunk) {
                return Ok(Some(offset + at));
            }
            if a_chunk.len() < CHUNK {
                return Ok(None);
            }
            offset += CHUNK as u64;
        }
    })
}

fn first_difference(a: &[u8], b: &[u8]) -> Option<u64> {
    if a == b {
        return None;
    }
    let at = a.iter().zip(b).position(|(a, b)| a != b);
    Some(at.unwrap_or(a.len().min(b.len())) as u64)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_one_byte_anywhere() {
        let dir = tempfile::tempdir().unwrap();
        let (a, b) = (dir.path().join("a"), dir.path().join("b"));
        for size in [1, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK, 3 * CHUNK + 7] {
            let mut bytes: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            std::fs::write(&a, &bytes).unwrap();
            std::fs::write(&b, &bytes).unwrap();
            assert_eq!(compare(&a, &b).unwrap().0, Content::Same, "{size}");
            assert_eq!(hash(&a).unwrap().0, blake3::hash(&bytes), "{size}");
            for at in [0, size / 2, size - 1] {
                bytes[at] ^= 1;
                std::fs::write(&b, &bytes).unwrap();
                bytes[at] ^= 1;
                let content = compare(&a, &b).unwrap().0;
                assert_eq!(content, Content::Differs(Some(at as u64)), "{size} {at}");
            }
        }
    }

    #[test]
    fn empty_shorter_and_gone() {
        let dir = tempfile::tempdir().unwrap();
        let path = |name: &str| dir.path().join(name);
        std::fs::write(path("a"), "").unwrap();
        std::fs::write(path("b"), "").unwrap();
        std::fs::write(path("c"), "x").unwrap();
        let content = |a, b| compare(&path(a), &path(b)).map(|found| found.0);
        assert_eq!(content("a", "b"), Ok(Content::Same));
        assert_eq!(content("a", "c"), Ok(Content::Differs(None)));
        assert!(content("a", "gone").is_err_and(|(side, _)| side == Side::Copy));
        assert!(content("gone", "a").is_err_and(|(side, _)| side == Side::Original));
        std::fs::hard_link(path("c"), path("d")).unwrap();
        assert_eq!(content("c", "d"), Ok(Content::OneFile));
    }
}
