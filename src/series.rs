//! Which files in a folder are the same backup from different days.

use std::path::{Path, PathBuf};

/// The path with its date and time replaced by `#`. Other numbers stay, so that `db1` and
/// `db2` are two things. When in doubt two files are different, and both get checked.
pub fn series(path: &Path) -> PathBuf {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    path.with_file_name(without_date(&name))
}

/// A run of digits and where it is.
struct Run {
    start: usize,
    end: usize,
}

fn without_date(name: &str) -> String {
    let bytes = name.as_bytes();
    let mut runs: Vec<Run> = Vec::new();
    for (i, b) in bytes.iter().enumerate() {
        if !b.is_ascii_digit() {
            continue;
        }
        match runs.last_mut() {
            Some(run) if run.end == i => run.end = i + 1,
            _ => runs.push(Run {
                start: i,
                end: i + 1,
            }),
        }
    }
    let length = |i: usize| runs.get(i).map_or(0, |r: &Run| r.end - r.start);
    // whether run i + 1 follows run i after a single separator
    let joined = |i: usize| {
        runs.get(i + 1).is_some_and(|next| {
            next.start == runs[i].end + 1 && b"-_.:T ".contains(&bytes[runs[i].end])
        })
    };
    let is_year = |i: usize| {
        length(i) == 4 && matches!(&bytes[runs[i].start..runs[i].start + 2], b"19" | b"20")
    };

    let mut out = String::new();
    let (mut i, mut copied) = (0, 0);
    while i < runs.len() {
        // How many runs the date takes.
        let mut taken = if length(i) >= 6 {
            1
        } else if is_year(i) && joined(i) && length(i + 1) == 2 {
            if joined(i + 1) && length(i + 2) == 2 {
                3
            } else {
                2
            }
        } else if length(i) == 2
            && joined(i)
            && length(i + 1) == 2
            && joined(i + 1)
            && is_year(i + 2)
        {
            3
        } else {
            i += 1;
            continue;
        };
        // And the time after it.
        while joined(i + taken - 1) && matches!(length(i + taken), 2 | 4 | 6) {
            taken += 1;
        }
        out.push_str(&name[copied..runs[i].start]);
        out.push('#');
        copied = runs[i + taken - 1].end;
        i += taken;
    }
    out.push_str(&name[copied..]);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_go_and_other_numbers_stay() {
        for (name, want) in [
            ("db-2026-12-23.sql.gz", "db-#.sql.gz"),
            ("db_20261223_0300.sql", "db_#.sql"),
            ("db-2026-12-23T03:00:00.sql", "db-#.sql"),
            ("db 23.12.2026.zip", "db #.zip"),
            ("site-2026-12.tar", "site-#.tar"),
            ("1798000000_2026_12_23_18.1_gitlab.tar", "#.1_gitlab.tar"),
            ("db1-2026-12-23.sql", "db1-#.sql"),
            ("server01-20261223.zip", "server01-#.zip"),
            // could be numbered backups or numbered servers
            ("backup-2.zip", "backup-2.zip"),
            ("web-10-20.zip", "web-10-20.zip"),
            ("db-mon.sql.gz", "db-mon.sql.gz"),
            ("größe-2026-12-23.zip", "größe-#.zip"),
            ("20261223", "#"),
            ("", ""),
        ] {
            assert_eq!(without_date(name), want, "{name}");
        }
        let in_folder = |f: &str| series(&Path::new(f).join("a-2026-12-23.zip"));
        assert_ne!(in_folder("x"), in_folder("y"));
    }
}
