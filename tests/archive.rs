//! The whole program on real archives.

use flate2::{Compression, write::GzEncoder};
use serde_json::Value;
use std::fs;
use std::io::{Cursor, Write};
use std::path::PathBuf;
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};
use tempfile::TempDir;

const T: u64 = 1_700_000_000;

const FILES: [(&str, &str); 3] = [
    ("one.txt", "one"),
    ("sub/two.txt", "two"),
    ("sub/deep/three.txt", "three"),
];

struct Place(TempDir);

impl Place {
    /// A folder `a` with three files.
    fn new() -> Self {
        let place = Self(tempfile::tempdir().unwrap());
        for (name, content) in FILES {
            place.original(name, content, T);
        }
        place
    }

    fn path(&self, name: &str) -> PathBuf {
        self.0.path().join(name)
    }

    fn original(&self, name: &str, content: &str, time: u64) {
        let path = self.path("a").join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, content).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(time))
            .unwrap();
    }

    fn put(&self, name: &str, content: &[u8]) {
        fs::write(self.path(name), content).unwrap();
    }

    fn run(&self, args: &[&str]) -> (i32, Value, String) {
        let output = Command::new(env!("CARGO_BIN_EXE_verify-backup"))
            .args(args)
            .arg("--json")
            .current_dir(self.0.path())
            .output()
            .unwrap();
        (
            output.status.code().unwrap(),
            serde_json::from_slice(&output.stdout).unwrap_or(Value::Null),
            String::from_utf8_lossy(&output.stderr).into_owned(),
        )
    }

    /// The exit code, and each finding as `class path`.
    fn compare(&self, archive: &str, more: &[&str]) -> (i32, Vec<String>) {
        let (code, value, err) = self.run(&[&["a", archive], more].concat());
        let findings = value["findings"]
            .as_array()
            .unwrap_or_else(|| panic!("{err}"));
        let text = |f: &Value, key: &str| f[key].as_str().unwrap().replace('\\', "/");
        let findings = findings
            .iter()
            .map(|f| format!("{} {}", text(f, "class"), text(f, "path")));
        (code, findings.collect())
    }

    /// The exit code, the result and everything said about the first file.
    fn test(&self, archive: &str) -> (i32, String, String) {
        let (code, value, _) = self.run(&["test", archive]);
        let result = value[0]["result"].as_str().unwrap_or("").to_string();
        (code, result, value[0]["details"].to_string())
    }
}

fn tar(files: &[(&str, &str)], time: u64) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for (name, content) in files {
        let mut header = tar::Header::new_gnu();
        header.set_size(content.len() as u64);
        header.set_mode(0o644);
        header.set_mtime(time);
        tar.append_data(&mut header, name, content.as_bytes())
            .unwrap();
    }
    tar.into_inner().unwrap()
}

fn gz(content: &[u8]) -> Vec<u8> {
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(content).unwrap();
    gz.finish().unwrap()
}

fn zip(files: &[(&str, &str)]) -> Vec<u8> {
    let mut zip = zip::ZipWriter::new(Cursor::new(Vec::new()));
    for (name, content) in files {
        let options = zip::write::SimpleFileOptions::default()
            .compression_method(zip::CompressionMethod::Deflated);
        zip.start_file(*name, options).unwrap();
        zip.write_all(content.as_bytes()).unwrap();
    }
    zip.finish().unwrap().into_inner()
}

#[test]
fn good_archives_of_each_kind() {
    let p = Place::new();
    let plain = tar(&FILES, T);
    p.put("b.tar", &plain);
    p.put("b.tar.gz", &gz(&plain));
    p.put("b.zip", &zip(&FILES));
    // recognised by its content, whatever it is called
    p.put("backup", &gz(&plain));
    for name in ["b.tar", "b.tar.gz", "b.zip", "backup"] {
        assert_eq!(p.compare(name, &[]), (0, vec![]), "{name}");
        let (code, result, _) = p.test(name);
        assert_eq!((code, result.as_str()), (0, "complete"), "{name}");
    }
    assert!(p.test("b.tar").2.contains("no checksums"));
    assert!(p.test("b.zip").2.contains("checksums fit"));
}

#[test]
fn the_folder_is_found_wherever_it_is_in_the_archive() {
    let p = Place::new();
    let files: Vec<(String, &str)> = FILES
        .iter()
        .map(|(n, c)| (format!("home/me/a/{n}"), *c))
        .collect();
    let mut files: Vec<(&str, &str)> = files.iter().map(|(n, c)| (n.as_str(), *c)).collect();
    files.push(("etc/one.txt", "another"));
    p.put("b.tar", &tar(&files, T));
    let (code, value, _) = p.run(&["a", "b.tar"]);
    assert_eq!(code, 0);
    let notes = value["notes"].to_string().replace("\\\\", "/");
    assert!(
        notes.contains("home/me/a") && notes.contains("1 file"),
        "{notes}"
    );
}

#[test]
fn differences_are_judged_as_for_a_folder() {
    let p = Place::new();
    p.original("later.txt", "new", T + 90_000);
    p.original("edited.txt", "edited", T + 90_000);
    let files = [
        ("one.txt", "oNe"),
        ("sub/two.txt", "tw"),
        ("edited.txt", "before"),
        ("sub/moved.txt", "three"),
        ("extra.txt", "only here"),
    ];
    p.put("b.tgz", &gz(&tar(&files, T)));
    let (code, found) = p.compare("b.tgz", &[]);
    let want = [
        "damaged one.txt",
        "unfinished sub/two.txt",
        "changed edited.txt",
        "not_backed_up later.txt",
        "moved sub/deep/three.txt",
        "extra extra.txt",
    ];
    assert_eq!((code, found), (1, want.map(String::from).to_vec()));
    // a file that is not there, though the archive is newer
    p.put("c.tar", &tar(&FILES[..2], T + 100_000));
    let (code, found) = p.compare(
        "c.tar",
        &["--exclude", "later.txt", "--exclude", "edited.txt"],
    );
    assert_eq!(
        (code, found),
        (1, vec!["missing sub/deep/three.txt".into()])
    );
}

#[test]
fn every_way_of_being_cut_off_is_noticed() {
    let p = Place::new();
    let plain = tar(&FILES, T);
    // each file takes a header and one block: after the second file, before the end mark
    for (cut, what) in [
        (2048, "between two files"),
        (1700, "in a file"),
        (1300, "in a header"),
    ] {
        p.put("b.tar", &plain[..cut]);
        assert_eq!(p.test("b.tar").0, 1, "tar cut {what}");
        assert_eq!(p.compare("b.tar", &[]).0, 1, "tar cut {what}");
        // the same inside a gzip stream that is complete itself
        p.put("b.tar.gz", &gz(&plain[..cut]));
        assert_eq!(p.test("b.tar.gz").0, 1, "gzip of a tar cut {what}");
    }
    for (name, whole) in [("c.tar.gz", gz(&plain)), ("c.zip", zip(&FILES))] {
        for cut in 1..whole.len() {
            p.put(name, &whole[..cut]);
            // reading each one through the program would take minutes
            let read = verify_backup::archive::read(&p.path(name), &mut |_| {});
            let broken = match read {
                Err(_) => true,
                Ok(a) => match a.looked {
                    verify_backup::archive::Looked::Single { broken, .. } => broken.is_some(),
                    verify_backup::archive::Looked::Files(c) => {
                        c.broken.is_some() || !c.blocked.is_empty()
                    }
                },
            };
            assert!(broken, "{name} cut at {cut} of {}", whole.len());
        }
    }
}

#[test]
fn changed_bytes_are_noticed_where_there_are_checksums() {
    let p = Place::new();
    let text: String = (0..5000).map(|i| format!("{} ", i * 7919)).collect();
    p.original("big.txt", &text, T);
    let files = [&FILES[..], &[("big.txt", text.as_str())]].concat();
    for (name, mut bytes) in [("b.tar.gz", gz(&tar(&files, T))), ("b.zip", zip(&files))] {
        let middle = bytes.len() / 2;
        bytes[middle] ^= 0x10;
        p.put(name, &bytes);
        let (code, result, details) = p.test(name);
        assert_eq!((code, result.as_str()), (1, "broken"), "{name} {details}");
        assert_eq!(p.compare(name, &[]).0, 1, "{name}");
    }
}

#[test]
fn single_files_and_dumps() {
    let p = Place::new();
    let dump = "-- MySQL dump 10.13\nINSERT INTO a VALUES (1);\n-- Dump completed on 2026-12-20\n";
    let cut = &dump[..dump.len() - 40];
    p.put("good.sql.gz", &gz(dump.as_bytes()));
    p.put("cut.sql.gz", &gz(cut.as_bytes()));
    p.put("cut.sql", cut.as_bytes());
    p.put("nothing.gz", &gz(b""));
    p.put("empty.zip", b"");
    p.put("page.gz", b"<html>an error page saved as a backup</html>");
    p.put("inside.tar", &tar(&[("db.sql", cut)], T));
    assert_eq!(p.test("good.sql.gz").0, 0);
    for (name, why) in [
        ("cut.sql.gz", "stops before its end"),
        ("cut.sql", "stops before its end"),
        ("nothing.gz", "nothing in it"),
        ("empty.zip", "empty"),
        ("page.gz", "does not start like one"),
        ("inside.tar", "db.sql: this database dump stops"),
    ] {
        let (code, result, details) = p.test(name);
        assert_eq!((code, result.as_str()), (1, "broken"), "{name}");
        assert!(details.contains(why), "{name}: {details}");
    }
    // an archive that is not one is a problem, not a wrong question
    p.put("cut.zip", &zip(&FILES)[..100]);
    for name in ["empty.zip", "page.gz", "cut.zip"] {
        assert_eq!(
            p.compare(name, &[]),
            (1, vec![format!("unfinished {name}")])
        );
    }
    // not a folder to compare with
    assert_eq!(p.run(&["a", "good.sql.gz"]).0, 2);
}

#[test]
fn what_cannot_be_looked_into_is_never_fine() {
    let p = Place::new();
    p.put("b.rar", b"Rar!\x1a\x07 and more");
    let (code, result, details) = p.test("b.rar");
    assert_eq!((code, result.as_str()), (2, "not_checked"));
    assert!(details.contains("RAR"));
    assert_eq!(p.run(&["a", "b.rar"]).0, 2);
    p.put("notes.txt", b"just text");
    assert_eq!(p.test("notes.txt").0, 2);
    assert_eq!(p.test("not-there.zip").0, 2);
    p.put("b.zip", &zip(&FILES));
    assert_eq!(p.run(&["a", "b.zip", "--quick"]).0, 2);
}

#[test]
fn a_folder_of_backups_and_only_the_newest() {
    let p = Place::new();
    fs::create_dir(p.path("backups")).unwrap();
    for (name, age, good) in [
        ("a-2026-12-21.tar.gz", 3, false),
        ("a-2026-12-22.tar.gz", 2, true),
        ("b-2026-12-20.tar.gz", 4, true),
        ("notes.txt", 0, true),
    ] {
        let whole = gz(&tar(&FILES, T));
        let bytes = if good { &whole[..] } else { &whole[..50] };
        let path = p.path("backups").join(name);
        fs::write(&path, bytes).unwrap();
        let file = fs::File::options().write(true).open(path).unwrap();
        file.set_modified(UNIX_EPOCH + Duration::from_secs(T - age * 1000))
            .unwrap();
    }
    let (code, value, _) = p.run(&["test", "backups"]);
    assert_eq!((code, value.as_array().unwrap().len()), (1, 3));
    let (code, value, _) = p.run(&["test", "backups", "--newest"]);
    assert_eq!((code, value.as_array().unwrap().len()), (0, 2));
    // the newest file of all is good, and must not hide a bad one of another kind
    fs::write(p.path("backups/b-2026-12-20.tar.gz"), b"\x1f\x8b").unwrap();
    let old = fs::File::options()
        .write(true)
        .open(p.path("backups/b-2026-12-20.tar.gz"))
        .unwrap();
    old.set_modified(UNIX_EPOCH + Duration::from_secs(T - 9000))
        .unwrap();
    assert_eq!(p.run(&["test", "backups", "--newest"]).0, 1);
    // a folder without backups is no success
    assert_eq!(p.run(&["test", "a"]).0, 2);
}

#[test]
fn links_names_and_later_entries_in_a_tar() {
    let p = Place::new();
    let mut tar = tar::Builder::new(Vec::new());
    let mut add = |kind: tar::EntryType, name: &str, content: &str, link: &str| {
        let mut header = tar::Header::new_gnu();
        header.set_entry_type(kind);
        header.set_mode(0o644);
        header.set_mtime(T);
        if kind.is_file() {
            header.set_size(content.len() as u64);
            tar.append_data(&mut header, name, content.as_bytes())
                .unwrap();
        } else {
            header.set_size(0);
            tar.append_link(&mut header, name, link).unwrap();
        }
    };
    let long = format!("{}/x.txt", "long-folder-name".repeat(12));
    add(tar::EntryType::Regular, "one.txt", "an older version", "");
    add(tar::EntryType::Regular, "one.txt", "one", "");
    add(tar::EntryType::Regular, "sub/two.txt", "two", "");
    add(tar::EntryType::Regular, "sub/deep/three.txt", "three", "");
    add(tar::EntryType::Link, "hard.txt", "", "one.txt");
    add(tar::EntryType::Link, "lost.txt", "", "nowhere.txt");
    add(tar::EntryType::Regular, &long, "long", "");
    p.put("b.tar", &tar.into_inner().unwrap());
    p.original("hard.txt", "one", T);
    p.original(&long, "long", T);
    let (code, found) = p.compare("b.tar", &[]);
    assert_eq!((code, found), (1, vec!["not_checked lost.txt".into()]));
}
