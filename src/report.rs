//! What the user sees.

use crate::compare::{Finding, Outcome};
use crate::judge::{Class, Verdict};
use anstyle::{AnsiColor, Style};
use serde_json::{Value, json};
use std::fmt::Write;
use std::path::PathBuf;

const SHOWN: usize = 10;
const WIDTH: usize = 88;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mode {
    Folders,
    /// Sizes and dates only.
    Quick,
    Record,
}

pub struct Report {
    pub outcome: Outcome,
    pub mode: Mode,
    /// The folder that is being judged, as the user wrote it.
    pub subject: String,
    /// The newest date in it.
    pub newest: Option<i64>,
    pub skipped: Vec<PathBuf>,
    pub excluded: u64,
    /// More to know, in whole sentences.
    pub notes: Vec<String>,
}

impl Report {
    pub fn text(&self, all: bool) -> String {
        let verdict = self.outcome.verdict();
        let (label, color) = match (verdict, self.mode) {
            (Verdict::Matches, Mode::Quick) => ("LOOKS THE SAME", AnsiColor::Yellow),
            (Verdict::Matches, _) => ("MATCHES", AnsiColor::Green),
            (Verdict::NotUpToDate, Mode::Record) => ("CHANGED SINCE", AnsiColor::Yellow),
            (Verdict::NotUpToDate, _) => ("NOT UP TO DATE", AnsiColor::Yellow),
            (Verdict::Problems, _) => ("PROBLEMS FOUND", AnsiColor::Red),
        };
        let style = Style::new().bold().fg_color(Some(color.into()));
        let mut out = format!("{style}{label}{style:#}  {}\n", clean(&self.subject));
        wrap(&mut out, 4, &self.summary(verdict));
        if let Some(newest) = self.newest {
            wrap(
                &mut out,
                4,
                &format!("Its newest file is from {}.", day(newest)),
            );
        }

        let mut rest = &self.outcome.findings[..];
        while let Some(first) = rest.first() {
            let end = rest.partition_point(|finding| finding.class == first.class);
            let (group, others) = rest.split_at(end);
            self.group(&mut out, group, all);
            rest = others;
        }
        self.notes(&mut out);
        out
    }

    fn summary(&self, verdict: Verdict) -> String {
        let same = format!(
            "{} ({})",
            files(self.outcome.same),
            bytes(self.outcome.same_bytes)
        );
        let problems = self.count(Verdict::Problems);
        let stale = self.count(Verdict::NotUpToDate);
        match (verdict, self.mode) {
            (Verdict::Matches, Mode::Folders) => format!("Compared every byte of {same}."),
            (Verdict::Matches, Mode::Record) => format!("Nothing has changed in {same}."),
            (Verdict::Matches | Verdict::NotUpToDate, Mode::Quick) => {
                format!(
                    "Same size and date: {same}. Not up to date: {stale}. Contents were not read."
                )
            }
            (Verdict::NotUpToDate, _) => {
                format!("The same: {same}. Different or not there: {stale}.")
            }
            (Verdict::Problems, _) => {
                format!("Needs a look: {problems}. Only out of date: {stale}. The same: {same}.")
            }
        }
    }

    fn count(&self, verdict: Verdict) -> usize {
        let findings = self.outcome.findings.iter();
        findings.filter(|f| f.class.verdict() == verdict).count()
    }

    fn group(&self, out: &mut String, group: &[Finding], all: bool) {
        let class = group[0].class;
        let (title, meaning) = describe(class, self.mode);
        let color = match class.verdict() {
            Verdict::Problems => Some(AnsiColor::Red.into()),
            Verdict::NotUpToDate => Some(AnsiColor::Yellow.into()),
            Verdict::Matches => None,
        };
        let style = Style::new().bold().fg_color(color);
        let _ = writeln!(out, "\n  {style}{title}{style:#}: {}", group.len());
        wrap(out, 4, meaning);
        let shown = if all { group.len() } else { SHOWN };
        for finding in group.iter().take(shown) {
            // Never wrapped, so that a path can be copied.
            let _ = writeln!(out, "      {}", clean(&finding.path.to_string_lossy()));
            if !finding.detail.is_empty() {
                let _ = writeln!(out, "        {}", clean(&finding.detail));
            }
        }
        if group.len() > shown {
            let _ = writeln!(
                out,
                "      and {} more (--all lists them)",
                group.len() - shown
            );
        }
    }

    fn notes(&self, out: &mut String) {
        let mut notes = self.notes.clone();
        if self.outcome.links > 0 {
            notes.push(format!(
                "Links that are the same: {}. The files they lead to were not checked.",
                self.outcome.links
            ));
        }
        if !self.skipped.is_empty() {
            let names = self
                .skipped
                .iter()
                .take(5)
                .map(|path| path.to_string_lossy());
            let names: Vec<_> = names.collect();
            let more = if self.skipped.len() > 5 {
                " and more"
            } else {
                ""
            };
            notes.push(format!("Skipped: {}{more}.", names.join(", ")));
        }
        if self.excluded > 0 {
            notes.push(format!("Left out by --exclude: {}.", self.excluded));
        }
        if !notes.is_empty() {
            out.push('\n');
        }
        for note in notes {
            wrap(out, 4, &note);
        }
    }

    pub fn json(&self) -> Value {
        let findings: Vec<Value> = self
            .outcome
            .findings
            .iter()
            .map(|f| {
                json!({
                    "class": id(f.class),
                    "path": f.path.to_string_lossy(),
                    "detail": f.detail,
                })
            })
            .collect();
        let verdict = match self.outcome.verdict() {
            Verdict::Matches => "matches",
            Verdict::NotUpToDate => "not_up_to_date",
            Verdict::Problems => "problems",
        };
        json!({
            "folder": self.subject,
            "verdict": verdict,
            "contents_read": self.mode != Mode::Quick,
            "same_files": self.outcome.same,
            "same_bytes": self.outcome.same_bytes,
            "same_links": self.outcome.links,
            "newest": self.newest.map(day),
            "excluded": self.excluded,
            "notes": self.notes,
            "skipped": self.skipped.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>(),
            "findings": findings,
        })
    }
}

fn describe(class: Class, mode: Mode) -> (&'static str, &'static str) {
    let is_record = mode == Mode::Record;
    match class {
        Class::Damaged if is_record => (
            "Damaged",
            "The content changed, but the date did not. Replace it from another copy.",
        ),
        Class::Damaged => (
            "Damaged",
            "Same size and date, other content, so one of the two is damaged. Where it does not \
             say which, open both before you copy one over the other.",
        ),
        Class::Unfinished if is_record => ("Unfinished", "Now empty, or without a real date."),
        Class::Unfinished => (
            "Unfinished",
            "The copy is cut off, empty or without a real date. Copy it again.",
        ),
        Class::Missing if is_record => ("Missing", "Recorded, but no longer there."),
        Class::Missing => (
            "Missing",
            "Not in the backup, though it has newer files than these.",
        ),
        Class::Newer if is_record => ("Older", "Replaced by something with an earlier date."),
        Class::Newer => (
            "Newer in the backup",
            "Other content, and dated later than the original. A bad copy, or someone edited it \
             in the backup.",
        ),
        Class::NoCopy => (
            "Not a copy",
            "Both names lead to the same data on one drive. If it goes, both are gone.",
        ),
        Class::Unreadable => (
            "Not checked",
            "These could not be read, so nothing is known.",
        ),
        Class::Changed if is_record => ("Changed", "Edited or replaced since the record was made."),
        Class::Changed => (
            "Changed since",
            "The original is newer. Normal if you edited it after the last backup.",
        ),
        Class::NotYet => (
            "Not backed up",
            "Newer than everything in the backup. Normal if you added them after the last backup, \
             and a sign of trouble if you did not.",
        ),
        Class::Moved => (
            "Moved",
            "The same file is in the backup under another name.",
        ),
        Class::Link => (
            "Links",
            "The backup does not have the same link here. What it leads to was not checked.",
        ),
        Class::Extra if is_record => ("New", "Not in the record, so not checked."),
        Class::Extra => (
            "Only in the backup",
            "Normal if you deleted or renamed the originals.",
        ),
    }
}

fn id(class: Class) -> &'static str {
    match class {
        Class::Damaged => "damaged",
        Class::Unfinished => "unfinished",
        Class::Missing => "missing",
        Class::Newer => "unexpected_date",
        Class::NoCopy => "not_a_copy",
        Class::Unreadable => "not_checked",
        Class::Changed => "changed",
        Class::NotYet => "not_backed_up",
        Class::Moved => "moved",
        Class::Link => "link",
        Class::Extra => "extra",
    }
}

pub fn files(count: u64) -> String {
    format!("{count} file{}", if count == 1 { "" } else { "s" })
}

pub fn bytes(count: u64) -> String {
    let mut value = count as f64;
    for unit in ["bytes", "KB", "MB", "GB"] {
        if value < 1024.0 {
            let digits = usize::from(unit != "bytes");
            return format!("{value:.digits$} {unit}");
        }
        value /= 1024.0;
    }
    format!("{value:.1} TB")
}

/// `YYYY-MM-DD` in UTC, by Howard Hinnant's civil_from_days.
pub fn day(milliseconds: i64) -> String {
    let z = milliseconds.div_euclid(86_400_000) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

pub fn wrap(out: &mut String, indent: usize, text: &str) {
    let text = clean(text);
    let mut line = String::new();
    for word in text.split(' ') {
        let length = line.chars().count() + 1 + word.chars().count();
        if !line.is_empty() && indent + length > WIDTH {
            let _ = writeln!(out, "{:indent$}{line}", "");
            line.clear();
        } else if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    let _ = writeln!(out, "{:indent$}{line}", "");
}

/// A file name must not move the cursor, change colours or reverse the text
/// around it.
pub fn clean(text: &str) -> String {
    let is_hidden = |c: char| {
        c.is_control()
            || matches!(c, '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}'
                | '\u{2060}'..='\u{206f}' | '\u{061c}' | '\u{feff}')
    };
    text.chars()
        .map(|c| if is_hidden(c) { '\u{fffd}' } else { c })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_things() {
        assert_eq!(bytes(0), "0 bytes");
        assert_eq!(bytes(1536), "1.5 KB");
        assert_eq!(bytes(5 << 40), "5.0 TB");
        assert_eq!(day(0), "1970-01-01");
        assert_eq!(day(-1), "1969-12-31");
        assert_eq!(day(1_796_774_050_000), "2026-12-08");
        assert_eq!(clean("a\x1b[2Jb\u{202e}"), "a\u{fffd}[2Jb\u{fffd}");
    }
}
