use anstyle::{AnsiColor, Style};
use clap::{Args, Parser, Subcommand};
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use verify_backup::archive::{self, Looked};
use verify_backup::compare;
use verify_backup::demo::Demo;
use verify_backup::exclude::Excludes;
use verify_backup::judge::{Class, Verdict};
use verify_backup::read;
use verify_backup::record::{self, Record};
use verify_backup::report::{Mode, Report, bytes, clean, day, files, wrap};
use verify_backup::series::series;
use verify_backup::walk::{Tree, real, walk};

/// Compare a folder with its backup by content, and see which differences mean
/// the backup cannot be trusted. The backup can be a folder or an archive: zip,
/// 7z, tar, tar.gz, tar.zst, tar.xz or tar.bz2. Never changes anything.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    after_help = "Exit codes: 0 matches, 1 problems found, 2 error, 3 only out of date

Examples:
  verify-backup D:\\Photos G:\\Backup\\Photos
  verify-backup /home/me/photos /backup/photos.tar.gz
  verify-backup test /backup --newest
  verify-backup record G:\\Backup -o C:\\records\\backup.vb
  verify-backup check G:\\Backup C:\\records\\backup.vb
  verify-backup demo                        made-up files, to see the answers"
)]
struct Cli {
    #[command(subcommand)]
    command: Option<Command>,
    #[command(flatten)]
    compare: Compare,
}

#[derive(Args)]
struct Compare {
    /// The folder with the originals
    #[arg(required = true)]
    original: Option<PathBuf>,
    /// The folder with their copies, or an archive of them
    #[arg(required = true)]
    backup: Option<PathBuf>,
    /// Compare only sizes and dates. Fast, but finds no damage
    #[arg(long)]
    quick: bool,
    #[command(flatten)]
    options: Options,
}

#[derive(Args)]
struct Options {
    /// Leave out names such as "*.tmp" or "node_modules" (repeatable)
    #[arg(long, value_name = "PATTERN")]
    exclude: Vec<String>,
    /// List every file, not just the first 10 of each kind
    #[arg(long)]
    all: bool,
    /// Machine-readable output
    #[arg(long)]
    json: bool,
    /// Say nothing unless there are problems, for a nightly job
    #[arg(short, long, conflicts_with = "json")]
    quiet: bool,
}

#[derive(Subcommand)]
enum Command {
    /// See whether archives and database dumps are complete, without the originals
    Test {
        /// Archives, compressed files and .sql files, or folders with them
        #[arg(required = true)]
        paths: Vec<PathBuf>,
        /// Only the newest of those whose names differ just in the date
        #[arg(long)]
        newest: bool,
        /// Machine-readable output
        #[arg(long)]
        json: bool,
        /// Say nothing about those that are complete, for a nightly job
        #[arg(short, long, conflicts_with = "json")]
        quiet: bool,
    },
    /// Save the hashes of a folder, to check it later without the originals
    Record {
        folder: PathBuf,
        /// The file to write, outside the folder
        #[arg(short, long, value_name = "FILE")]
        output: PathBuf,
        /// Replace an existing file
        #[arg(long)]
        force: bool,
        /// Leave out names such as "*.tmp" or "node_modules" (repeatable)
        #[arg(long, value_name = "PATTERN")]
        exclude: Vec<String>,
    },
    /// Compare a made-up folder with its backup, to see what the answers look like
    Demo,
    /// See whether a folder is still what was recorded
    Check {
        folder: PathBuf,
        /// The file made by `record`
        record: PathBuf,
        #[command(flatten)]
        options: Options,
    },
}

fn main() -> ExitCode {
    let cli = Cli::parse();
    let result = match cli.command {
        None => run_compare(&cli.compare),
        Some(Command::Test {
            paths,
            newest,
            json,
            quiet,
        }) => run_test(&paths, newest, json, quiet),
        Some(Command::Demo) => run_demo(),
        Some(Command::Record {
            folder,
            output,
            force,
            exclude,
        }) => run_record(&folder, &output, force, &exclude),
        Some(Command::Check {
            folder,
            record,
            options,
        }) => run_check(&folder, &record, &options),
    };
    result.unwrap_or_else(|error| {
        let _ = writeln!(anstream::stderr(), "error: {}", clean(&error));
        ExitCode::from(2)
    })
}

fn run_demo() -> Result<ExitCode, String> {
    let demo = Demo::new().map_err(|e| format!("cannot make the files for the demo: {e}"))?;
    let _ = run_compare(&Compare {
        original: Some(demo.original()),
        backup: Some(demo.backup()),
        quick: false,
        options: Options {
            exclude: Vec::new(),
            all: false,
            json: false,
            quiet: false,
        },
    })?;
    Ok(ExitCode::SUCCESS)
}

fn run_compare(args: &Compare) -> Result<ExitCode, String> {
    let (Some(original), Some(backup)) = (&args.original, &args.backup) else {
        return Err("give the folder and its backup".into());
    };
    let excludes = Excludes::new(&args.options.exclude)?;
    if backup.is_file() {
        if args.quick {
            return Err("--quick works with two folders; an archive has to be read".into());
        }
        return run_archive(original, backup, &excludes, &args.options);
    }
    let (a, b) = (real(original)?, real(backup)?);
    if a == b {
        return Err("both are the same folder".into());
    }
    if a.starts_with(&b) || b.starts_with(&a) {
        return Err("one folder is inside the other; compare the matching folders".into());
    }
    let mut status = Status::new();
    status.say("Listing files...");
    // Two drives can be listed at the same time.
    let (a, b) = std::thread::scope(|scope| {
        let other = scope.spawn(|| walk(b, &excludes));
        let a = walk(a, &excludes);
        let b = other
            .join()
            .unwrap_or_else(|_| Err("listing failed".into()));
        (a, b)
    });
    status.clear();
    let (a, b) = (a?, b?);
    // An unplugged drive can look like an empty folder.
    if a.files.is_empty() && a.blocked.is_empty() {
        return Err(format!("{} has no files to compare", original.display()));
    }
    if !args.quick {
        status.say("Waiting until everything is on the drives...");
        read::write_out(&a.root);
        read::write_out(&b.root);
    }
    let total = total(&a);
    let outcome = compare::folders(&a, &b, args.quick, &mut |done| status.progress(done, total));
    status.clear();
    let newest = b.newest();
    let mut skipped = [a.skipped, b.skipped].concat();
    skipped.sort();
    skipped.dedup();
    let report = Report {
        outcome,
        mode: if args.quick {
            Mode::Quick
        } else {
            Mode::Folders
        },
        subject: backup.display().to_string(),
        newest,
        skipped,
        excluded: a.excluded + b.excluded,
        notes: if b.files.is_empty() && b.blocked.is_empty() {
            vec!["There are no files in the backup folder. Is the drive connected?".into()]
        } else {
            Vec::new()
        },
    };
    Ok(show(&report, &args.options))
}

fn run_archive(
    original: &Path,
    backup: &Path,
    excludes: &Excludes,
    options: &Options,
) -> Result<ExitCode, String> {
    let tree = walk(real(original)?, excludes)?;
    if tree.files.is_empty() && tree.blocked.is_empty() {
        return Err(format!("{} has no files to compare", original.display()));
    }
    let mut status = Status::new();
    let total = total(&tree);
    read::write_out(&tree.root);
    read::write_out(backup);
    // They are usually on two drives.
    let (hashes, archive) = std::thread::scope(|scope| {
        let other = scope.spawn(|| archive::read(backup, &mut |_| {}));
        let hashes = compare::hash_all(&tree, &mut |done| status.progress(done, total));
        status.say("Reading the archive...");
        let archive = other
            .join()
            .unwrap_or_else(|_| Err("reading the archive failed".into()));
        (hashes, archive)
    });
    status.clear();
    let name = Path::new(backup.file_name().unwrap_or(backup.as_os_str()));
    let archive = archive?;
    let has_checksums = archive.has_checksums;
    let contents = match archive.looked {
        Looked::Files(c) if c.broken.is_none() || !c.files.is_empty() => c,
        // Nothing in it can be compared, and why is all there is to say.
        Looked::Files(c) => return Ok(show(&unusable(backup, name, c.broken), options)),
        Looked::Single {
            broken: Some(why), ..
        } => return Ok(show(&unusable(backup, name, Some(why)), options)),
        Looked::Single { .. } => {
            return Err(format!(
                "{} holds a single file, not a folder; \"verify-backup test\" checks that it is complete",
                backup.display()
            ));
        }
    };
    let folder = archive::matching_folder(&contents, tree.files.keys());
    let (mut contents, outside) = archive::inside(contents, &folder);
    let before = contents.files.len();
    contents.files.retain(|path, _| !excludes.covers(path));
    contents.blocked.retain(|path, _| !excludes.covers(path));
    let left_out = (before - contents.files.len()) as u64;

    let mut notes = Vec::new();
    if !folder.as_os_str().is_empty() {
        notes.push(format!(
            "Compared with the folder {} in the archive.",
            folder.display()
        ));
    }
    if outside > 0 {
        notes.push(format!("Elsewhere in the archive: {}.", files(outside)));
    }
    let report = Report {
        outcome: compare::with_archive(&tree, &hashes, &contents, name, has_checksums),
        mode: Mode::Folders,
        subject: backup.display().to_string(),
        newest: contents.newest(),
        skipped: tree.skipped,
        excluded: tree.excluded + left_out,
        notes,
    };
    Ok(show(&report, options))
}

fn unusable(backup: &Path, name: &Path, why: Option<String>) -> Report {
    Report {
        outcome: compare::Outcome {
            findings: vec![compare::Finding {
                class: Class::Unfinished,
                path: name.into(),
                detail: why.unwrap_or_default(),
            }],
            ..compare::Outcome::default()
        },
        mode: Mode::Folders,
        subject: backup.display().to_string(),
        newest: None,
        skipped: Vec::new(),
        excluded: 0,
        notes: Vec::new(),
    }
}

/// The files to test: those named, and those in a folder that look like a backup. Also how many
/// were left out for a newer one.
fn to_test(paths: &[PathBuf], newest: bool) -> Result<(Vec<PathBuf>, usize), String> {
    let mut found = Vec::new();
    let mut older = 0;
    for path in paths {
        if !path.is_dir() {
            found.push(path.clone());
            continue;
        }
        let tree = walk(real(path)?, &Excludes::default())?;
        if let Some((blocked, why)) = tree.blocked.iter().next() {
            return Err(format!(
                "cannot look at {}: {why}",
                path.join(blocked).display()
            ));
        }
        let mut here: Vec<_> = tree
            .files
            .iter()
            .filter(|(p, _)| archive::is_candidate(p))
            .collect();
        if here.is_empty() {
            return Err(format!("{} has no archives or dumps", path.display()));
        }
        if newest {
            // Not just the newest of all: a good archive of the photos would hide a bad dump.
            let mut newest = BTreeMap::new();
            for (path, stat) in &here {
                let one = newest.entry(series(path)).or_insert((*path, *stat));
                if (stat.modified, *path) > (one.1.modified, one.0) {
                    *one = (*path, *stat);
                }
            }
            older += here.len() - newest.len();
            here.retain(|(path, _)| newest.values().any(|(p, _)| p == path));
        }
        found.extend(here.into_iter().map(|(p, _)| path.join(p)));
    }
    Ok((found, older))
}

fn run_test(
    paths: &[PathBuf],
    newest: bool,
    as_json: bool,
    quiet: bool,
) -> Result<ExitCode, String> {
    let (mut broken, mut unknown) = (0, 0);
    let mut results = Vec::new();
    let mut out = anstream::stdout();
    let (to_test, older) = to_test(paths, newest)?;
    for path in to_test {
        read::write_out(&path);
        let mut status = Status::new();
        let read = archive::read(&path, &mut |done| status.read(done));
        status.clear();
        let (label, color, lines) = match &read {
            Err(why) => {
                unknown += 1;
                ("NOT CHECKED", AnsiColor::Yellow, vec![why.clone()])
            }
            Ok(a) => {
                let problems = problems(&a.looked);
                if problems.is_empty() {
                    ("COMPLETE", AnsiColor::Green, vec![praise(a)])
                } else if matches!(&a.looked, Looked::Files(c) if c.is_partly_unknown()) {
                    unknown += 1;
                    ("NOT CHECKED", AnsiColor::Yellow, problems)
                } else {
                    broken += 1;
                    ("BROKEN", AnsiColor::Red, problems)
                }
            }
        };
        if as_json {
            results.push(serde_json::json!({
                "file": path.to_string_lossy(),
                "result": label.to_lowercase().replace(' ', "_"),
                "details": lines,
            }));
            continue;
        }
        if quiet && label == "COMPLETE" {
            continue;
        }
        let style = Style::new().bold().fg_color(Some(color.into()));
        let shown = clean(&path.display().to_string());
        let mut text = format!("{style}{label}{style:#}  {shown}\n");
        for line in &lines {
            wrap(&mut text, 4, line);
        }
        let _ = out.write_all(text.as_bytes());
    }
    if as_json {
        let text = format!("{:#}\n", serde_json::Value::from(results));
        let _ = out.write_all(text.as_bytes());
    } else if older > 0 && !quiet {
        let _ = writeln!(
            out,
            "Not tested, because there is a newer one: {}",
            files(older as u64)
        );
    }
    let _ = out.flush();
    Ok(ExitCode::from(match (broken, unknown) {
        (0, 0) => 0,
        (0, _) => 2,
        _ => 1,
    }))
}

fn problems(looked: &Looked) -> Vec<String> {
    const SHOWN: usize = 10;
    let c = match looked {
        Looked::Single { broken, .. } => return broken.iter().cloned().collect(),
        Looked::Files(c) => c,
    };
    let mut all: Vec<String> = c.broken.iter().cloned().collect();
    if all.is_empty() && c.files.is_empty() && c.blocked.is_empty() {
        all.push("there are no files in it".into());
    }
    let inside = c.blocked.iter().chain(&c.unfinished);
    let inside: Vec<String> = inside
        .map(|(path, why)| format!("{}: {why}", path.display()))
        .collect();
    let more = inside.len().saturating_sub(SHOWN);
    all.extend(inside.into_iter().take(SHOWN));
    if more > 0 {
        all.push(format!("and {more} more"));
    }
    all
}

fn praise(a: &archive::Archive) -> String {
    let (what, newest) = match &a.looked {
        Looked::Single { size, .. } => (bytes(*size), None),
        Looked::Files(c) => (
            format!("{} ({})", files(c.files.len() as u64), bytes(c.size())),
            c.newest(),
        ),
    };
    let newest = newest.map_or(String::new(), |n| {
        format!(" Its newest file is from {}.", day(n))
    });
    let checksums = if a.has_checksums {
        "and the checksums fit"
    } else {
        "but this format has no checksums, so changed content would not show"
    };
    format!("Read to the end: {what}, {checksums}.{newest}")
}

fn run_record(
    folder: &Path,
    output: &Path,
    force: bool,
    exclude: &[String],
) -> Result<ExitCode, String> {
    let excludes = Excludes::new(exclude)?;
    let root = real(folder)?;
    record::check_place(output, &root, force)?;
    let tree = walk(root, &excludes)?;
    let mut status = Status::new();
    read::write_out(&tree.root);
    let total = total(&tree);
    let mut done = 0;
    let mut failed: Vec<(&Path, String)> = tree
        .blocked
        .iter()
        .map(|(path, why)| (path.as_path(), why.clone()))
        .collect();
    let mut records = BTreeMap::new();
    for (path, stat) in &tree.files {
        status.progress(done, total);
        done += stat.size;
        let Some(name) = record::portable(path) else {
            failed.push((path, "its name is not valid text".into()));
            continue;
        };
        match read::hash(&tree.root.join(path)) {
            Ok((hash, stat)) => {
                records.insert(name, Record { stat, hash });
            }
            Err(e) => failed.push((path, e.to_string())),
        }
    }
    status.clear();
    if records.is_empty() {
        return Err(format!(
            "{} has no files that can be read",
            folder.display()
        ));
    }
    let mut text = String::new();
    record::write(&mut text, &records).map_err(|e| e.to_string())?;
    // Hashing can take hours. Look again before writing.
    record::check_place(output, &tree.root, force)?;
    record::save(output, &text)?;

    let size = records.values().map(|record| record.stat.size).sum();
    let mut out = anstream::stdout().lock();
    let shown = clean(&output.display().to_string());
    let count = files(records.len() as u64);
    let _ = writeln!(out, "Recorded {count} ({}) in {shown}", bytes(size));
    if !tree.links.is_empty() {
        let _ = writeln!(out, "Links were left out: {}", tree.links.len());
    }
    if failed.is_empty() {
        return Ok(ExitCode::SUCCESS);
    }
    let _ = writeln!(out, "Could not be read, so not recorded: {}", failed.len());
    for (path, why) in failed {
        let line = format!("{}: {why}", path.display());
        let _ = writeln!(out, "  {}", clean(&line));
    }
    Ok(ExitCode::from(1))
}

fn run_check(folder: &Path, file: &Path, options: &Options) -> Result<ExitCode, String> {
    let excludes = Excludes::new(&options.exclude)?;
    let describe = |e: String| format!("cannot use {}: {e}", file.display());
    let text = std::fs::read(file).map_err(|e| describe(e.to_string()))?;
    let text = String::from_utf8(text)
        .map_err(|_| describe("it is not a record, or it is damaged".into()))?;
    let mut records = record::parse(&text).map_err(describe)?;
    record::leave_out(&mut records, &excludes);
    if records.is_empty() {
        return Err("--exclude leaves nothing to check".into());
    }
    let tree = walk(real(folder)?, &excludes)?;
    let mut status = Status::new();
    read::write_out(&tree.root);
    let total = total(&tree);
    let outcome = compare::with_record(&tree, &records, &mut |done| status.progress(done, total));
    status.clear();
    let report = Report {
        outcome,
        mode: Mode::Record,
        subject: folder.display().to_string(),
        newest: tree.newest(),
        skipped: tree.skipped,
        excluded: tree.excluded,
        notes: Vec::new(),
    };
    Ok(show(&report, options))
}

fn total(tree: &Tree) -> u64 {
    tree.files.values().map(|stat| stat.size).sum()
}

fn show(report: &Report, options: &Options) -> ExitCode {
    let text = if options.quiet && report.outcome.verdict() != Verdict::Problems {
        String::new()
    } else if options.json {
        format!("{:#}\n", report.json())
    } else {
        report.text(options.all)
    };
    let mut out = anstream::stdout().lock();
    let _ = out.write_all(text.as_bytes()).and_then(|()| out.flush());
    match report.outcome.verdict() {
        Verdict::Matches => ExitCode::SUCCESS,
        Verdict::Problems => ExitCode::from(1),
        Verdict::NotUpToDate => ExitCode::from(3),
    }
}

/// One line on the terminal that keeps changing. Nothing when redirected.
struct Status {
    is_terminal: bool,
    last: Option<Instant>,
}

impl Status {
    fn new() -> Self {
        Self {
            is_terminal: std::io::stderr().is_terminal(),
            last: None,
        }
    }

    fn say(&self, text: &str) {
        if self.is_terminal {
            let _ = write!(anstream::stderr(), "\r\x1b[K{text}");
        }
    }

    fn progress(&mut self, done: u64, total: u64) {
        let is_due = |last: Instant| last.elapsed() > Duration::from_millis(200);
        if self.last.is_none_or(is_due) {
            self.last = Some(Instant::now());
            self.say(&format!("Reading: {} of {}", bytes(done), bytes(total)));
        }
    }

    /// For an archive, whose full size is only known at its end.
    fn read(&mut self, done: u64) {
        let is_due = |last: Instant| last.elapsed() > Duration::from_millis(200);
        if self.last.is_none_or(is_due) {
            self.last = Some(Instant::now());
            self.say(&format!("Reading: {}", bytes(done)));
        }
    }

    fn clear(&self) {
        self.say("");
    }
}
