# Changelog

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
