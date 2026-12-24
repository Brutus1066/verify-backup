# Changelog

## 1.0.0 - 2026-12-24

**Fixed**

- **`test --newest` could hide a broken backup.** It read only the newest file of the whole folder, so a good archive of the photos hid a database dump that was cut off. It now reads the newest of each backup, told apart by their names without the date.
- **A fresh copy was compared with what was still in memory**, not with what is on the drive. Windows and Linux are now made to forget each file first. Unplugging the drive is no longer needed there.
- `test` no longer calls an encrypted zip broken: it says `NOT CHECKED` and exits with 2.
- Names with letters such as `ü` that macOS writes in its own way are no longer called missing.

**New**

- Reads `.7z`, `.tar.zst`, `.tar.xz` and `.tar.bz2`, single `.zst`, `.xz` and `.bz2` files, and zips packed with Deflate64 (which Windows makes for files over 2 GB), BZip2 or LZMA.
- For a damaged pair it says which of the two is the bad one, when checksums inside the files or a block of zeros show it.
- For a missing file it says when it came into the folder, if that was after the backup.
- An empty backup folder comes with the question whether the drive is connected.
- `--quiet` for nightly jobs, and `verify-backup demo` with made-up files.
- Installers for Windows, Linux and macOS, and builds for macOS.

Needs Rust 1.93 to build. The other exit codes, records and the fields of `--json` are the same as in 0.2.0.

## 0.2.0

- The backup can be a `.zip`, `.tar` or `.tar.gz` file. It is read without unpacking it, and the folder in it that belongs to the originals is found by itself.
- `verify-backup test` says whether archives, gzip files and database dumps are complete, without the originals. It notices a tar that was cut between two files and a MySQL, MariaDB or PostgreSQL dump that stops halfway inside a complete gzip file. `--newest` checks only the newest one in a folder.
- `--json` has `notes`. Comparing folders, records and the exit codes are unchanged.

## 0.1.0 - 2026-12-09

First release.

- Compares a folder with its backup byte by byte, and sorts the differences into problems and normal changes.
- Finds damaged, unfinished and missing copies, and "copies" that are only links to the original.
- `record` saves the hashes of a folder, and `check` compares with them later, without the originals.
- `--quick`, `--exclude`, `--all` and `--json`.
