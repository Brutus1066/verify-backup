//! Goes through two folders, or a folder and its record, and collects what
//! differs.

use crate::archive::Contents;
use crate::evidence;
use crate::judge::{self, Class, Verdict, same_date};
use crate::read::{self, Content, Side};
use crate::record::Record;
use crate::report::day;
use crate::walk::{Stat, Tree};
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use unicode_normalization::UnicodeNormalization;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub class: Class,
    pub path: PathBuf,
    /// What else is known, such as the reason or the other name.
    pub detail: String,
}

#[derive(Debug, Default)]
pub struct Outcome {
    pub findings: Vec<Finding>,
    /// Files whose content is the same. With `quick`, only size and date.
    pub same: u64,
    pub same_bytes: u64,
    /// Links that are the same on both sides. What they lead to is not checked.
    pub links: u64,
}

impl Outcome {
    pub fn verdict(&self) -> Verdict {
        let verdicts = self.findings.iter().map(|finding| finding.class.verdict());
        verdicts.max().unwrap_or(Verdict::Matches)
    }

    fn add(&mut self, class: Class, path: &Path, detail: impl Into<String>) {
        self.findings.push(Finding {
            class,
            path: path.into(),
            detail: detail.into(),
        });
    }

    fn add_same(&mut self, size: u64) {
        self.same += 1;
        self.same_bytes += size;
    }

    fn sorted(mut self) -> Self {
        self.findings
            .sort_by(|a, b| (a.class, &a.path).cmp(&(b.class, &b.path)));
        self
    }
}

/// Called before each file with the bytes done so far.
pub type Progress<'a> = &'a mut dyn FnMut(u64);

pub fn folders(original: &Tree, backup: &Tree, quick: bool, progress: Progress) -> Outcome {
    let mut outcome = Outcome::default();
    for (tree, side) in [(original, "original"), (backup, "backup")] {
        for (path, why) in &tree.blocked {
            outcome.add(Class::Unreadable, path, format!("{side}: {why}"));
        }
    }
    links(&mut outcome, original, backup);

    let pairs = pair(&original.files, &backup.files);
    let mut done = 0;
    for &(a, b) in &pairs.both {
        progress(done);
        let stats = (original.files[a], backup.files[b]);
        done += stats.0.size;
        two_files(&mut outcome, (original, a), (backup, b), stats, quick);
    }

    // Files that could be the new place of a missing one.
    let mut spare: HashMap<u64, BTreeSet<&PathBuf>> = HashMap::new();
    for &path in &pairs.right {
        if !original.is_blocked(path) {
            spare
                .entry(backup.files[path].size)
                .or_default()
                .insert(path);
        }
    }
    let newest = backup.newest();
    for path in pairs.left {
        progress(done);
        let stat = original.files[path];
        done += stat.size;
        if backup.is_blocked(path) {
            outcome.add(
                Class::Unreadable,
                path,
                "backup: its folder or copy could not be read",
            );
        } else if backup.is_behind_link(path) {
            outcome.add(Class::Missing, path, "the backup has only a link here");
        } else if let Some(place) = find_moved(original, backup, path, &spare, quick) {
            if let Some(places) = spare.get_mut(&stat.size) {
                places.remove(&place);
            }
            outcome.add(
                Class::Moved,
                path,
                format!("in the backup: {}", place.display()),
            );
        } else {
            absent(&mut outcome, original, path, stat, newest);
        }
    }
    for path in spare.into_values().flatten() {
        outcome.add(Class::Extra, path, "");
    }
    outcome.sorted()
}

fn absent(outcome: &mut Outcome, original: &Tree, path: &Path, stat: Stat, newest: Option<i64>) {
    let class = judge::absent(stat, newest);
    let came = if class == Class::Missing {
        came_later(&original.root.join(path), newest)
    } else {
        None
    };
    outcome.add(class, path, came.unwrap_or_default());
}

/// Old files that were copied into the folder last week keep their old date. The drive also
/// knows when they came. That is no proof, since nobody knows when the backup was made.
fn came_later(path: &Path, newest: Option<i64>) -> Option<String> {
    let came = std::fs::metadata(path).ok()?.created().ok()?;
    let came = came.duration_since(std::time::UNIX_EPOCH).ok()?;
    let came = i64::try_from(came.as_millis()).ok()?;
    (came > newest? + 86_400_000).then(|| {
        format!(
            "it came into the folder on {}, after the newest file in the backup",
            day(came)
        )
    })
}

fn two_files(
    outcome: &mut Outcome,
    (original, a): (&Tree, &Path),
    (backup, b): (&Tree, &Path),
    stats: (Stat, Stat),
    quick: bool,
) {
    let found = if quick {
        let (a, b) = stats;
        let looks_same = a.size == b.size && same_date(a.modified, b.modified);
        let content = if looks_same {
            Content::Same
        } else {
            Content::Differs(None)
        };
        Ok((content, a, b))
    } else {
        read::compare(&original.root.join(a), &backup.root.join(b))
    };
    match found {
        Ok((Content::Same, stat, _)) => outcome.add_same(stat.size),
        Ok((Content::OneFile, ..)) => outcome.add(Class::NoCopy, a, ""),
        Ok((Content::Differs(at), a_stat, b_stat)) => {
            let class = judge::differing(a_stat, b_stat);
            let detail = match at {
                Some(at) => {
                    let mut text = format!("differs from byte {at}");
                    if class == Class::Damaged
                        && let Some(which) =
                            evidence::which(&original.root.join(a), &backup.root.join(b), at)
                    {
                        text = format!("{text}; {which}");
                    }
                    text
                }
                _ if a_stat.size != b_stat.size => {
                    format!("{} bytes, in the backup {}", a_stat.size, b_stat.size)
                }
                _ => String::new(),
            };
            outcome.add(class, a, detail);
        }
        Err((side, why)) => {
            let side = match side {
                Side::Original => "original",
                Side::Copy => "backup",
            };
            outcome.add(Class::Unreadable, a, format!("{side}: {why}"));
        }
    }
}

fn links(outcome: &mut Outcome, original: &Tree, backup: &Tree) {
    for (path, target) in &original.links {
        if backup.links.get(path) == Some(target) {
            outcome.links += 1;
        } else if !backup.is_blocked(path) {
            outcome.add(Class::Link, path, format!("leads to {}", target.display()));
        }
    }
}

/// The same content in a file of the same date that nothing else claims.
fn find_moved<'a>(
    original: &Tree,
    backup: &Tree,
    path: &Path,
    spare: &HashMap<u64, BTreeSet<&'a PathBuf>>,
    quick: bool,
) -> Option<&'a PathBuf> {
    let stat = original.files[path];
    if stat.size == 0 {
        return None;
    }
    let from = original.root.join(path);
    let candidates = spare.get(&stat.size)?.iter().copied();
    candidates
        .filter(|place| same_date(stat.modified, backup.files[*place].modified))
        // Enough for any real move, and no endless reading.
        .take(8)
        .find(|place| {
            if quick {
                return place.file_name() == path.file_name();
            }
            let found = read::compare(&from, &backup.root.join(place));
            matches!(found, Ok((Content::Same, ..)))
        })
}

pub fn with_record(tree: &Tree, record: &BTreeMap<PathBuf, Record>, progress: Progress) -> Outcome {
    let mut outcome = Outcome::default();
    for (path, why) in &tree.blocked {
        outcome.add(Class::Unreadable, path, why.as_str());
    }
    let pairs = pair(record, &tree.files);
    let mut done = 0;
    for (recorded, path) in pairs.both {
        progress(done);
        done += tree.files[path].size;
        let recorded = &record[recorded];
        match read::hash(&tree.root.join(path)) {
            Ok((hash, stat)) if hash == recorded.hash => outcome.add_same(stat.size),
            Ok((_, stat)) => {
                outcome.add(judge::since_record(recorded.stat, stat), path, "");
            }
            Err(e) => outcome.add(Class::Unreadable, path, e.to_string()),
        }
    }
    for path in pairs.left {
        // A blocked file is in the list already, one in a blocked folder is not.
        if !tree.is_blocked(path) {
            outcome.add(Class::Missing, path, "");
        } else if !tree.blocked.contains_key(path) {
            outcome.add(Class::Unreadable, path, "its folder could not be read");
        }
    }
    for path in pairs.right {
        outcome.add(Class::Extra, path, "");
    }
    outcome.sorted()
}

/// The hash of every original, or why it could not be read.
pub type Hashes = BTreeMap<PathBuf, Result<(blake3::Hash, Stat), String>>;

pub fn hash_all(tree: &Tree, progress: Progress) -> Hashes {
    let mut done = 0;
    let mut hashes = Hashes::new();
    for (path, stat) in &tree.files {
        progress(done);
        done += stat.size;
        let hash = read::hash(&tree.root.join(path)).map_err(|e| e.to_string());
        hashes.insert(path.clone(), hash);
    }
    hashes
}

/// Compares a folder with the matching part of an archive. `name` is the archive's own.
/// `has_checksums` says whether the archive would have shown damage in itself.
pub fn with_archive(
    original: &Tree,
    hashes: &Hashes,
    backup: &Contents,
    name: &Path,
    has_checksums: bool,
) -> Outcome {
    let mut outcome = Outcome::default();
    if let Some(why) = &backup.broken {
        outcome.add(Class::Unfinished, name, why.as_str());
    }
    for (path, why) in &original.blocked {
        outcome.add(Class::Unreadable, path, format!("original: {why}"));
    }
    for (path, why) in &backup.blocked {
        outcome.add(Class::Unreadable, path, format!("backup: {why}"));
    }
    for (path, target) in &original.links {
        if backup.links.get(path) == Some(target) {
            outcome.links += 1;
        } else if !backup.blocked.contains_key(path) {
            outcome.add(Class::Link, path, format!("leads to {}", target.display()));
        }
    }

    let pairs = pair(&original.files, &backup.files);
    for &(a, b) in &pairs.both {
        let copy = &backup.files[b];
        match hashes.get(a) {
            Some(Ok((hash, stat))) if *hash == copy.hash => outcome.add_same(stat.size),
            Some(Ok((_, stat))) => {
                let class = judge::differing(*stat, copy.stat);
                let detail = if stat.size != copy.stat.size {
                    format!("{} bytes, in the backup {}", stat.size, copy.stat.size)
                } else if class != Class::Damaged {
                    String::new()
                } else if evidence::intact(&original.root.join(a)) == Some(false) {
                    "the original is the damaged one: its own checksums do not fit".into()
                } else if has_checksums {
                    "the copy is still as it was packed, its checksum fits".into()
                } else {
                    String::new()
                };
                outcome.add(class, a, detail);
            }
            Some(Err(why)) => outcome.add(Class::Unreadable, a, format!("original: {why}")),
            None => outcome.add(Class::Unreadable, a, "original: it was not read"),
        }
    }

    let mut spare: HashMap<blake3::Hash, BTreeSet<&PathBuf>> = HashMap::new();
    for &path in &pairs.right {
        spare
            .entry(backup.files[path].hash)
            .or_default()
            .insert(path);
    }
    let newest = backup.newest();
    for path in pairs.left {
        if backup.blocked.contains_key(path) {
            continue; // in the list already
        }
        let (hash, stat) = match hashes.get(path) {
            Some(Ok(found)) => *found,
            Some(Err(why)) => {
                outcome.add(Class::Unreadable, path, format!("original: {why}"));
                continue;
            }
            None => continue,
        };
        let moved = spare
            .get_mut(&hash)
            .filter(|_| stat.size > 0)
            .and_then(|places| {
                let fits =
                    |p: &&&PathBuf| same_date(stat.modified, backup.files[**p].stat.modified);
                let place = places.iter().find(fits).copied()?;
                places.take(place)
            });
        match moved {
            Some(place) => outcome.add(
                Class::Moved,
                path,
                format!("in the backup: {}", place.display()),
            ),
            None => absent(&mut outcome, original, path, stat, newest),
        }
    }
    for path in spare.into_values().flatten() {
        outcome.add(Class::Extra, path, "");
    }
    outcome.sorted()
}

struct Pairs<'a> {
    both: Vec<(&'a PathBuf, &'a PathBuf)>,
    left: Vec<&'a PathBuf>,
    right: Vec<&'a PathBuf>,
}

/// Matches names exactly, and then those left over that differ only in case, which some drives
/// do not keep, or in how letters such as `ü` are written, which macOS does its own way.
fn pair<'a, A, B>(left: &'a BTreeMap<PathBuf, A>, right: &'a BTreeMap<PathBuf, B>) -> Pairs<'a> {
    let mut pairs = Pairs {
        both: Vec::new(),
        left: Vec::new(),
        right: right.keys().filter(|p| !left.contains_key(*p)).collect(),
    };
    for path in left.keys() {
        match right.get_key_value(path) {
            Some((other, _)) => pairs.both.push((path, other)),
            None => pairs.left.push(path),
        }
    }
    let by_lower = |paths: &[&'a PathBuf]| {
        let mut map: HashMap<String, Vec<&'a PathBuf>> = HashMap::new();
        for path in paths {
            if let Some(text) = path.to_str() {
                map.entry(text.nfc().collect::<String>().to_lowercase())
                    .or_default()
                    .push(path);
            }
        }
        map
    };
    let others = by_lower(&pairs.right);
    let mut matched = BTreeSet::new();
    for (name, paths) in by_lower(&pairs.left) {
        if let ([path], Some([other])) = (&paths[..], others.get(&name).map(Vec::as_slice)) {
            pairs.both.push((path, other));
            matched.insert(*path);
            matched.insert(*other);
        }
    }
    pairs.left.retain(|path| !matched.contains(path));
    pairs.right.retain(|path| !matched.contains(path));
    pairs
}
