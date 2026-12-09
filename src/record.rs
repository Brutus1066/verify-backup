//! The file that keeps a folder's hashes: one JSON object per line, with a
//! last line that shows whether the record itself is complete and undamaged.

use crate::exclude::Excludes;
use crate::walk::{Stat, is_of_the_system};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

const VERSION: u32 = 1;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Record {
    pub stat: Stat,
    pub hash: blake3::Hash,
}

#[derive(Serialize, Deserialize)]
struct First {
    #[serde(rename = "verify-backup")]
    version: u32,
}

#[derive(Serialize, Deserialize)]
struct Line {
    path: String,
    size: u64,
    modified: i64,
    blake3: String,
}

#[derive(Serialize, Deserialize)]
struct Last {
    files: usize,
    blake3: String,
}

/// With forward slashes, so that a record works on both systems. `None` for a
/// name that is not valid text.
pub fn portable(path: &Path) -> Option<String> {
    let parts: Option<Vec<&str>> = path.iter().map(|part| part.to_str()).collect();
    Some(parts?.join("/"))
}

pub fn write(text: &mut String, files: &BTreeMap<String, Record>) -> serde_json::Result<()> {
    let mut add = |line: String| {
        text.push_str(&line);
        text.push('\n');
    };
    add(serde_json::to_string(&First { version: VERSION })?);
    for (path, record) in files {
        add(serde_json::to_string(&Line {
            path: path.clone(),
            size: record.stat.size,
            modified: record.stat.modified,
            blake3: record.hash.to_string(),
        })?);
    }
    let last = serde_json::to_string(&Last {
        files: files.len(),
        blake3: blake3::hash(text.as_bytes()).to_string(),
    })?;
    text.push_str(&last);
    text.push('\n');
    Ok(())
}

pub fn parse(text: &str) -> Result<BTreeMap<PathBuf, Record>, String> {
    let first = text.lines().next().unwrap_or("");
    let first: First =
        serde_json::from_str(first).map_err(|_| "it is not a record made by verify-backup")?;
    if first.version != VERSION {
        return Err("it was made by a newer verify-backup".into());
    }
    let damaged = "the record itself is damaged or incomplete";
    let body = text.strip_suffix('\n').ok_or(damaged)?;
    let start = body.rfind('\n').ok_or(damaged)? + 1;
    let (body, last) = body.split_at(start);
    let last: Last = serde_json::from_str(last).map_err(|_| damaged)?;
    if blake3::hash(body.as_bytes()).to_string() != last.blake3 {
        return Err(damaged.into());
    }
    let mut files = BTreeMap::new();
    for line in body.lines().skip(1) {
        let line: Line = serde_json::from_str(line).map_err(|_| damaged)?;
        let record = Record {
            stat: Stat {
                size: line.size,
                modified: line.modified,
            },
            hash: blake3::Hash::from_hex(&line.blake3).map_err(|_| damaged)?,
        };
        if files.insert(PathBuf::from(line.path), record).is_some() {
            return Err(damaged.into());
        }
    }
    if files.len() != last.files || files.is_empty() {
        return Err(damaged.into());
    }
    Ok(files)
}

/// What `--exclude` leaves out of the folder must not count as missing.
pub fn leave_out(files: &mut BTreeMap<PathBuf, Record>, excludes: &Excludes) {
    let is_system = |path: &PathBuf| {
        let first = path.iter().next();
        path.iter().count() > 1 && first.is_some_and(|name| is_of_the_system(Path::new(name)))
    };
    files.retain(|path, _| !excludes.covers(path) && !is_system(path));
}

/// Where a record may go: not into the folder it describes, and not over
/// another file unless `force` says so.
pub fn check_place(output: &Path, folder: &Path, force: bool) -> Result<(), String> {
    let shown = output.display();
    let parent = match output.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent,
        _ => Path::new("."),
    };
    let parent = crate::walk::real(parent)?;
    if parent.starts_with(folder) {
        return Err(format!(
            "{shown} is inside the folder; keep the record somewhere else, best on another drive"
        ));
    }
    if fs::metadata(output).is_ok_and(|metadata| metadata.is_dir()) {
        return Err(format!("{shown} is a folder; give a file name"));
    }
    if !force && fs::symlink_metadata(output).is_ok() {
        return Err(format!("{shown} exists already; --force replaces it"));
    }
    Ok(())
}

/// Writes next to the final name first, so that an old record survives until
/// the new one is complete.
pub fn save(output: &Path, text: &str) -> Result<(), String> {
    let mut name = output.file_name().unwrap_or_default().to_os_string();
    name.push(format!(".{}.tmp", std::process::id()));
    let temporary = output.with_file_name(name);
    let write = || {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temporary)?;
        let written = file
            .write_all(text.as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        let result = written.and_then(|()| fs::rename(&temporary, output));
        if result.is_err() {
            let _ = fs::remove_file(&temporary);
        }
        result
    };
    write().map_err(|e| format!("cannot write {}: {e}", output.display()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn example() -> String {
        let record = |byte| Record {
            stat: Stat {
                size: 1,
                modified: -5,
            },
            hash: blake3::hash(&[byte]),
        };
        let files = BTreeMap::from([("a/ü \"x\".txt".into(), record(1)), ("b".into(), record(2))]);
        let mut text = String::new();
        write(&mut text, &files).unwrap();
        text
    }

    #[test]
    fn comes_back_the_same() {
        let files = parse(&example()).unwrap();
        assert_eq!(files.len(), 2);
        let record = &files[&Path::new("a").join("ü \"x\".txt")];
        assert_eq!(record.hash, blake3::hash(&[1]));
        assert_eq!((record.stat.size, record.stat.modified), (1, -5));
    }

    #[test]
    fn notices_any_damage() {
        let text = example();
        for end in (0..text.len()).filter(|&end| text.is_char_boundary(end)) {
            assert!(parse(&text[..end]).is_err(), "cut at {end}");
        }
        let lines: Vec<&str> = text.lines().collect();
        for skip in 0..lines.len() {
            let mut rest = lines.clone();
            rest.remove(skip);
            assert!(parse(&(rest.join("\n") + "\n")).is_err(), "without {skip}");
        }
        assert!(parse(&text.replace("\"size\":1", "\"size\":2")).is_err());
        assert!(
            parse(&text.replace("backup\":1", "backup\":2")).is_err_and(|e| e.contains("newer"))
        );
    }
}
