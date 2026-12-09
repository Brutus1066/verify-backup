//! What a difference means. No file access.
//!
//! When in doubt, the answer is the one that makes somebody look.

use crate::walk::Stat;

/// In the order they are shown, the worst first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Class {
    /// Same size and date, other content.
    Damaged,
    /// Cut off, empty, or marked as unfinished by the program that copied it.
    Unfinished,
    Missing,
    /// Other content, and dated later than the original.
    Newer,
    /// Both names lead to the same data on the same drive.
    NoCopy,
    Unreadable,
    /// The original was edited later.
    Changed,
    /// Not in the backup, and newer than everything in it.
    NotYet,
    /// In the backup under another name.
    Moved,
    /// A link that the backup does not have in the same way.
    Link,
    /// Only in the backup.
    Extra,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Verdict {
    Matches,
    NotUpToDate,
    Problems,
}

impl Class {
    pub fn verdict(self) -> Verdict {
        match self {
            Self::Damaged
            | Self::Unfinished
            | Self::Missing
            | Self::Newer
            | Self::NoCopy
            | Self::Unreadable => Verdict::Problems,
            Self::Changed | Self::NotYet | Self::Moved | Self::Link => Verdict::NotUpToDate,
            Self::Extra => Verdict::Matches,
        }
    }
}

const SECOND: i64 = 1000;
const HOUR: i64 = 3600 * SECOND;
/// 3 January 1980. `robocopy /Z` gives a file its full size and the date
/// 2 January 1980 until it is complete. FAT drives without a clock start there.
const FIRST_REAL_DAY: i64 = 315_705_600 * SECOND;

/// FAT drives keep dates to two seconds, and in local time, which moves them
/// by an hour between summer and winter.
pub fn same_date(a: i64, b: i64) -> bool {
    let apart = a.abs_diff(b);
    apart <= 2 * SECOND as u64 || apart.abs_diff(HOUR as u64) <= 2 * SECOND as u64
}

/// For two files whose content differs.
pub fn differing(original: Stat, copy: Stat) -> Class {
    let is_undated = copy.modified < FIRST_REAL_DAY && original.modified >= FIRST_REAL_DAY;
    if is_undated || (copy.size == 0 && original.size > 0) {
        Class::Unfinished
    } else if same_date(original.modified, copy.modified) {
        if original.size == copy.size {
            Class::Damaged
        } else {
            Class::Unfinished
        }
    } else if original.modified > copy.modified {
        Class::Changed
    } else {
        Class::Newer
    }
}

/// For a file that is only in the original folder.
pub fn absent(original: Stat, newest_in_backup: Option<i64>) -> Class {
    match newest_in_backup {
        Some(newest) if original.modified > newest + 2 * SECOND => Class::NotYet,
        _ => Class::Missing,
    }
}

/// For a file whose content is no longer what was recorded.
pub fn since_record(recorded: Stat, now: Stat) -> Class {
    let is_undated = now.modified < FIRST_REAL_DAY && recorded.modified >= FIRST_REAL_DAY;
    if is_undated || (now.size == 0 && recorded.size > 0) {
        Class::Unfinished
    } else if same_date(recorded.modified, now.modified) {
        Class::Damaged
    } else if now.modified > recorded.modified {
        Class::Changed
    } else {
        // An older version came back.
        Class::Newer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY: i64 = 24 * HOUR;
    const T: i64 = 1_700_000_000_000;

    fn stat(size: u64, modified: i64) -> Stat {
        Stat { size, modified }
    }

    #[test]
    fn dates() {
        for apart in [0, 2 * SECOND, HOUR, HOUR - 2 * SECOND, HOUR + 2 * SECOND] {
            assert!(
                same_date(T, T + apart) && same_date(T + apart, T),
                "{apart}"
            );
        }
        for apart in [3 * SECOND, HOUR - 3 * SECOND, HOUR + 3 * SECOND, 2 * HOUR] {
            assert!(!same_date(T, T + apart), "{apart}");
        }
        assert!(!same_date(i64::MIN, i64::MAX));
    }

    #[test]
    fn two_files() {
        let judge = |size, modified| differing(stat(10, T), stat(size, modified));
        assert_eq!(judge(10, T), Class::Damaged);
        assert_eq!(judge(10, T + HOUR), Class::Damaged);
        assert_eq!(judge(9, T), Class::Unfinished);
        assert_eq!(judge(10, T - DAY), Class::Changed);
        assert_eq!(judge(9, T + DAY), Class::Newer);
        // Never "just out of date".
        assert_eq!(judge(0, T - DAY), Class::Unfinished);
        for unset in [0, -11_644_473_600 * SECOND, 315_532_800 * SECOND] {
            assert_eq!(judge(10, unset), Class::Unfinished);
        }
        // Both really are that old.
        assert_eq!(differing(stat(10, DAY), stat(10, 0)), Class::Changed);
    }

    #[test]
    fn not_in_the_backup() {
        assert_eq!(absent(stat(1, T), None), Class::Missing);
        assert_eq!(absent(stat(1, T), Some(T)), Class::Missing);
        assert_eq!(absent(stat(1, T), Some(T + DAY)), Class::Missing);
        assert_eq!(absent(stat(1, T), Some(T - DAY)), Class::NotYet);
    }

    #[test]
    fn later() {
        let judge = |size, modified| since_record(stat(10, T), stat(size, modified));
        assert_eq!(judge(10, T), Class::Damaged);
        assert_eq!(judge(9, T), Class::Damaged);
        assert_eq!(judge(9, T + DAY), Class::Changed);
        assert_eq!(judge(0, T + DAY), Class::Unfinished);
        assert_eq!(judge(10, T - DAY), Class::Newer);
    }
}
