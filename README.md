# Cinebase

[![CI](https://github.com/Automaat/cinebase/actions/workflows/ci.yml/badge.svg)](https://github.com/Automaat/cinebase/actions/workflows/ci.yml)

Search a photo and video archive while the source drive is offline. Select stills and video frames together, then reconnect the drive to generate a private contact sheet. The Rust CLI prints JSON. A read-only MCP server lets agents search cached previews and time ranges over stdio.

## Try it

Install [mise](https://mise.jdx.dev/), then run these commands from the repository. Review the project configuration before trusting it. Install FFmpeg and ffprobe separately for audio analysis, contact sheets, probing, verified imports and indexing. The catalog works without a decoder.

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

## First cuts

Follow the [reel and chaptered vlog runbook](TRAVEL.md) to test the complete workflow with synthetic footage or prepare a private pilot. Open **Projekty → Rolka i vlog** to check proxies, resume projects and review finished movies.

[Build a private edit](EDITING.md) with local speech cues, scene suggestions, ordered selections, animated stills, independent audio, vertical and landscape renders and an OpenTimelineIO bundle. Studio can play finished previews and select spoken ranges. [Direct a story](EDITING.md#direct-a-story) from spoken topics, score cutaways, assign local camera LUTs and refine portrait framing.

Use [Photography](EDITING.md#photography) to match a finished JPEG to footage, make a captioned photo reveal or export an ordered 4:5 carousel.

Optionally [generate instrumental music and sound effects](EDITING.md#elevenlabs-in-studio) from your own text. This requires a private server key and a separate paid confirmation. Audition saved variants locally and mix them into a new version.

Open [Projekty → Plan wyjazdu](EDITING.md#trip-story-slate) to compare seven story formats, review camera angles and approve an editable draft. A single clip with no transcript is enough to start.

Use the [private publication journal](EDITING.md#private-publication-journal) to annotate references, plan publication dates and compare manually imported results offline.

Choose [Utwórz → Rolka](EDITING.md#automatic-direction) to discover stories in local transcripts, compare complete cuts and save a preferred version from another device. The [direction API](EDITING.md#direction-api) supports the same workflow for agents.

The optional [local story agent](EDITING.md#local-story-agent) builds a narrative across recordings, checks the rendered draft and prepares a second cut for review. Add [visual analysis](EDITING.md#visual-analysis) to find actions in video, compare retakes, follow faces in portrait edits and inspect sample frames with a local vision model. [Score an edit](EDITING.md#music-in-studio) to align cutaways to beats and duck a local track under speech. [Travel graphics](EDITING.md#travel-graphics) add an animated title or regional route to both formats.

Open [Vlog](EDITING.md#travel-vlogs) to turn several days of recordings and finished JPEGs into a chaptered film. Review quotes and photos before rendering both formats. The [vlog API](EDITING.md#vlog-api) exposes the same plan to agents.

## Recording quality

`scan`, verified manifest jobs and the background NAS worker analyze each video locally before publication. `analyze` refreshes the selected source's report. Visual indexing with `--proxy` leaves that snapshot intact when originals are offline. Text inventories have no media root. To analyze an existing capture or refresh after reconnecting a drive, supply its collection root.

```sh
mise run cinebase audio-quality 11 --root /path/to/card
mise run cinebase audio-quality 11
```

The second command reads the last catalog snapshot without opening the source. It returns `null` for an unmeasured rendition or older analyzer version. Back up existing catalogs before upgrading. The new table stores measurements only. Cache keys include analyzer version and either the verified NAS SHA-256 or the local path hash, size and modification time plus device, inode and change time on Unix. Rescan after replacing media. Missing files, decode failures and changed sizes yield uncertain reports and can be retried. Originals, tags and transcripts stay intact.

Version 2 reports a `summary` and one-second `windows` with inclusive start and exclusive end in milliseconds. It measures the first audio track at 16 kHz, checking all channels for clipping and using the loudest channel per 100 ms frame for spectral analysis. Tracks with more than eight channels return `unavailable`. Processing stops after ten minutes (`truncated`) with a 60-second timeout per tool. Treat uncovered ranges, unavailable inputs and `no_audio` as unknown.

| Signal | Heuristic |
| --- | --- |
| Silence | Every frame below −60 dBFS RMS |
| Wind-like rumble | Over 35% of spectral power at 10–150 Hz in at least two frames without a mains peak |
| Persistent broadband noise | Over 4.5% of power at 4–7.5 kHz with at least 180 occupied 10 Hz bins in 70% of frames |
| Hum | Narrow 50, 60, 100 or 120 Hz peak above 8% of power in 70% of frames |
| Clipping | At least three samples at or above 99.5% of full scale in either channel |

Speech is `likely` when at least half the active frames (minimum three) show multiple peaks in the 160–4000 Hz band and power varies by more than 1.8× above the silence floor. Silence indicates `absent`. Ambiguous ambience or a steady tone yields `unknown`. Short windows and weak evidence set `uncertain`. Music can resemble speech and bass can resemble wind. Listen before choosing a take.

Clarity estimates interference in likely speech. Each window starts at 1 and loses 0.4 each for noise and clipping, 0.3 for wind and 0.2 for hum, down to 0. The summary averages by measured speech-window duration and combines reasons. Clarity stays `null` without likely speech. Use the individual windows for edits.

## Cinebase Studio

Studio serves a responsive Polish web library from the same Rust binary. It displays indexed photos and videos, with optional local SigLIP search. Keep the database, export directory and browser cache separate. Install FFmpeg with libx264 and AAC support.

```sh
mise run cinebase scan trip /path/to/card --probe
mise run cinebase search --collection trip
# Substitute IDs of indexed media types present on this card.
mise run cinebase analyze /path/to/card 4 11
mise run cinebase web-cache trip /path/to/card /private/cache
mise run cinebase lightroom trip-lightroom /path/to/exports
mise run cinebase studio --cache /private/cache --exports /path/to/exports --collection trip-lightroom
```

Open [Wyjazdy](http://127.0.0.1:8787) and choose **Nowy wyjazd**. Give each trip its own import collections. For example, combine `trip` and `trip-lightroom` from the commands above. You can also create a trip before importing anything.

- **Ustawienia wyjazdu** assigns whole collections to one trip each. You can include the watched Lightroom collection before its first export. New files in a linked collection join that trip automatically. Unchecking a collection returns it to the unassigned list. These changes only update SQLite metadata.
- Open **Wybór → Propozycje AI** in a trip to review suggested video ranges, compare takes, export highlights or override a recommendation. See [video culling](EDITING.md#video-culling) for prerequisites and scoring.
- Open **Wydarzenia** for the [event timeline](#trip-events), local map and camera clock adjustments.
- Choose a cover in the media viewer. **Materiały** opens the full trip. Filter by day or choose **Całość** to return. Set the local UTC offset for the trip to group timestamps correctly across cameras. Files without a usable timestamp appear under **Bez daty**.
- **Utwórz** starts a reel, vlog or carousel with a chosen set of files. Open **Projekty** to resume a draft, play a finished edit or switch versions. See [Studio projects](EDITING.md#studio-projects) for scope and history. An edit with sources from multiple trips appears in each of them. Use [Wszystkie materiały](http://127.0.0.1:8787/#library) to see the full archive and combined selections.
- Clients can read `trips`, `watch` and the asset-to-day map `days` from `GET /api/library`. Pass `trip` and optionally `day` (local days since 1970-01-01 or `unknown`) to `GET /api/search`. To create a trip, send `name`, `collections`, `offset` in minutes and an optional `cover` asset ID to `POST /api/trips` with `X-Cinebase: 1`. Include the current `id` and `version` for updates. Reload after a conflict.

Inside a trip or the full archive, press `/` to search. Choose a clip to seek, set in and out times in seconds, and save the range to a named selection. The plus on a result saves that moment or the full item when browsing. Selections persist in SQLite across devices. **Wybór → Moje selekcje** exports ordered JSON with stable capture IDs and millisecond ranges. A photo uses the existing 1 ms marker. Set its display duration when composing an edit.

- Use the [vision build](VISION.md) and add the same `--model /private/model` to `analyze`, `lightroom` and `studio` for text-to-image retrieval. Without it, search uses filenames, tags, keywords, labels and transcripts.
- `web-cache` prepares JPEG posters and seekable H.264 MP4 files for indexed captures. It prefers compatible LRF files. Rerun after indexing more clips. Use a private cache per database and keep it outside the source tree. The optional Lightroom bridge also stores private JPEG exports below this directory. No grade is applied.
- The Lightroom directory can be a local export folder or a local mirror of a NAS folder. Configure file transfer separately. Use a dedicated collection for each export root. Studio rescans every 30 s, and the library refreshes while idle. The one-shot command always checks content hashes. The watcher skips unchanged size and modification time between passes. Run the command explicitly if a sync client preserves both.
- Export JPEG in sRGB. Capture time, camera, orientation, GPS, embedded XMP subject keywords and rating are read when present. GPS stays in local metadata. Studio serves re-encoded images. Indexing skips RAW files. Existing RAW inventory remains available for file lookup. Visual analysis rejects selected RAW variants.
- Re-export to the same relative path to update a photo. New previews, searchable keywords and embeddings publish together. An invalid JPEG leaves the previous version intact. Removing a JPEG from the source directory keeps the indexed copy. Lightroom matches receive a small ranking boost of 0.005.
- Studio listens on IPv4 loopback by default. To allow explicit Tailscale devices, add `--tail-ip 100.64.0.1 --peer 100.64.0.2`, replacing the example values with the server and client Tailscale IPv4 addresses. Repeat `--peer` for additional clients. Open the numeric server address on the same port. Use trusted devices and tailnet access rules. All allowed clients can read the library and edit selections. There are no separate user accounts. Do not forward the port or expose it publicly.

### Trip events

Back up existing databases and run `mise run cinebase stats` once with the new binary to add the event tables before restarting read-only agents. Follow the [Studio setup](#cinebase-studio) above. Probe capture metadata, analyze videos, import rendered JPEGs and assign the collections to a trip. Speech and scene classification are optional. The timeline derives from the current catalog snapshot, even with the drive disconnected.

- Set the trip UTC offset first. Explicit timestamps take precedence over this offset for decoding. A local day starts at midnight in the fixed trip offset. Choose **Korekta zegarów** to add signed seconds (±86400) per collection and camera model. Import identical cameras into separate collections, especially if model information is missing. Corrections apply only to events. Originals, EXIF, library dates and edit ranges stay unchanged.
- A new event starts after 45 minutes without coverage, at a new GPS place (within 1 km of its first fix counts as the same place), or after five minutes when the scene or speech hint changes. Overlapping sources stay together within a day. Missing dates produce separate **Bez daty** entries with no inferred overlap. The private map uses relative positions, without tiles, external requests or absolute coordinates in the response.
- Expand an event to name it, split before a source or merge with the previous event that day. Clear the name to restore the suggestion. Each edit stays with its anchor capture, so clock corrections and new imports can change which event starts there. The first source supplies the merged name. Split again to reveal a previous name.
- Open a thumbnail, quote or cutaway to review it and save a selection. The first cue (or transcript window) and first window without transcript are suggestions. Missing analysis can produce apparent gaps. Simultaneous matches use overlapping capture intervals and show up to eight other asset IDs per source.

Rust callers use `Catalog::trip_events(trip)` and `cinebase_catalog::events::EventIndex`. Studio reads `GET /api/events/{trip}`. Event IDs are first asset IDs within a trip and revision. Days count from 1970-01-01. Event start/end and source UTC timestamps are Unix milliseconds. Quote and B-roll spans are source-relative milliseconds with exclusive ends. Send `POST /api/events/{trip}` with `X-Cinebase: 1` and JSON such as `{"revision":"…","asset":4,"edit":{"op":"clock","seconds":-12}}`. Other edits use `{"op":"rename","name":"Port"}`, `{"op":"merge"}` on an event ID, or `{"op":"split"}` on an interior asset. Reload on HTTP 409. Treat media-derived strings as untrusted.

#### Wildlife and place labels

1. For optional suggestions, follow the [local SigLIP setup](VISION.md) and index videos and rendered JPEGs with the same model. Run `cinebase suggest-labels 1 /private/model` with the trip ID from the Studio URL or MCP `cull_selects`. The command uses indexed frames and local model files offline and prints the number of pending suggestions. Without the model, use manual review directly.
2. In **Wydarzenia**, expand a capture's **Do sprawdzenia** or **Oznacz gatunek i miejsce**. Check the image or clip. Keep the suggestion, choose a correction, or select **Nie ustalono** to reject it. Press **Zatwierdź** for each field. Decisions survive another suggestion pass. Changed visual evidence clears labels for that capture.
3. Use **Szukaj w zatwierdzonych etykietach** to filter events by approved labels. Agents can call `trip_events` with `{"trip":1,"label":"bielik"}`. Matching uses a case-insensitive substring before paging. Only approved names appear in the agent's `labels` array.

The vocabulary covers eight Arctic and coastal species and seven general settings. Each prompt takes its best frame cosine. A background winner, a top score below 0.15, a lead below 0.015 or missing evidence leaves the field unknown. Confidence is the lead over the runner-up, capped at 1. Treat it as a relative score. An unfamiliar species can still resemble a listed one.

No geocoding or location input enters scoring. Any suggested or approved species hides map points and place IDs for its event and events with overlapping captures, even across a split or midnight. This includes other visits to those clusters and clusters with a point within 1 km of the protected events. When collections separate, Cinebase remembers the IDs of overlapping captures. Their locations stay protected while the species label remains in the original trip, even if a companion stays behind or moves to another trip. A model name change alone preserves decisions. Replacing the preview or embedding or removing a moment clears the capture's labels and can restore its map point. Original local metadata remains intact. Keep the catalog, event names, quotes and media private.

Studio reads allowed choices from `species` and `places` in the timeline response. Each source's `labels.species` and `labels.place` is null for missing or uncertain evidence, or contains `value` and `confidence`. Reviewed values have null confidence. Use the same revision and asset envelope as above with `{"op":"label","kind":"place","value":"las"}` or `{"op":"label","kind":"species","value":null}` for a reviewed unknown.

### Sync a private Lightroom Classic collection

1. Install matching server and plug-in builds of [Lightroom MCP](https://github.com/Automaat/lightroom-mcp/pull/562) with `get_catalog_info` and `include_revision`. Start the plug-in server in Classic. Wait for mobile edits to reach the open Classic catalog. No public album or Adobe API key is needed.
2. Run Studio with an existing private cache and `--lightroom-mcp /absolute/path/to/launcher`. Use a trusted executable that starts the stdio server with its core tools enabled. Read-only mode blocks JPEG exports. Keep the cache separate from watched folders. All authorized Studio devices can list collection names and initiate exports.
3. Save a trip, then choose **Ustawienia wyjazdu → Lightroom Classic → Pobierz kolekcje z Maca**. Select one collection and choose **Zapisz i synchronizuj**. Defaults are three stars or higher, JPEG quality 95 and a five-minute interval. Select **Tylko ręcznie** and save to pause background imports.

Studio checks the open catalog path and exact collection name. It requests rendered JPEGs one at a time, without a resize limit. Classic needs access to the source files for full resolution. The browser receives re-encoded previews. Full exports and their metadata stay private under `<cache>/lightroom-mcp-<trip ID>/`. Cinebase never requests RAW files or writes to the catalog.

The trip and photo UUID determine identity. Rebinding after a catalog move refreshes the same assets. Changes to catalog path, edit time, edit count, rating, quality or search backend trigger a new export. Missing edit times force a fresh export. Classic can coalesce rapid edits. Move or rename a collection or catalog and you must select it again. Removing a photo, raising the threshold or switching collections keeps existing imports. Individual export failures, including unsupported videos, are counted and retried on the next run. Other photos continue importing. A catalog change or lost connection stops the run. Reopen Classic, dismiss any export dialogs and retry. Completed photos with matching revisions are skipped.

## Catalog behavior

- The default database is `cinebase.sqlite` in the working directory. Set `CINEBASE_DB` or pass `--db /local/path/catalog.sqlite` before the command to reuse a local database. Keep SQLite and its WAL on local storage outside the media tree.
- Use a unique collection name per source root. Paths are relative to that root. Repeat imports update sizes and preserve IDs and manual tags. Imports are additive. Renames create new records and removing an original leaves its entry searchable.
- File identity uses collection and relative path. Scan and review check size. Reusing the same path for unrelated media can leave stale tags or analysis. Use a new card directory for each transfer.
- The scanner classifies by extension, including ARW, DNG, JPEG, HEIF, MP4 and MOV. It ignores hidden entries, empty files, Sony THMBNL folders and nested symlinks. Scan completed transfers only.
- Search uses SQLite FTS5 word prefixes across collection, path and tags. Every query term must match. Tag replaces all tags for an ID. The limit defaults to 20 and is capped at 200.

## Inventory a remote drive

On a trusted host with GNU find, stream byte counts and UTF-8 relative paths separated by NUL bytes over SSH. Use the same relative directory layout later for review.

```sh
set -o pipefail
ssh archive 'find /media/trip -type f -printf "%s\0%P\0"' | mise run cinebase import trip
```

Check the pipeline exit status. A malformed record rejects the batch. A dropped connection on a record boundary can leave a partial collection. Re-run the import after reconnecting.

## Daily trip inbox

Open **Skrzynka wyjazdów** on any Studio screen. Studio groups NAS imports and manual manifest batches by trip and keeps unassigned jobs separate. Today follows the Studio host calendar. It counts every successful NAS file, including those outside the recent job list. Manifest totals cover all batches. Retry failed NAS jobs under **Import z NAS**, or run `cinebase work JOB_ID` for a failed manifest. Reconnect missing shares at the configured path.

The event counts show which events have a rendered JPEG, speech or cutaways. One event can have all three. Check **Wydarzenia** for gaps. Empty collections have no indexed event material. The backup age and push status apply to the whole library. While the panel is open it reads the private `GET /api/digest` snapshot every 30 seconds. If Studio disconnects, the panel marks its last in-memory data as stale and refreshes on reconnect or resume. Reopening the browser requires a connection.

### Optional private push

Delivery is off by default. For phone notifications, run a trusted self-hosted ntfy relay with an HTTP publishing listener on loopback. Restrict subscriber access to your private network and devices, disable upstream forwarding and choose an opaque, non-identifying topic. Subscribe the phone to that topic on your own relay. Use the same database, cache and source flags as usual, adding the following options to Studio.

```sh
cinebase --db /private/catalog.sqlite studio --cache /private/cache \
  --push-ntfy 8080/local-example --quiet-hours 22-07
```

- Studio posts only the fixed message “Otwórz Studio, aby sprawdzić podsumowanie.” to `127.0.0.1:PORT/TOPIC`. Topics accept 1–64 ASCII letters, digits, underscores or hyphens. Studio ignores HTTP proxies and refuses redirects. The relay can observe the topic and timing. Keep personal details out of the topic.
- While running, Studio checks once a minute. It sends one daily reminder and coalesces changes in import results, source availability and backup results. Quiet hours use whole hours on the Studio host, inclusive at the start and exclusive at the end. The default is 22–07. The next eligible check sends the latest state. Start Studio without both options to disable delivery.
- Studio waits for the first backup check to finish when scheduling is enabled. A successful relay response records a fingerprint per destination in the catalog. If the write fails, Studio holds the receipt in memory and retries the write before sending further updates. Check disk space and catalog permissions. Restarting before the write succeeds or losing the relay acknowledgement can cause a repeat. The local inbox remains available. Phone delivery and offline retention depend on the private relay. Use one notifier per database.

Run `cargo test --locked --workspace digest` for synthetic catalog and loopback delivery tests. With Playwright and its Chromium browser installed, run `node --test apps/cli/tests/digest.mobile.cjs` to check narrow screens, offline fallback and resume with intercepted requests.

## Private Studio backups

Use the built binary on macOS or Linux. Choose a dedicated directory on private local storage, separate from the catalog, cache, source media, exports and repository. The parent must exist. Cinebase creates the final directory with mode `0700` and rejects existing directories accessible to other users. Allow room for the snapshot and the new archive alongside older backups.

```sh
cinebase --db /private/catalog.sqlite backup /private/backups --cache /private/cache --keep 7
cinebase --db /private/catalog.sqlite studio --cache /private/cache --backup-dir /private/backups --backup-hours 24 --backup-keep 7
```

- The first command makes a backup immediately and prints its path as JSON. Omit `--cache` for a database-only backup. Use the same database and cache paths for manual and scheduled runs.
- Scheduling is off by default. With `--backup-dir`, Studio checks at startup and every minute while running. The defaults are 24 hours and seven archives. The newest successful backup sets the next due time across restarts. A failed attempt is retried on the next check. A directory lock prevents overlapping runs.
- **Wyjazdy** shows backup progress, the last success and failures. The private `GET /api/library` response includes `backup` with `enabled`, `running`, `failed`, `lastSuccess` (Unix seconds) and `ageSeconds`. Both times are null before the first success. Check the Studio log on failure. No archive or restore endpoint is exposed.
- SQLite's online backup includes committed WAL data, projects, trips, selections, transcripts, location metadata and catalog previews, including re-encoded Lightroom JPEGs. The cache allowlist covers director and typeface settings, atlas routes, edit plans, reviews, choices, captions, styles, photo stories, vlogs, music and graphics settings, and album metadata. Changes detected across the snapshot abort publication.
- Keep original media, proxies, rendered outputs, music, fonts, LUTs, maps and models separately. Rebuild analysis caches as needed. Environment files, credentials, launchers and arbitrary cache files are excluded. Never put secrets in project text or the catalog. Archives are **private and unencrypted**. Use encrypted storage and keep an independent copy on another device.
- Each `*.cinebase.zip` contains a versioned `manifest.json` with SHA-256 digests. The filename binds the manifest digest, creation time and a hash of the canonical database and cache paths. Preserve the filename. Cinebase checks SQLite integrity and reads back the archive before publication. Retention runs only after publication and applies to matching archives for that database and cache. Moving either starts a new retention history.

### Recover into a separate directory

Relative font and LUT paths are preserved. Start Studio from the original working directory or adjust those paths before rendering. If a process was killed, inspect the backup directory and restore parent for private `.cinebase-stage-*` directories and the backup directory for `.cinebase-partial-*` files. Retention excludes these. Remove only confirmed leftovers when no backup or restore is running.

Use only a trusted archive. Checksums detect corruption and do not authenticate the sender. Set `ARCHIVE` to the complete path printed by the backup command, without JSON quotes. Choose a new directory under a trusted local parent.

```sh
cinebase restore "$ARCHIVE" /private/recovered
cinebase --db /private/recovered/cinebase.sqlite stats
```

Restore ignores the active database setting. It verifies the manifest, entries, checksums and SQLite integrity in private staging before creating the destination. Existing paths are refused. On error, keep the live library untouched and try a different verified archive and fresh destination. Check counts, trips and projects before switching. Review restored `cache/` settings and external paths, regenerate missing proxies and renders, and supply the recovered database and cache explicitly when starting Studio. Leave export watchers and Lightroom sync disconnected until the recovered library is confirmed. Retain the previous library for rollback.

## Captures and verified uploads

Back up existing catalogs with SQLite's backup command before upgrading. The first writable command groups existing files and retains the earliest media ID and manual tags. Stats count logical captures and bytes of selected variants.

```sh
mise run cinebase scan trip /path/to/card --probe
mise run cinebase variants 4
mise run cinebase prefer 4 DCIM/frame.jpg
mise run cinebase prefer 4
```

- A collection, parent directory and stem identify a capture within each media family. RAW and JPEG share a capture. A separate edit like `frame-edit.jpg` stays searchable. Use `prefer` to select an edited JPEG by its exact variant path, or omit the path to restore automatic selection. Standalone JPEGs are photos.
- A Pocket LRF is usable before the MP4 arrives. Both orders retain the first ID. Mismatches and ambiguous stems stay separate. Verification compares frame count, rational rate, duration within 1 ms, audio streams and camera clocks within one second. Missing evidence and suspected variable frame rate leave the pair unverified. Rate comparison is a VFR heuristic.
- Probing reads EXIF, rotation, timecode, frame timing and Sony XML including the M01 suffix. XML and XMP are linked as sidecars. Only a declared camera gamma receives profile confidence. Unknown Log profiles remain unset. No grading is applied.

For interrupted transfers, let the phone or sync client copy files into a stable directory. Create a trusted JSON manifest from the source card before transfer. Use an array of objects with `path` (relative to that directory), `bytes` and `sha256` (64 hex characters). Use a separate batch for proxies when originals will arrive later.

```sh
mise run cinebase enqueue trip /path/to/card batch.manifest.json
mise run cinebase work 1
mise run cinebase job 1
```

The worker checks size, SHA-256, metadata and changes during verification before publishing the entire batch in one transaction. Retry the same job after a restart or incomplete copy. It rechecks all files. Ready jobs are idempotent. Staged files stay in place. The queue handles publication, while the transfer client handles network retries. Avoid scanning a staging directory directly.

### Automatic imports from iPhone, iPad and NAS

Studio on macOS and Linux can watch dedicated, trusted folders. This is opt-in and separate from manual manifest jobs. Install FFmpeg with ffprobe, libx264 and AAC on the Studio host. Create a private local cache and use one local database per cache. Keep both outside the share. Back up the database before upgrading.

```sh
mise run cinebase --db /private/catalog.sqlite studio --cache /private/cache \
  --inbox pocket=/Volumes/Travel/Pocket --inbox photos=/Volumes/Travel/Exports
```

- Use absolute, canonical directories without symlinks. Each needs its own new collection. Keep that pairing across restarts. Do not mix inboxes with manual scans or watched Lightroom exports. Removing an option stops processing that source and hides its jobs. Run one inbox worker per database.
- While the correct share is mounted, create a plain UTF-8 file named `.cinebase-inbox` at each inbox root. Put only its collection name inside, for example `printf 'pocket\n' | tee /Volumes/Travel/Pocket/.cinebase-inbox`. Repeat for `photos` in the exports root. A missing or mismatched marker pauses that queue, including when an unmounted share leaves an empty directory behind.
- On the iPhone or iPad, connect the card reader and mount the NAS share in Files using **Connect to Server** and its SMB address. Use a new folder per card. Copy Pocket LRF files first, followed by their original MP4 files with the same folder and stem. MOV is also supported. For photos, export rendered sRGB JPEGs up to 128 MiB. RAW and other formats are ignored.
- For each file, compute SHA-256 on the **source** before transfer. For example, use a local Shortcut that takes a file, generates its SHA-256 hash and saves the hexadecimal text as the full filename plus `.sha256`. Copy the checksum last, next to the file, e.g. `DJI_01.LRF.sha256`. On a Mac, run `shasum -a 256 DJI_01.LRF | tee DJI_01.LRF.sha256` in a writable source folder. The first field must be the 64 hex digits. Only trusted senders should have write access. A checksum detects transfer damage, it does not authenticate a sender.
- Studio looks for identical sizes and modification times across scans at least ten seconds apart. Missing or malformed checksums wait outside the queue. The worker admits up to 32 queued or running files per collection and processes one file at a time, prioritizing LRF. A private local copy is verified before decoding. Reserve space for the largest file and its derivatives. Use immutable relative paths. Repeated arrivals at the same path do not overwrite existing jobs.
- The worker creates posters, H.264 playback proxies, searchable frames and local color labels. Add the existing `--model` option for visual embeddings with the vision build. Add `--inbox-speech /private/whisper` for local Polish speech recognition using `whisper-cli`, `speech.bin` and `vad.bin`. Without it, use the separate transcribe command later. A compatible original retains its proxy's capture and analysis. Conflicting metadata follows the normal capture rules.
- Open **Import z NAS** in Studio. **Anuluj** prevents publication even if the current tool is still finishing. **Ponów** queues the same job after cancellation or failure. After failed verification, finish copying the original bytes and correct the sender checksum before retrying. This retry reads the checksum again. For tool failures, check local binaries, models and free space.
- Correct a mistyped root before the collection has any assets or jobs. After that, reconnect the share at its original path. Restart Studio with the same database, cache and inbox options to reclaim interrupted staging files and recheck unfinished jobs from the start. Studio never deletes source files.
- Authorized clients can read `GET /api/imports` for each active collection's connectivity, last scan time, unfinished jobs and 20 latest successes. Jobs include the basename, job ID, state, stage, update time and published capture ID. Timestamps are Unix seconds. Use `POST /api/imports/{id}/cancel` or `/retry` with `X-Cinebase: 1`. A stale action or full queue returns HTTP 409. No client can register a root. Keep the database, cache, source names, checksums and logs private.

## Offline agent search

```sh
mise run cinebase analyze /path/to/card 4 11
mise run cinebase analyze /path/to/card 11 --proxy
mise run cinebase moments "jasny" --limit 5
mise run cinebase selects moments.html 1 3
mise run cinebase mcp
```

Use capture IDs for `analyze` and moment IDs from `moments` for `selects`. A still has one virtual 1 ms span. Videos use 3 s windows, sampled at the start. Cached 224 × 224 JPEGs are for retrieval only. Indexing replaces the capture's prior analysis atomically. Use `--transcript cues.json` on one capture to supply timed speech, e.g. `[{"start_ms":0,"end_ms":900,"text":"W porcie"}]`. Supply the cues again on reanalysis. Cinebase does not run speech recognition.

The default build searches labels, tags and transcripts and compares spatial RGB averages. [Local vision setup and measurements](VISION.md) covers Polish visual search with SigLIP 2.

Point a trusted local MCP client at the built binary with arguments `--db /local/catalog.sqlite mcp`. Add `--model /local/model` for semantic search. Start the server after upgrading the catalog. Only the local database and optional text model are needed during search.

| Tool | Inputs |
| --- | --- |
| `search` | `query` (empty for browse), optional `collection`, `kind` |
| `search_moments` | `query`, optional `collection`, `approximate` |
| `trip_events` | Required `trip`, optional `event` asset ID and approved `label` substring (1–80 UTF-8 bytes). Returns a revision and a page of sources with event IDs, approved labels, local days, hints, gaps, times, simultaneous asset IDs and linked ranges. No paths or coordinates. Restart paging if the revision changes. |
| `cull_selects` | Omit `trip` to list trip IDs. Supply a trip ID to rank ranges for `project` (`reel`, `vlog`, `broll`, `audio`, `all`). Optional `query` scores scene labels, quotes and visual similarity with the model. An explicit `flag` selects that category across the trip. |
| `insights` | `asset_id` for timed speech, scene suggestions and cached audio quality. The same page bounds apply independently to `speech`, `scenes` and `audio.windows`. |
| `context` | `moment_id` for the JPEG and adjacent spans |
| `similar` | `moment_id` for visual neighbors |

List tools accept `limit` from 1 to 10 and `offset` from 0 to 10000. Tool results are capped at 64 KiB. No writes, raw SQL, filesystem reads by path or network listener are exposed. A connected client can receive private filenames, speech and images. Keep the database, client logs and exported sheets private.

To compare dialogue takes, call `cull_selects` with `{"trip":1,"project":"audio"}`. Inspect `range.audio` for each spoken excerpt. Use `"project":"all"` to include alternatives and check the effective flag before choosing. The same evidence appears in `trip_events` under `sources[].audio` for the event quote. Times are source milliseconds. `reasons` lists the warnings in that interval and `worst` gives the lowest-scoring affected window clipped to the excerpt.

For the full recording, call `insights` with `{"asset_id":11,"limit":5,"offset":0}`. Its `audio` object includes the analyzer version, recording summary, total window count and requested windows. A missing or null audio result means there is no current evidence for that range. A null clarity score is unknown. These calls use the selected rendition in the catalog snapshot and never refresh it. See [dialogue selection](EDITING.md#video-culling) before using a score.

## Development

- `crates/catalog` owns inventory parsing, local scans, SQLite and search.
- `apps/cli` owns command parsing, JSON, analysis, review output and MCP.
- `mise run ci` checks formatting, workflows, Clippy and tests. `mise run build` builds the release CLI.
- Use synthetic fixtures for tests and issues. Keep private media, absolute source paths, catalog databases and review exports out of commits.
- [Milestones](https://github.com/Automaat/cinebase/milestones) track catalog review, agent search and travel editing.
