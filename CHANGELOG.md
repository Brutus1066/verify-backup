# Changelog

## 0.1.0 - 2026-12-09

First release.

- Compares a folder with its backup byte by byte, and sorts the differences into problems and normal changes.
- Finds damaged, unfinished and missing copies, and "copies" that are only links to the original.
- `record` saves the hashes of a folder, and `check` compares with them later, without the originals.
- `--quick`, `--exclude`, `--all` and `--json`.
