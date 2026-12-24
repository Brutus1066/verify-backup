//! The whole program on real folders.

use serde_json::Value;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::time::{Duration, SystemTime, UNIX_EPOCH};
use tempfile::TempDir;

const T: i64 = 1_700_000_000;
const DAY: i64 = 86_400;

fn set_modified(path: &Path, seconds: i64) {
    let time = UNIX_EPOCH + Duration::from_secs(seconds as u64);
    let file = fs::File::options().write(true).open(path).unwrap();
    file.set_modified(time).unwrap();
}

struct Folders {
    dir: TempDir,
}

impl Folders {
    /// Three files, and a perfect backup.
    fn new() -> Self {
        let folders = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        for side in ["a", "b"] {
            folders.put(side, "one.txt", "one", T);
            folders.put(side, "sub/two.txt", "two", T + DAY);
            folders.put(side, "sub/deep/three.txt", "three", T + 2 * DAY);
        }
        folders
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn put(&self, side: &str, name: &str, content: &str, time: i64) {
        let path = self.path(side).join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        set_modified(&path, time);
    }

    fn run(&self, args: &[&str]) -> Output {
        Command::new(env!("CARGO_BIN_EXE_verify-backup"))
            .args(args)
            .current_dir(self.dir.path())
            .output()
            .unwrap()
    }

    fn code(&self, args: &[&str]) -> i32 {
        self.run(args).status.code().unwrap()
    }

    /// The exit code, and each finding as `class path`.
    fn found(&self, args: &[&str]) -> (i32, Vec<String>) {
        let output = self.run(&[args, &["--json"]].concat());
        let value: Value = serde_json::from_slice(&output.stdout)
            .unwrap_or_else(|_| panic!("{}", String::from_utf8_lossy(&output.stderr)));
        let text = |f: &Value, key: &str| f[key].as_str().unwrap().replace('\\', "/");
        let findings = value["findings"].as_array().unwrap().iter();
        let findings = findings.map(|f| format!("{} {}", text(f, "class"), text(f, "path")));
        (output.status.code().unwrap(), findings.collect())
    }

    fn compare(&self) -> (i32, Vec<String>) {
        self.found(&["a", "b"])
    }
}

fn expect(found: (i32, Vec<String>), code: i32, findings: &[&str]) {
    assert_eq!(
        found,
        (code, findings.iter().map(|f| f.to_string()).collect())
    );
}

/// Names, contents and dates of everything.
fn snapshot(path: &Path, into: &mut Vec<(PathBuf, Vec<u8>, SystemTime)>) {
    let mut entries: Vec<_> = fs::read_dir(path).unwrap().map(|e| e.unwrap()).collect();
    entries.sort_by_key(|e| e.path());
    for entry in entries {
        let metadata = entry.metadata().unwrap();
        if metadata.is_dir() {
            snapshot(&entry.path(), into);
        } else {
            let time = metadata.modified().unwrap();
            into.push((entry.path(), fs::read(entry.path()).unwrap(), time));
        }
    }
}

#[test]
fn a_good_backup() {
    let f = Folders::new();
    let mut before = Vec::new();
    snapshot(f.dir.path(), &mut before);
    expect(f.compare(), 0, &[]);
    let text = String::from_utf8(f.run(&["a", "b"]).stdout).unwrap();
    assert!(
        text.starts_with("MATCHES  b\n") && text.contains("3 files"),
        "{text}"
    );
    let mut after = Vec::new();
    snapshot(f.dir.path(), &mut after);
    assert_eq!(before, after);
}

#[test]
fn damage() {
    let f = Folders::new();
    f.put("b", "one.txt", "onf", T);
    expect(f.compare(), 1, &["damaged one.txt"]);
    // Damage to the original looks the same, and must be found as well.
    let f = Folders::new();
    f.put("a", "one.txt", "\0\0\0", T);
    expect(f.compare(), 1, &["damaged one.txt"]);
    // Exactly what --quick cannot see, so it must not say "matches".
    assert_eq!(f.code(&["a", "b", "--quick"]), 0);
    let text = String::from_utf8(f.run(&["a", "b", "--quick"]).stdout).unwrap();
    assert!(
        text.starts_with("LOOKS THE SAME") && text.contains("not read"),
        "{text}"
    );
}

#[test]
fn bad_copies() {
    let f = Folders::new();
    f.put("b", "one.txt", "on", T);
    f.put("b", "sub/two.txt", "", T);
    f.put("b", "sub/deep/three.txt", "\0\0\0\0\0", 315_532_800);
    expect(
        f.compare(),
        1,
        &[
            "unfinished one.txt",
            "unfinished sub/deep/three.txt",
            "unfinished sub/two.txt",
        ],
    );
}

#[test]
fn normal_differences() {
    let f = Folders::new();
    f.put("a", "one.txt", "edited", T + 5 * DAY);
    f.put("a", "new.txt", "new", T + 5 * DAY);
    f.put("b", "deleted.txt", "x", T);
    expect(
        f.compare(),
        3,
        &[
            "changed one.txt",
            "not_backed_up new.txt",
            "extra deleted.txt",
        ],
    );
}

#[test]
fn missing_and_moved() {
    let f = Folders::new();
    fs::remove_file(f.path("b/one.txt")).unwrap();
    expect(f.compare(), 1, &["missing one.txt"]);
    // The folder was renamed after the backup.
    let f = Folders::new();
    fs::rename(f.path("a/sub"), f.path("a/renamed")).unwrap();
    expect(
        f.compare(),
        3,
        &["moved renamed/deep/three.txt", "moved renamed/two.txt"],
    );
    // Same size and date, but another file.
    f.put("b", "sub/two.txt", "owt", T + DAY);
    expect(
        f.compare(),
        1,
        &[
            "missing renamed/two.txt",
            "moved renamed/deep/three.txt",
            "extra sub/two.txt",
        ],
    );
}

#[test]
fn one_copy_is_found_only_once() {
    let f = Folders::new();
    f.put("a", "x1", "same", T);
    f.put("a", "x2", "same", T);
    f.put("b", "y", "same", T);
    expect(f.compare(), 1, &["missing x2", "moved x1"]);
}

#[test]
fn copied_without_dates() {
    let f = Folders::new();
    f.put("b", "one.txt", "one", T + 90 * DAY);
    expect(f.compare(), 0, &[]);
    f.put("b", "one.txt", "onf", T + 90 * DAY);
    expect(f.compare(), 1, &["unexpected_date one.txt"]);
}

#[test]
fn an_empty_backup() {
    let f = Folders::new();
    fs::create_dir(f.path("empty")).unwrap();
    let (code, findings) = f.found(&["a", "empty"]);
    assert_eq!((code, findings.len()), (1, 3));
    assert_eq!(f.code(&["empty", "b"]), 2);
}

#[test]
fn hard_links_are_no_backup() {
    let f = Folders::new();
    fs::remove_file(f.path("b/one.txt")).unwrap();
    fs::hard_link(f.path("a/one.txt"), f.path("b/one.txt")).unwrap();
    expect(f.compare(), 1, &["not_a_copy one.txt"]);
}

#[test]
fn excludes() {
    let f = Folders::new();
    f.put("a", "x.tmp", "x", T);
    f.put("a", "cache/y", "y", T);
    expect(f.compare(), 1, &["missing cache/y", "missing x.tmp"]);
    expect(
        f.found(&["a", "b", "--exclude", "*.tmp", "--exclude", "cache"]),
        0,
        &[],
    );
    assert_eq!(f.code(&["a", "b", "--exclude", "*"]), 2);
}

#[test]
fn long_paths_and_odd_names() {
    let f = Folders::new();
    let long = format!("{}/{}/ü 文 ' &.txt", "d".repeat(150), "e".repeat(150));
    for side in ["a", "b"] {
        let root = fs::canonicalize(f.path(side)).unwrap();
        let path = long.split('/').fold(root, |path, part| path.join(part));
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, side).unwrap();
        set_modified(&path, T);
    }
    expect(f.compare(), 1, &[&format!("damaged {long}")]);
}

#[test]
fn wrong_usage() {
    let f = Folders::new();
    for args in [
        &[][..],
        &["a"],
        &["a", "gone"],
        &["a", "a"],
        &["a", "./sub/../a"],
        &["a", "a/sub"],
        &["a/sub", "a"],
        &["a", "a/one.txt"],
        &["record", "a"],
        &["record", "a", "-o", "a/sub/r"],
        &["record", "a", "-o", "gone/r"],
        &["record", "a", "-o", "b"],
        &["check", "a", "a/one.txt"],
        &["a", "b", "--exclude", "../x"],
    ] {
        assert_eq!(f.code(args), 2, "{args:?}");
    }
}

#[test]
fn records() {
    let f = Folders::new();
    let check = |f: &Folders| f.found(&["check", "b", "r"]);
    assert_eq!(f.code(&["record", "b", "-o", "r"]), 0);
    expect(check(&f), 0, &[]);
    // Also for another copy of the same files.
    expect(f.found(&["check", "a", "r"]), 0, &[]);
    assert_eq!(f.code(&["record", "b", "-o", "r"]), 2, "no overwriting");
    assert_eq!(f.code(&["record", "b", "-o", "r", "--force"]), 0);

    f.put("b", "one.txt", "onf", T);
    f.put("b", "sub/two.txt", "edited", T + 9 * DAY);
    f.put("b", "new.txt", "new", T);
    fs::remove_file(f.path("b/sub/deep/three.txt")).unwrap();
    let all = [
        "damaged one.txt",
        "missing sub/deep/three.txt",
        "changed sub/two.txt",
        "extra new.txt",
    ];
    expect(check(&f), 1, &all);
    expect(
        f.found(&[
            "check",
            "b",
            "r",
            "--exclude",
            "one.txt",
            "--exclude",
            "deep",
        ]),
        3,
        &all[2..],
    );

    let text = fs::read_to_string(f.path("r")).unwrap();
    fs::write(f.path("r"), &text[..text.len() / 2]).unwrap();
    assert_eq!(f.code(&["check", "b", "r"]), 2, "half a record");
    let names = fs::read_dir(f.dir.path()).unwrap();
    assert_eq!(names.count(), 3, "no temporary files are left");
}

#[cfg(unix)]
mod unix {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn links_are_not_followed() {
        let f = Folders::new();
        symlink("one.txt", f.path("a/same")).unwrap();
        symlink("one.txt", f.path("b/same")).unwrap();
        symlink("..", f.path("a/loop")).unwrap();
        expect(f.compare(), 3, &["link loop"]);
        // The "backup" only leads back to the originals.
        fs::remove_dir_all(f.path("b/sub")).unwrap();
        symlink(f.path("a/sub"), f.path("b/sub")).unwrap();
        fs::remove_file(f.path("a/loop")).unwrap();
        expect(
            f.compare(),
            1,
            &["missing sub/deep/three.txt", "missing sub/two.txt"],
        );
    }

    #[test]
    fn unreadable_is_never_fine() {
        let f = Folders::new();
        let set = |name: &str, mode| {
            fs::set_permissions(f.path(name), fs::Permissions::from_mode(mode)).unwrap();
        };
        set("b/one.txt", 0o000);
        set("b/sub/deep", 0o000);
        if fs::read(f.path("b/one.txt")).is_ok() {
            return; // Running as root.
        }
        let found = f.compare();
        set("b/sub/deep", 0o755);
        expect(
            found,
            1,
            &[
                "not_checked one.txt",
                "not_checked sub/deep",
                "not_checked sub/deep/three.txt",
            ],
        );
    }

    #[test]
    fn a_pipe_does_not_hang_it() {
        let f = Folders::new();
        let made = Command::new("mkfifo").arg(f.path("a/pipe")).status();
        assert!(made.unwrap().success());
        expect(f.compare(), 0, &[]);
    }

    #[test]
    fn names_in_other_case_or_no_text() {
        use std::os::unix::ffi::OsStrExt;
        let f = Folders::new();
        fs::rename(f.path("b/one.txt"), f.path("b/ONE.TXT")).unwrap();
        expect(f.compare(), 0, &[]);
        if cfg!(target_os = "macos") {
            return; // it refuses such names
        }
        let odd = std::ffi::OsStr::from_bytes(b"caf\xe9");
        fs::write(f.path("a").join(odd), "x").unwrap();
        fs::write(f.path("b").join(odd), "x").unwrap();
        expect(f.compare(), 0, &[]);
        assert_eq!(f.code(&["record", "a", "-o", "r"]), 1);
    }
}

#[cfg(windows)]
#[test]
fn junctions_are_not_followed() {
    let f = Folders::new();
    fs::remove_dir_all(f.path("b/sub")).unwrap();
    let made = Command::new("cmd")
        .args(["/c", "mklink", "/J", "b\\sub", "a\\sub"])
        .current_dir(f.dir.path())
        .output();
    assert!(made.unwrap().status.success());
    expect(
        f.compare(),
        1,
        &["missing sub/deep/three.txt", "missing sub/two.txt"],
    );
}

/// The detail of the only finding.
fn detail(folders: &Folders, args: &[&str]) -> String {
    let output = folders.run(&[args, &["--json"]].concat());
    let value: Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(value["findings"].as_array().unwrap().len(), 1, "{value}");
    value["findings"][0]["detail"].as_str().unwrap().into()
}

fn fixture(name: &str) -> Vec<u8> {
    fs::read(
        Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/files")
            .join(name),
    )
    .unwrap()
}

#[test]
fn says_which_one_is_damaged_when_that_shows() {
    let folders = Folders::new();
    let both = |a: &[u8], b: &[u8]| {
        for (side, content) in [("a", a), ("b", b)] {
            let path = folders.path(side).join("one.txt");
            fs::write(&path, content).unwrap();
            set_modified(&path, T);
        }
        let text = detail(&folders, &["a", "b"]);
        assert!(text.starts_with("differs from byte "), "{text}");
        text
    };
    let good = vec![7; 20_000];
    let mut zeros = good.clone();
    zeros[4096..8192].fill(0);
    assert!(both(&good, &zeros).contains("the backup has only zeros"));
    assert!(both(&zeros, &good).contains("the original has only zeros"));
    // a changed byte in something without checksums could be on either side
    let mut other = good.clone();
    other[5000] = 8;
    assert!(!both(&good, &other).contains(';'));

    for name in ["bsdtar.zip", "bsdtar.7z", "bsdtar.tar.zst", "bsdtar.tar.gz"] {
        let good = fixture(name);
        let mut bad = good.clone();
        let middle = bad.len() / 3;
        bad[middle] ^= 1;
        assert!(
            both(&good, &bad).contains("the backup is the damaged one"),
            "{name}"
        );
        assert!(
            both(&bad, &good).contains("the original is the damaged one"),
            "{name}"
        );
        // both are damaged, so neither speaks for the other
        let mut worse = good.clone();
        worse[middle + 1] ^= 1;
        assert!(!both(&bad, &worse).contains("damaged one"), "{name}");
    }
}

#[test]
fn old_files_that_came_later() {
    let folders = Folders::new();
    folders.put("a", "scan.jpg", "x", T);
    let text = detail(&folders, &["a", "b"]);
    // not every drive knows when a file came
    let known = fs::metadata(folders.path("a").join("scan.jpg"))
        .unwrap()
        .created()
        .is_ok()
        // macOS moves this date back together with the other one
        && !cfg!(target_os = "macos");
    assert_eq!(text.contains("it came into the folder on"), known, "{text}");
}

#[test]
fn letters_written_in_two_ways() {
    let folders = Folders::new();
    folders.put("a", "f\u{fc}r.txt", "x", T);
    folders.put("b", "fu\u{308}r.txt", "x", T);
    expect(folders.compare(), 0, &[]);
}

#[test]
fn quiet_unless_there_are_problems() {
    let folders = Folders::new();
    let run = |args: &[&str]| {
        let output = folders.run(args);
        assert!(output.stderr.is_empty());
        (output.status.code().unwrap(), output.stdout.is_empty())
    };
    assert_eq!(run(&["a", "b", "--quiet"]), (0, true));
    folders.put("a", "new.txt", "new", T + 9 * DAY);
    assert_eq!(run(&["a", "b", "--quiet"]), (3, true));
    fs::remove_file(folders.path("b").join("one.txt")).unwrap();
    assert_eq!(run(&["a", "b", "--quiet"]), (1, false));

    fs::create_dir(folders.path("c")).unwrap();
    fs::write(folders.path("c/x.zip"), fixture("bsdtar.zip")).unwrap();
    assert_eq!(run(&["test", "c", "--quiet"]), (0, true));
    fs::write(folders.path("c/y.zip"), "").unwrap();
    assert_eq!(run(&["test", "c", "--quiet"]), (1, false));
}

#[test]
fn the_demo_cleans_up() {
    let folders = Folders::new();
    let output = Command::new(env!("CARGO_BIN_EXE_verify-backup"))
        .arg("demo")
        .env("TMPDIR", folders.dir.path())
        .env("TEMP", folders.dir.path())
        .env("TMP", folders.dir.path())
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success());
    for word in [
        "Damaged: 1",
        "Unfinished: 1",
        "Missing: 1",
        "Changed since: 1",
    ] {
        assert!(text.contains(word), "{word}: {text}");
    }
    let left = fs::read_dir(folders.dir.path()).unwrap().count();
    assert_eq!(left, 2, "only the two folders of this test");
}
