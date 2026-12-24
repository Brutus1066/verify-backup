//! Reads 7z archives.

use crate::archive::{Contents, Progress, damage, plain, stream};
use sevenz_rust2::{ArchiveEntry, ArchiveReader, Error, Password};
use std::io::{Read, Seek};
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

/// A 7z file starts with a line that is written last. Until then it is zeros.
pub fn is_unfinished(head: &[u8]) -> bool {
    head.get(8..12).is_none_or(|crc| crc == [0; 4])
}

/// The contents, and whether every file in it has a checksum. An error means that nothing is
/// known about it.
pub fn files(from: impl Read + Seek, progress: Progress) -> Result<(Contents, bool), String> {
    let mut c = Contents::default();
    let mut reader = match ArchiveReader::new(from, Password::empty()) {
        Ok(reader) => reader,
        Err(e) => {
            // The list of contents is at the end, so a file that was cut off has none.
            c.broken = Some(format!("it is cut off or damaged ({})", known(e)?));
            return Ok((c, true));
        }
    };
    let archive = reader.archive();
    if (0..archive.files.len()).any(|i| archive.is_file_encrypted(i)) {
        return Err(ENCRYPTED.into());
    }
    let (mut done, mut has_checksums) = (0, true);
    let mut at_fault = None;
    let result = reader.for_each_entries(|entry, from| {
        if entry.is_directory || entry.is_anti_item {
            return Ok(true);
        }
        let Some(path) = plain(Path::new(&entry.name.replace('\\', "/"))) else {
            c.blocked.insert(
                entry.name.clone().into(),
                "its path leads out of the archive".into(),
            );
            return Ok(true);
        };
        c.forget(&path);
        match stream(from, &mut done, progress) {
            Ok(s) if s.size != entry.size => {
                at_fault = Some((path, "it is cut off".to_string()));
                Err(Error::Other("cut off".into()))
            }
            Ok(s) if is_link(entry) => {
                let target = String::from_utf8_lossy(&s.head).into_owned();
                c.links.insert(path, target.into());
                Ok(true)
            }
            Ok(s) => {
                has_checksums &= entry.has_crc || s.size == 0;
                c.add(path, modified(entry), &s);
                Ok(true)
            }
            Err((_, e)) => {
                at_fault = Some((path, damage(&e)));
                Err(Error::Other("damaged".into()))
            }
        }
    });
    if let Err(e) = result {
        let why = known(e)?;
        c.broken = Some(match at_fault {
            Some((path, why)) => format!("{} in it: {why}", path.display()),
            None => format!("it is damaged ({why})"),
        });
    }
    Ok((c, has_checksums))
}

const ENCRYPTED: &str = "it is encrypted, so nothing in it can be checked";

/// What is wrong with the archive, or in `Err` why this program cannot tell.
fn known(e: Error) -> Result<String, String> {
    match e {
        Error::PasswordRequired | Error::MaybeBadPassword(_) => Err(ENCRYPTED.into()),
        Error::UnsupportedCompressionMethod(name) if name.starts_with("AES") => {
            Err(ENCRYPTED.into())
        }
        Error::UnsupportedCompressionMethod(name) => {
            Err(format!("verify-backup cannot read the 7z method {name}"))
        }
        Error::Unsupported(_) | Error::ExternalUnsupported | Error::MaxMemLimited { .. } => Err(
            format!("verify-backup cannot read this kind of 7z file ({e})"),
        ),
        e => Ok(e.to_string()),
    }
}

/// 7-Zip on Linux and macOS keeps the mode of a file in the upper half.
fn is_link(entry: &ArchiveEntry) -> bool {
    entry.has_windows_attributes
        && entry.windows_attributes & 0x8000 != 0
        && entry.windows_attributes >> 28 == 0xa
}

fn modified(entry: &ArchiveEntry) -> i64 {
    if !entry.has_last_modified_date {
        return 0;
    }
    let time = SystemTime::from(entry.last_modified_date);
    match time.duration_since(UNIX_EPOCH) {
        Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
        Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
    }
}
