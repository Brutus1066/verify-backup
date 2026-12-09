# verify-backup

Compare a folder with its backup, byte by byte, and see which differences are normal and which mean the backup cannot be trusted.

![Two bad photos and a missing one, apart from two that are simply new](https://raw.githubusercontent.com/Brutus1066/verify-backup/main/docs/verify-backup.png)

A backup always differs a little from the originals, because you keep working on them. That makes real damage easy to overlook. verify-backup reads both sides and tells the two apart. It never changes either folder.

## Install

Download a file for Windows or Linux from [Releases](https://github.com/Brutus1066/verify-backup/releases), or build it with Rust 1.89 or newer:

```sh
cargo install verify-backup --locked
```

## Usage

The originals first, then the backup:

```sh
verify-backup D:\Photos G:\Backup\Photos
```

```
MATCHES  G:\Backup\Photos
    Compared every byte of 143 files (77.8 MB).
    Its newest file is from 2026-11-16.
```

**Unplug the drive and connect it again before you check a fresh copy.** Otherwise Windows or Linux may answer from memory, and the drive itself is never read.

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
| `--quick` | Compare only sizes and dates. Fast, but finds no damage. |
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
| Damaged | Same size and date, other content. Either side can be the bad one, so open both. |
| Unfinished | The copy is cut off, empty, or still has the date 1980 that `robocopy /Z` uses until a file is complete |
| Missing | Not in the backup, though the backup has newer files |
| Newer in the backup | Other content with a later date, as an interrupted copy leaves behind |
| Not a copy | Both names are hard links to the same data |
| Not checked | Could not be read. Never counted as fine. |

### Normal differences

| | |
|---|---|
| Changed since | The original was edited later |
| Not backed up | Newer than everything in the backup |
| Moved | The same file is in the backup under another name |
| Links | The backup does not have the same link |
| Only in the backup | Usually deleted originals. Does not change the answer. |

"Not backed up" is normal after a day of work. If you expected those files to be there, your backup may have stopped halfway.

## What it does not mean

- It shows that your files can be read back, not that a whole system would start from the backup.
- It works on folders with plain copies. It does not open zip files, disk images, or the storage of programs such as restic and Borg. Restore those to a folder first, then compare.
- It compares contents. Permissions, empty folders and Windows alternate data streams are not compared.
- A program that changes a file and puts the old date back looks like damage.
- If a file was edited after the backup, the old copy cannot be checked against anything.
- Links are not followed. Files that OneDrive keeps only online are reported as not checked, so that checking does not download them.

It uses no network and no account.

## Licence

[MIT](LICENSE-MIT) or [Apache-2.0](LICENSE-APACHE), whichever you prefer. By [Kindware](https://kindware.dev).
