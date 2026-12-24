# verify-backup

Compare a folder with its backup, byte by byte, and see which differences are normal and which mean the backup cannot be trusted. The backup can be a folder or an archive (zip, 7z, tar.gz, tar.zst and more), which is read without unpacking it.

![Two bad photos and a missing one, apart from two that are simply new](https://raw.githubusercontent.com/Brutus1066/verify-backup/main/docs/verify-backup.png)

A backup always differs a little from the originals, because you keep working on them. That makes real damage easy to overlook. verify-backup reads both sides and tells the two apart. It never changes anything.

## Install

On Windows, in PowerShell:

```powershell
irm https://raw.githubusercontent.com/Brutus1066/verify-backup/main/install.ps1 | iex
```

On Linux and macOS:

```sh
curl -fsSL https://raw.githubusercontent.com/Brutus1066/verify-backup/main/install.sh | sh
```

Both check the download's SHA-256. Or take a file from [Releases](https://github.com/Brutus1066/verify-backup/releases), or use `cargo install verify-backup --locked` with Rust 1.93 or newer.

See it with made-up files: `verify-backup demo`.

## Usage

The originals first, then the backup:

```sh
verify-backup D:\Photos G:\Backup\Photos
verify-backup /home/me/photos /backup/photos.tar.gz
```

```
MATCHES  G:\Backup\Photos
    Compared every byte of 143 files (77.8 MB).
    Its newest file is from 2026-11-16.
```

### It reads the drive, not the memory

Right after a copy, the files are still in the computer's memory. A program that compares them then gets its answer from there, and a bad drive looks fine. verify-backup makes Windows and Linux forget each file first, so every byte really comes from the drive.

Measured on Linux with two files of 800 MB, just copied: `cmp` read 0 MB from the disk, verify-backup 1600 MB.

On macOS a program cannot ask for this. There, and for a network drive whose server has a memory of its own, unplug or restart it before you check a fresh copy.

### Archives

`.zip`, `.7z` and `.tar`, also as `.tar.gz`, `.tar.zst`, `.tar.xz` and `.tar.bz2`, are read from start to end, and every file in them is compared with its original. Nothing is unpacked to the disk. It does not matter whether the archive holds `photos`, `home/me/photos` or only what is in it: the folder that fits best is found and named.

### Is this archive any good?

```sh
verify-backup test /backup/db.sql.gz /backup/photos.zip
verify-backup test /backup --newest --quiet    # for a nightly job
```

```
COMPLETE  /backup/photos.zip
    Read to the end: 1204 files (3.2 GB), and the checksums fit. Its newest file is from 2026-12-19.
BROKEN  /backup/db.sql.gz
    this database dump stops before its end ("-- Dump completed" is not there)
```

This needs no originals. It finds:

- an archive that is empty, cut off or damaged, also a tar that was cut **between** two files, which `tar` itself lists without an error
- a dump of MySQL, MariaDB or PostgreSQL that stops halfway, though the gzip file around it is complete, as happens when the connection breaks while `mysqldump | gzip` runs
- a 7z whose program was stopped before it was finished
- an error page that was saved under the name of a backup

`--newest` leaves out the older files of the same backup: of `db-2026-12-22.sql.gz` and `db-2026-12-23.sql.gz` only the second is read, and `photos-2026-12-20.zip` next to them is another backup and is read too. Only a date in the name counts, so `backup-1.zip` and `backup-2.zip` are both read.

It exits with 0 when all are complete, 1 when one is broken, and 2 when one could not be checked. [overdue](https://github.com/Brutus1066/overdue) tells you whether the backup job ran at all.

### Without the originals

Save a record while the backup is good, and check against it later:

```sh
verify-backup record G:\Backup -o C:\records\backup.vb
verify-backup check G:\Backup C:\records\backup.vb
```

Keep the record on another drive. It holds names, sizes, dates and BLAKE3 hashes, not your files. It notices when it is damaged itself, but it is not signed, so it does not protect against someone who changes both.

### Options

| Option | |
|---|---|
| `--exclude PATTERN` | Leave out names such as `"*.tmp"` or `node_modules`. Can be repeated. |
| `--all` | List every file, not just the first 10 of each kind |
| `--quick` | Compare only sizes and dates. Fast, but finds no damage. Two folders only. |
| `--quiet` | Say nothing unless there are problems. The exit code tells the rest. |
| `--json` | Machine-readable output |

## The answers

| Answer | Exit code |
|---|---|
| **MATCHES**: every original is in the backup with the same content | 0 |
| **PROBLEMS FOUND**: at least one file needs a look | 1 |
| **NOT UP TO DATE**: only normal differences | 3 |

Errors, such as a folder that does not exist, exit with 2. `--quick` says LOOKS THE SAME instead of MATCHES.

### Problems

| | |
|---|---|
| Damaged | Same size and date, other content. Either side can be the bad one, so open both, unless it says which one is (see below). |
| Unfinished | The copy is cut off, empty, or still has the date 1980 that `robocopy /Z` uses until a file is complete |
| Missing | Not in the backup, though the backup has newer files |
| Newer in the backup | Other content with a later date, as an interrupted copy leaves behind |
| Not a copy | Both names are hard links to the same data |
| Not checked | Could not be read. Never counted as fine. |

### Which one is damaged?

Two files differ, and only one is good. verify-backup looks for evidence:

- **Checksums inside the file.** Zip, 7z, gzip and the like have them, and so do Word, Excel and OpenDocument files, e-books and apps, which are zips inside. When those of one file fit and those of the other do not, it names the damaged one.
- **A lost block.** When one of them has only zeros where the other has data, that is what a failing drive or a crash leaves behind, so it is probably the bad one.
- **A copy in an archive** whose checksum fits is still as it was packed.

For most photos and videos there is no such evidence, and it says nothing.

### Normal differences

| | |
|---|---|
| Changed since | The original was edited later |
| Not backed up | Newer than everything in the backup |
| Moved | The same file is in the backup under another name |
| Links | The backup does not have the same link |
| Only in the backup | Usually deleted originals. Does not change the answer. |

"Not backed up" is normal after a day of work. If you expected those files to be there, your backup may have stopped halfway.

A file can also be Missing because it is old but new to you, such as photos you copied from a phone after the last backup. When the drive knows that a file came later, that is written next to it.

## What it does not mean

- It shows that your files can be read back, not that a whole system would start from the backup.
- It does not open RAR files, encrypted archives, disk images, or the storage of programs such as restic and Borg, and says so instead of calling them fine. Restore those to a folder first, then compare.
- A plain `.tar` has no checksums, and `.tar.zst` and `.tar.xz` can be made without. `test` can tell that it is complete, not that nothing in it changed; comparing with the originals can.
- `test` does not load a database dump. It sees that the dump was written to its end. A dump made with `--skip-comments` or in PostgreSQL's own binary format has no such line, so only its compression is checked.
- Files with holes are read in the old GNU form (`tar -S`), not in the newer pax form; those are reported as not checked.
- It compares contents. Permissions, empty folders and Windows alternate data streams are not compared.
- A program that changes a file and puts the old date back looks like damage.
- If a file was edited after the backup, the old copy cannot be checked against anything.
- Links are not followed. Files that OneDrive keeps only online are reported as not checked, so that checking does not download them.

- A zip has no checksum for the names in it. A damaged name shows when you compare with the originals, not with `test`.

## How it was tested

- Archives made by GNU tar, bsdtar, Info-ZIP, 7-Zip, xz, zstd and Node.js, compared whole, and cut off at three places.
- Seven of them with single bytes changed, at more than 4,000 places in total: never "complete" when a file in it had changed.
- Real dumps of MySQL and PostgreSQL, whole and cut in half inside a complete gzip file.

These run for every change, on Windows, Linux and macOS (the first and the last on Linux only).

It uses no network and no account.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer. By [Kindware](https://kindware.dev).
