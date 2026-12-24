//! Looks into archives without unpacking them: every file in them is read to its end and
//! hashed, and nothing is written. Also says whether the archive itself is complete.

use crate::read;
use crate::record::Record;
use crate::sevenz;
use crate::walk::Stat;
use crate::zstd::Zstd;
use bzip2::read::MultiBzDecoder;
use flate2::read::MultiGzDecoder;
use jiff::{civil::DateTime, tz::TimeZone};
use lzma_rust2::XzReader;
use std::collections::{BTreeMap, HashMap};
use std::io::{self, BufReader, Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf};

const CHUNK: usize = 256 * 1024;
const BLOCK: u64 = 512;

/// What is in an archive, with paths as they are written in it.
#[derive(Debug, Default)]
pub struct Contents {
    pub files: BTreeMap<PathBuf, Record>,
    pub links: BTreeMap<PathBuf, PathBuf>,
    /// Files in it that could not be read, and why.
    pub blocked: BTreeMap<PathBuf, String>,
    /// Whether one of those is damaged, and not only encrypted or of an unknown kind.
    pub has_damage: bool,
    /// Database dumps in it that stop before their end.
    pub unfinished: BTreeMap<PathBuf, String>,
    /// Why the archive itself cannot be trusted to be complete.
    pub broken: Option<String>,
}

#[derive(Debug)]
pub enum Looked {
    Files(Contents),
    /// One compressed file or a database dump, not a folder.
    Single {
        size: u64,
        broken: Option<String>,
    },
}

#[derive(Debug)]
pub struct Archive {
    pub looked: Looked,
    /// Whether the format would show damaged content. A plain tar has no checksums for that.
    pub has_checksums: bool,
}

/// Called with the number of bytes read out of the archive so far.
pub type Progress<'a> = &'a mut dyn FnMut(u64);

/// File names that `test` picks out of a folder.
pub fn is_candidate(path: &Path) -> bool {
    const ENDS: [&str; 14] = [
        ".zip", ".tar", ".tgz", ".gz", ".sql", ".7z", ".rar", ".xz", ".txz", ".zst", ".tzst",
        ".bz2", ".tbz2", ".tbz",
    ];
    let name = path.to_string_lossy().to_ascii_lowercase();
    ENDS.iter().any(|e| name.ends_with(e))
}

/// Opens and reads an archive. An error means that nothing is known about it, such as a format
/// that is not supported; damage is part of the result.
pub fn read(path: &Path, progress: Progress) -> Result<Archive, String> {
    let describe = |e: io::Error| format!("cannot read {}: {e}", path.display());
    let mut file = read::open_from_drive(path).map_err(describe)?;
    let size = file.metadata().map_err(describe)?.len();
    if size == 0 {
        return Ok(Archive {
            looked: Looked::Single {
                size,
                broken: Some("it is empty".into()),
            },
            has_checksums: false,
        });
    }
    let mut head = Vec::new();
    (&mut file)
        .take(1024)
        .read_to_end(&mut head)
        .map_err(describe)?;
    file.seek(SeekFrom::Start(0)).map_err(describe)?;

    let is_named = |end: &str| path.to_string_lossy().to_ascii_lowercase().ends_with(end);
    let file = BufReader::with_capacity(CHUNK, file);
    if head.starts_with(b"PK\x03\x04") || head.starts_with(b"PK\x05\x06") || is_named(".zip") {
        return Ok(Archive {
            looked: Looked::Files(zip_files(file, progress)),
            has_checksums: true,
        });
    }
    if head.starts_with(&[0x1f, 0x8b]) {
        return Ok(Archive {
            looked: compressed(MultiGzDecoder::new(file), progress),
            has_checksums: true,
        });
    }
    if head.starts_with(b"BZh") {
        return Ok(Archive {
            looked: compressed(MultiBzDecoder::new(file), progress),
            has_checksums: true,
        });
    }
    if head.starts_with(b"\xfd7zXZ\0") {
        return Ok(Archive {
            looked: compressed(XzReader::new(file, true), progress),
            // the kind of checksum, which may be none
            has_checksums: head.get(7).is_some_and(|kind| kind & 15 != 0),
        });
    }
    // An empty frame to skip may come first.
    if head.starts_with(b"\x28\xb5\x2f\xfd") || head.get(1..4) == Some(b"\x2a\x4d\x18") {
        let mut from = Zstd::new(file);
        let looked = compressed(&mut from, progress);
        return Ok(Archive {
            looked,
            has_checksums: from.has_checksums,
        });
    }
    if head.starts_with(b"7z\xbc\xaf\x27\x1c") {
        let (contents, has_checksums) = if sevenz::is_unfinished(&head) {
            let broken = Some("it was never finished: the program that made it was stopped".into());
            let contents = Contents {
                broken,
                ..Contents::default()
            };
            (contents, true)
        } else {
            sevenz::files(file, progress).map_err(|e| format!("{}: {e}", path.display()))?
        };
        return Ok(Archive {
            looked: Looked::Files(contents),
            has_checksums,
        });
    }
    const NAMES: [(&str, &str); 10] = [
        (".gz", "gzip"),
        (".tgz", "gzip"),
        (".bz2", "bzip2"),
        (".tbz2", "bzip2"),
        (".tbz", "bzip2"),
        (".xz", "xz"),
        (".txz", "xz"),
        (".zst", "zstd"),
        (".tzst", "zstd"),
        (".7z", "7z"),
    ];
    if let Some((_, kind)) = NAMES.iter().find(|(end, _)| is_named(end)) {
        return Ok(Archive {
            looked: Looked::Single {
                size,
                broken: Some(format!(
                    "its name says {kind}, but its content does not start like one"
                )),
            },
            has_checksums: false,
        });
    }
    if head.starts_with(b"Rar!\x1a\x07") {
        return Err(format!(
            "{}: verify-backup cannot look into RAR; unpack it and compare the folder",
            path.display()
        ));
    }
    let looked = if is_tar(&head) || is_named(".tar") {
        Looked::Files(tar_files(file, progress))
    } else if dump_end(&head).is_some() || is_named(".sql") {
        single(file, progress)
    } else {
        return Err(format!(
            "{} is neither a folder nor an archive that verify-backup knows",
            path.display()
        ));
    };
    Ok(Archive {
        looked,
        has_checksums: false,
    })
}

/// A tar header says so itself, or at least has the right checksum.
fn is_tar(head: &[u8]) -> bool {
    let Some(header) = head.get(..BLOCK as usize) else {
        return false;
    };
    if &header[257..262] == b"ustar" {
        return true;
    }
    let sum: u32 = header
        .iter()
        .enumerate()
        .map(|(i, b)| {
            if (148..156).contains(&i) {
                32
            } else {
                u32::from(*b)
            }
        })
        .sum();
    let written = std::str::from_utf8(&header[148..156]).unwrap_or("");
    let written = written.trim_matches(|c| c == ' ' || c == '\0');
    header[0] != 0 && u32::from_str_radix(written, 8) == Ok(sum)
}

/// The line a database dump ends with, when its first lines say that it is one.
fn dump_end(head: &[u8]) -> Option<&'static str> {
    const KINDS: [(&str, &str); 4] = [
        ("-- MySQL dump", "-- Dump completed"),
        ("-- MariaDB dump", "-- Dump completed"),
        (
            "-- PostgreSQL database cluster dump",
            "-- PostgreSQL database cluster dump complete",
        ),
        (
            "-- PostgreSQL database dump",
            "-- PostgreSQL database dump complete",
        ),
    ];
    let head = String::from_utf8_lossy(&head[..head.len().min(1024)]);
    KINDS
        .iter()
        .find(|(start, _)| head.lines().any(|l| l.starts_with(start)))
        .map(|(_, end)| *end)
}

/// Everything in a stream, with enough of its start and end to judge a dump.
pub(crate) struct Streamed {
    pub size: u64,
    pub hash: blake3::Hash,
    pub head: Vec<u8>,
    tail: Vec<u8>,
}

impl Streamed {
    fn dump_problem(&self) -> Option<String> {
        let end = dump_end(&self.head)?;
        let found = String::from_utf8_lossy(&self.tail).contains(end);
        (!found)
            .then(|| format!("this database dump stops before its end (\"{end}\" is not there)"))
    }
}

/// Reads a stream to its end. On an error also says how far it got.
pub(crate) fn stream(
    mut from: impl Read,
    done: &mut u64,
    progress: &mut dyn FnMut(u64),
) -> Result<Streamed, (u64, io::Error)> {
    const TAIL: usize = 4096;
    let mut hasher = blake3::Hasher::new();
    let mut chunk = vec![0; CHUNK];
    let (mut size, mut head, mut tail) = (0, Vec::new(), Vec::new());
    loop {
        let n = match from.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err((size, e)),
        };
        let part = &chunk[..n];
        hasher.update(part);
        size += n as u64;
        if head.len() < 1024 {
            head.extend_from_slice(&part[..n.min(1024 - head.len())]);
        }
        tail.extend_from_slice(&part[n.saturating_sub(TAIL)..]);
        let extra = tail.len().saturating_sub(TAIL);
        tail.drain(..extra);
        *done += n as u64;
        progress(*done);
    }
    Ok(Streamed {
        size,
        hash: hasher.finalize(),
        head,
        tail,
    })
}

pub(crate) fn damage(e: &io::Error) -> String {
    if e.kind() == io::ErrorKind::UnexpectedEof {
        "it is cut off".into()
    } else {
        format!("it is damaged ({e})")
    }
}

fn single(from: impl Read, progress: Progress) -> Looked {
    match stream(from, &mut 0, progress) {
        Ok(s) if s.size == 0 => Looked::Single {
            size: 0,
            broken: Some("there is nothing in it".into()),
        },
        Ok(s) => Looked::Single {
            size: s.size,
            broken: s.dump_problem(),
        },
        Err((size, e)) => Looked::Single {
            size,
            broken: Some(damage(&e)),
        },
    }
}

/// `inner` gives what was compressed: a tar, a database dump or any other file.
fn compressed(mut inner: impl Read, progress: Progress) -> Looked {
    // Look at the first block, then put it back in front.
    let mut head = Vec::new();
    if let Err(e) = (&mut inner).take(BLOCK).read_to_end(&mut head) {
        return Looked::Single {
            size: head.len() as u64,
            broken: Some(damage(&e)),
        };
    }
    let is_tar = is_tar(&head);
    let whole = io::Cursor::new(head).chain(inner);
    if is_tar {
        Looked::Files(tar_files(whole, progress))
    } else {
        single(whole, progress)
    }
}

/// The path without `/` or `C:` in front and without `.`. None when it has `..` in it.
pub(crate) fn plain(path: &Path) -> Option<PathBuf> {
    let mut out = PathBuf::new();
    for part in path.components() {
        match part {
            Component::Normal(name) => out.push(name),
            Component::ParentDir => return None,
            _ => {}
        }
    }
    (!out.as_os_str().is_empty()).then_some(out)
}

impl Contents {
    /// Later entries replace earlier ones of the same name, as unpacking would.
    pub(crate) fn forget(&mut self, path: &Path) {
        self.files.remove(path);
        self.links.remove(path);
        self.blocked.remove(path);
        self.unfinished.remove(path);
    }

    pub(crate) fn add(&mut self, path: PathBuf, modified: i64, s: &Streamed) {
        if let Some(why) = s.dump_problem() {
            self.unfinished.insert(path.clone(), why);
        }
        let stat = Stat {
            size: s.size,
            modified,
        };
        self.files.insert(path, Record { stat, hash: s.hash });
    }

    /// Whether nothing is known to be wrong, but some of it could not be looked at.
    pub fn is_partly_unknown(&self) -> bool {
        !self.blocked.is_empty()
            && !self.has_damage
            && self.broken.is_none()
            && self.unfinished.is_empty()
    }

    pub fn newest(&self) -> Option<i64> {
        self.files.values().map(|r| r.stat.modified).max()
    }

    pub fn size(&self) -> u64 {
        self.files.values().map(|r| r.stat.size).sum()
    }
}

/// Counts what goes through it.
struct Counted<R> {
    inner: R,
    read: u64,
}

impl<R: Read> Read for Counted<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        Ok(n)
    }
}

fn tar_files(from: impl Read, progress: Progress) -> Contents {
    let mut c = Contents::default();
    let mut archive = tar::Archive::new(Counted {
        inner: from,
        read: 0,
    });
    let end = match tar_entries(&mut archive, &mut c, progress) {
        Ok(end) => end,
        Err(e) => {
            c.broken = Some(format!(
                "{}; {} files could be read before that",
                damage(&e),
                c.files.len()
            ));
            return c;
        }
    };
    // What is left is padding. Reading it also makes gzip compare its checksum.
    let mut rest = archive.into_inner();
    if let Err(e) = io::copy(&mut rest, &mut io::sink()) {
        c.broken = Some(damage(&e));
    } else if rest.read < end + BLOCK {
        // A tar that was cut between two files looks fine otherwise.
        c.broken =
            Some("the mark at the end of every tar is not there, so files may be missing".into());
    }
    c
}

/// Reads every entry. Returns where the last one ended.
fn tar_entries<R: Read>(
    archive: &mut tar::Archive<R>,
    c: &mut Contents,
    progress: Progress,
) -> io::Result<u64> {
    let mut done = 0;
    let mut end = 0;
    for entry in archive.entries()? {
        let mut entry = entry?;
        let raw = entry.header().entry_size()?;
        let kind = entry.header().entry_type();
        let is_sparse = kind.is_gnu_sparse();
        let stored = if is_sparse { raw } else { entry.size() };
        end = entry.raw_file_position() + stored.next_multiple_of(BLOCK);
        if kind.is_dir() || kind.is_pax_global_extensions() {
            continue;
        }
        let written = match entry.path() {
            Ok(p) => p.into_owned(),
            Err(_) => {
                let name = String::from_utf8_lossy(&entry.path_bytes()).into_owned();
                c.blocked
                    .insert(name.into(), "its name is not valid text".into());
                continue;
            }
        };
        let Some(path) = plain(&written) else {
            c.blocked
                .insert(written, "its path leads out of the archive".into());
            continue;
        };
        c.forget(&path);
        if kind.is_symlink() {
            let target = entry.link_name()?.map(|t| t.into_owned());
            c.links.insert(path, target.unwrap_or_default());
            continue;
        }
        if kind.is_hard_link() {
            // The content is with the other name, which comes first.
            let target = entry.link_name()?.and_then(|t| plain(&t));
            match target.and_then(|t| c.files.get(&t).cloned()) {
                Some(record) => {
                    c.files.insert(path, record);
                }
                None => {
                    c.has_damage = true;
                    let why = "the file it is linked to is not in the archive";
                    c.blocked.insert(path, why.into());
                }
            }
            continue;
        }
        if !kind.is_file() && !kind.is_contiguous() && !is_sparse {
            // devices, pipes and the like have no content
            continue;
        }
        let mut modified = i64::try_from(entry.header().mtime()?).unwrap_or(i64::MAX / 1000) * 1000;
        let mut is_pax_sparse = false;
        let mut real_name = None;
        if let Some(fields) = entry.pax_extensions()? {
            for field in fields {
                let field = field?;
                let Ok(key) = field.key() else { continue };
                is_pax_sparse |= key.starts_with("GNU.sparse.");
                if key == "GNU.sparse.name" {
                    real_name = field.value().ok().and_then(|n| plain(Path::new(n)));
                }
                if key == "mtime"
                    && let Some(seconds) = field.value().ok().and_then(|v| v.parse::<f64>().ok())
                {
                    modified = (seconds * 1000.0) as i64;
                }
            }
        }
        if is_pax_sparse {
            c.blocked.insert(
                real_name.unwrap_or(path),
                "it is stored with holes left out, which is not supported".into(),
            );
            continue;
        }
        let size = entry.size();
        let s = stream(&mut entry, &mut done, progress).map_err(|(_, e)| e)?;
        if s.size != size {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        c.add(path, modified, &s);
    }
    Ok(end)
}

/// A zip keeps dates as local time without saying where; most also have the real one.
fn zip_date<R: Read>(file: &zip::read::ZipFile<R>) -> i64 {
    for field in file.extra_data_fields() {
        if let zip::ExtraField::ExtendedTimestamp(t) = field
            && let Some(seconds) = t.mod_time()
        {
            return i64::from(seconds) * 1000;
        }
    }
    let read = || {
        let d = file.last_modified()?;
        let local = DateTime::new(
            i16::try_from(d.year()).ok()?,
            d.month() as i8,
            d.day() as i8,
            d.hour() as i8,
            d.minute() as i8,
            d.second() as i8,
            0,
        )
        .ok()?;
        let time = TimeZone::system().to_timestamp(local).ok()?;
        Some(time.as_millisecond())
    };
    read().unwrap_or(0)
}

/// And not a kind of zip that cannot be read here.
fn is_damage(e: &zip::result::ZipError) -> bool {
    use zip::result::ZipError::{InvalidArchive, Io};
    matches!(e, InvalidArchive(_) | Io(_))
}

fn zip_files(from: impl Read + Seek, progress: Progress) -> Contents {
    let mut c = Contents::default();
    let mut archive = match zip::ZipArchive::new(from) {
        Ok(a) => a,
        Err(e) => {
            // The list of contents is at the end, so a zip that was cut off has none.
            c.broken = Some(format!("it is cut off or damaged ({e})"));
            return c;
        }
    };
    let mut done = 0;
    for i in 0..archive.len() {
        let (name, encrypted) = match archive.by_index_raw(i) {
            Ok(f) if f.is_dir() => continue,
            Ok(f) => match f.name() {
                Ok(n) => (n.into_owned(), f.encrypted()),
                Err(_) => (
                    String::from_utf8_lossy(f.name_raw()).into_owned(),
                    f.encrypted(),
                ),
            },
            Err(e) => {
                c.has_damage |= is_damage(&e);
                c.blocked
                    .insert(format!("entry {}", i + 1).into(), e.to_string());
                continue;
            }
        };
        // Some Windows programs write backslashes.
        let name = if name.contains('/') {
            name
        } else {
            name.replace('\\', "/")
        };
        let Some(path) = plain(Path::new(&name)) else {
            c.blocked
                .insert(name.into(), "its path leads out of the archive".into());
            continue;
        };
        c.forget(&path);
        if encrypted {
            c.blocked.insert(path, "it is encrypted".into());
            continue;
        }
        let mut file = match archive.by_index(i) {
            Ok(f) => f,
            Err(e) => {
                c.has_damage |= is_damage(&e);
                c.blocked.insert(path, e.to_string());
                continue;
            }
        };
        if file.is_symlink() {
            let mut target = String::new();
            match (&mut file).take(4096).read_to_string(&mut target) {
                Ok(_) => c.links.insert(path, target.into()).map(|_| ()),
                Err(e) => c.blocked.insert(path, damage(&e)).map(|_| ()),
            };
            continue;
        }
        let modified = zip_date(&file);
        let size = file.size();
        // Reading to the end also compares the checksum.
        match stream(&mut file, &mut done, progress) {
            Ok(s) if s.size == size => c.add(path, modified, &s),
            Ok(s) => {
                let why = format!("it should have {size} bytes and has {}", s.size);
                c.has_damage = true;
                c.blocked.insert(path, why);
            }
            Err((_, e)) => {
                c.has_damage = true;
                c.blocked.insert(path, damage(&e));
            }
        }
    }
    c
}

/// The folder in the archive that stands for the original one: people pack `Photos`, or
/// `/home/me/Photos`, and not just what is in it. The one where most names fit.
pub fn matching_folder<'a>(
    contents: &Contents,
    originals: impl ExactSizeIterator<Item = &'a PathBuf>,
) -> PathBuf {
    const ENOUGH: usize = 3000;
    let mut by_name: HashMap<_, Vec<&PathBuf>> = HashMap::new();
    for path in contents.files.keys() {
        by_name.entry(path.file_name()).or_default().push(path);
    }
    let step = originals.len() / ENOUGH + 1;
    let mut votes: HashMap<PathBuf, usize> = HashMap::new();
    for path in originals.step_by(step) {
        let length = path.components().count();
        for place in by_name.get(&path.file_name()).into_iter().flatten() {
            if place.ends_with(path) {
                let above = place.components().count() - length;
                let folder: PathBuf = place.components().take(above).collect();
                *votes.entry(folder).or_default() += 1;
            }
        }
    }
    // With equal votes the one higher up, and then the first by name.
    votes
        .into_iter()
        .max_by_key(|(folder, n)| {
            let depth = folder.components().count();
            (*n, std::cmp::Reverse((depth, folder.clone())))
        })
        .map_or_else(PathBuf::new, |(folder, _)| folder)
}

/// Keeps what is in `folder`, with paths that start there. Also says how many files are not.
pub fn inside(contents: Contents, folder: &Path) -> (Contents, u64) {
    fn cut<T>(map: BTreeMap<PathBuf, T>, folder: &Path) -> BTreeMap<PathBuf, T> {
        map.into_iter()
            .filter_map(|(path, v)| Some((path.strip_prefix(folder).ok()?.to_path_buf(), v)))
            .collect()
    }
    let before = contents.files.len();
    let files = cut(contents.files, folder);
    let outside = (before - files.len()) as u64;
    let c = Contents {
        files,
        links: cut(contents.links, folder),
        blocked: cut(contents.blocked, folder),
        has_damage: contents.has_damage,
        unfinished: cut(contents.unfinished, folder),
        broken: contents.broken,
    };
    (c, outside)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dumps() {
        let dump = |text: &str| {
            let s = stream(text.as_bytes(), &mut 0, &mut |_| {});
            s.map(|s| s.dump_problem().is_some()).unwrap()
        };
        assert!(!dump(
            "-- MySQL dump 10.13\n...\n-- Dump completed on 2026-12-20\n"
        ));
        assert!(dump("-- MySQL dump 10.13\nINSERT INTO a VALUES (1"));
        // newer MariaDB puts a line in front, newer PostgreSQL one at the end
        assert!(dump(
            "/*!999999\\- enable the sandbox mode */ \n-- MariaDB dump 10.19\nX"
        ));
        assert!(!dump(
            "--\n-- PostgreSQL database dump\n--\nX\n--\n-- PostgreSQL database dump complete\n--\n\n\\unrestrict abc\n"
        ));
        assert!(dump("--\n-- PostgreSQL database dump\n--\nCOPY a"));
        assert!(dump(
            "-- PostgreSQL database cluster dump\n-- PostgreSQL database dump complete\n"
        ));
        assert!(!dump("SELECT 1;"));
    }

    #[test]
    fn the_end_of_a_long_stream_is_kept() {
        let text = format!(
            "-- MySQL dump\n{}-- Dump completed\n",
            "x".repeat(CHUNK + 100)
        );
        let s = stream(text.as_bytes(), &mut 0, &mut |_| {}).map_err(|e| e.1);
        let s = s.unwrap();
        assert_eq!(s.size, text.len() as u64);
        assert_eq!(s.hash, blake3::hash(text.as_bytes()));
        assert_eq!(s.dump_problem(), None);
    }

    #[test]
    fn paths() {
        assert_eq!(plain(Path::new("./a/b")), Some("a/b".into()));
        assert_eq!(plain(Path::new("/a/b")), Some("a/b".into()));
        assert_eq!(plain(Path::new("a/../../b")), None);
        assert_eq!(plain(Path::new("./")), None);
    }

    #[test]
    fn the_folder_that_fits() {
        let hash = blake3::hash(b"");
        let stat = Stat {
            size: 0,
            modified: 0,
        };
        let find = |archive: &[&str], original: &[&str]| {
            let mut c = Contents::default();
            for a in archive {
                c.files.insert(a.into(), Record { stat, hash });
            }
            let o: Vec<PathBuf> = original.iter().map(PathBuf::from).collect();
            matching_folder(&c, o.iter())
        };
        let o = ["a.txt", "sub/b.txt"];
        assert_eq!(find(&["a.txt", "sub/b.txt"], &o), Path::new(""));
        assert_eq!(
            find(&["home/me/P/a.txt", "home/me/P/sub/b.txt", "etc/a.txt"], &o),
            Path::new("home/me/P")
        );
        assert_eq!(
            find(&["P/a.txt", "P/old/a.txt"], &["a.txt"]),
            Path::new("P")
        );
        assert_eq!(find(&["x"], &o), Path::new(""));
    }
}
