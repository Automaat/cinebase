# Cinebase

[![CI](https://github.com/Automaat/cinebase/actions/workflows/ci.yml/badge.svg)](https://github.com/Automaat/cinebase/actions/workflows/ci.yml)

Search a photo and video archive while the source drive is offline. Select stills and video frames together, then reconnect the drive to generate a private contact sheet. The Rust CLI prints JSON, so a local agent can use it directly.

## Try it

Install [mise](https://mise.jdx.dev/), then run these commands from the repository. Review the project configuration before trusting it. Install FFmpeg separately for contact sheets. The catalog works without a decoder.

```sh
mise trust
mise install
mise run cinebase scan trip /path/to/card
mise run cinebase stats
mise run cinebase search --kind photo --limit 5
mise run cinebase search --kind video --limit 5
```

Use the returned IDs. For example, if the selected files have IDs 4 and 11, run

```sh
mise run cinebase tag 4 "harbor sunset"
mise run cinebase search "harb sun" --collection trip
mise run cinebase review trip /path/to/card selects.html 11 4
```

Open the HTML file locally. Each tile contains an inline JPEG and the relative path. The file is private media. Existing output files are preserved. Check the JSON `unavailable` list for missing or undecodable assets. A review uses the first video frame and the system photo decoder on macOS, with an FFmpeg fallback. RAW support depends on installed decoders. No color transforms, semantic labels or final edits are applied.

## Catalog behavior

- The default database is `cinebase.sqlite` in the working directory. Set `CINEBASE_DB` or pass `--db /local/path/catalog.sqlite` before the command to reuse a local database. Keep SQLite and its WAL on local storage outside the media tree.
- Use a unique collection name per source root. Paths are relative to that root. Repeat imports update sizes and preserve IDs and manual tags. Imports are additive. Renames create new records and removing an original leaves its entry searchable.
- Identity uses collection and relative path. Review checks file size. Replacing a file in place can invalidate its tags. This catalog does not verify backups or detect identical content.
- The scanner classifies by extension, including ARW, DNG, JPEG, HEIF, MP4 and MOV. It ignores hidden entries, empty files, Sony THMBNL folders, metadata sidecars and nested symlinks. Scan completed transfers only.
- Search uses SQLite FTS5 word prefixes across collection, path and tags. Every query term must match. Tag replaces all tags for an ID. The limit defaults to 20 and is capped at 200.

## Inventory a remote drive

On a trusted host with GNU find, stream byte counts and UTF-8 relative paths separated by NUL bytes over SSH. Use the same relative directory layout later for review.

```sh
set -o pipefail
ssh archive 'find /media/trip -type f -printf "%s\0%P\0"' | mise run cinebase import trip
```

Check the pipeline exit status. A malformed record rejects the batch. A dropped connection on a record boundary can leave a partial collection. Re-run the import after reconnecting.

## Development

- `crates/catalog` owns inventory parsing, local scans, SQLite and search.
- `apps/cli` owns command parsing, JSON and review output.
- `mise run ci` checks formatting, workflows, Clippy and tests. `mise run build` builds the release CLI.
- Use synthetic fixtures for tests and issues. Keep private media, absolute source paths, catalog databases and review exports out of commits.
- [Milestones](https://github.com/Automaat/cinebase/milestones) track catalog review, agent search and travel editing.
