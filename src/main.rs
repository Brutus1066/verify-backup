use clap::{Args, Parser, Subcommand};
use std::collections::BTreeMap;
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::{Duration, Instant};
use verify_backup::compare;
use verify_backup::exclude::Excludes;
use verify_backup::judge::Verdict;
use verify_backup::read;
use verify_backup::record::{self, Record};
use verify_backup::report::{Mode, Report, bytes, clean, files};
use verify_backup::walk::{Tree, real, walk};

/// Compare a folder with its backup by content, and see which differences mean
/// the backup cannot be trusted. Never changes either folder.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    subcommand_negates_reqs = true,
    after_help = "Exit codes: 0 matches, 1 problems found, 2 error, 3 only out of date

Examples:
  verify-backup D:\\Photos G:\\Backup\\Photos
  verify-backup record G:\\Backup -o C:\\records\\backup.vb
  verify-backup check G:\\Backup C:\\records\\backup.vb"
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
    /// The folder with their copies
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
}

#[derive(Subcommand)]
enum Command {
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

fn run_compare(args: &Compare) -> Result<ExitCode, String> {
    let (Some(original), Some(backup)) = (&args.original, &args.backup) else {
        return Err("give the folder and its backup".into());
    };
    let excludes = Excludes::new(&args.options.exclude)?;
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
    };
    Ok(show(&report, &args.options))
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
    };
    Ok(show(&report, options))
}

fn total(tree: &Tree) -> u64 {
    tree.files.values().map(|stat| stat.size).sum()
}

fn show(report: &Report, options: &Options) -> ExitCode {
    let text = if options.json {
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

    fn clear(&self) {
        self.say("");
    }
}
