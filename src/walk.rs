//! Lists what is in a folder. Never follows links and never writes.

use crate::exclude::Excludes;
use std::collections::BTreeMap;
use std::fs::{self, Metadata};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Stat {
    pub size: u64,
    /// Milliseconds since 1970.
    pub modified: i64,
}

impl Stat {
    pub fn of(metadata: &Metadata) -> std::io::Result<Self> {
        let modified = match metadata.modified()?.duration_since(UNIX_EPOCH) {
            Ok(after) => i64::try_from(after.as_millis()).unwrap_or(i64::MAX),
            Err(before) => -i64::try_from(before.duration().as_millis()).unwrap_or(i64::MAX),
        };
        Ok(Self {
            size: metadata.len(),
            modified,
        })
    }
}

/// All paths are relative to `root`.
#[derive(Debug, Default)]
pub struct Tree {
    pub root: PathBuf,
    pub files: BTreeMap<PathBuf, Stat>,
    /// Links and junctions, with what they point to.
    pub links: BTreeMap<PathBuf, PathBuf>,
    /// Files and folders that could not be looked at, and why. Nothing is known
    /// about what is inside such a folder.
    pub blocked: BTreeMap<PathBuf, String>,
    /// Folders of the system, and things that are no files, such as sockets.
    pub skipped: Vec<PathBuf>,
    pub excluded: u64,
}

impl Tree {
    /// The newest date of any file.
    pub fn newest(&self) -> Option<i64> {
        self.files.values().map(|stat| stat.modified).max()
    }

    pub fn is_blocked(&self, path: &Path) -> bool {
        path.ancestors().any(|part| self.blocked.contains_key(part))
    }

    pub fn is_behind_link(&self, path: &Path) -> bool {
        path.ancestors().any(|part| self.links.contains_key(part))
    }
}

/// Found at the top of a drive. Not the user's files, and mostly unreadable.
const OF_THE_SYSTEM: [&str; 3] = ["System Volume Information", "$RECYCLE.BIN", "lost+found"];

/// The real path, so that two names for one folder can be told, and so that
/// Windows accepts long paths and odd names below it.
pub fn real(path: &Path) -> Result<PathBuf, String> {
    let describe = |e| format!("cannot open {}: {e}", path.display());
    let metadata = fs::metadata(path).map_err(describe)?;
    if !metadata.is_dir() {
        return Err(format!("{} is not a folder", path.display()));
    }
    // Some virtual drives cannot answer this.
    fs::canonicalize(path)
        .or_else(|_| std::path::absolute(path))
        .map_err(describe)
}

pub fn walk(root: PathBuf, excludes: &Excludes) -> Result<Tree, String> {
    let mut tree = Tree {
        root,
        ..Tree::default()
    };
    let mut folders = vec![PathBuf::new()];
    while let Some(folder) = folders.pop() {
        if let Err(e) = list(&mut tree, &mut folders, &folder, excludes) {
            if folder.as_os_str().is_empty() {
                return Err(format!("cannot read {}: {e}", tree.root.display()));
            }
            tree.blocked.insert(folder, e.to_string());
        }
    }
    Ok(tree)
}

fn list(
    tree: &mut Tree,
    folders: &mut Vec<PathBuf>,
    folder: &Path,
    excludes: &Excludes,
) -> std::io::Result<()> {
    // An error halfway makes the whole folder blocked: a name that was not
    // listed must not count as missing.
    for entry in fs::read_dir(tree.root.join(folder))? {
        let entry = entry?;
        let path = folder.join(entry.file_name());
        if excludes.matches(&path) {
            tree.excluded += 1;
            continue;
        }
        // Does not follow links.
        let metadata = match entry.metadata() {
            Ok(metadata) => metadata,
            Err(e) => {
                tree.blocked.insert(path, e.to_string());
                continue;
            }
        };
        let kind = metadata.file_type();
        if kind.is_symlink() {
            match fs::read_link(entry.path()) {
                Ok(target) => tree.links.insert(path, target).map(|_| ()),
                Err(e) => tree.blocked.insert(path, e.to_string()).map(|_| ()),
            };
        } else if kind.is_dir() {
            if is_of_the_system(&path) {
                tree.skipped.push(path);
            } else {
                folders.push(path);
            }
        } else if !kind.is_file() {
            tree.skipped.push(path);
        } else if is_online_only(&metadata) {
            let why = "only stored online; checking would download it";
            tree.blocked.insert(path, why.into());
        } else {
            match Stat::of(&metadata) {
                Ok(stat) => tree.files.insert(path, stat).map(|_| ()),
                Err(e) => tree.blocked.insert(path, e.to_string()).map(|_| ()),
            };
        }
    }
    Ok(())
}

/// Only directly below the folder that was given.
pub fn is_of_the_system(path: &Path) -> bool {
    path.to_str()
        .is_some_and(|name| OF_THE_SYSTEM.iter().any(|s| s.eq_ignore_ascii_case(name)))
}

#[cfg(windows)]
fn is_online_only(metadata: &Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    const OFFLINE: u32 = 0x1000;
    const RECALL_ON_OPEN: u32 = 0x4_0000;
    const RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
    metadata.file_attributes() & (OFFLINE | RECALL_ON_OPEN | RECALL_ON_DATA_ACCESS) != 0
}

#[cfg(not(windows))]
fn is_online_only(_: &Metadata) -> bool {
    false
}
