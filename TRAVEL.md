# Reel and chaptered vlog runbook

Use the local Studio binary and a separate private catalog for each rehearsal.
Keep source media, exports, SQLite files, caches, logs and reports outside Git.
Nothing in this workflow requires a public upload, remote API, AI model or Resolve installation.

## Rehearse on synthetic footage

Install [the development tools](README.md#development), Python 3.11 or later,
FFmpeg with libx264 and AAC, ffprobe, lsof and a TrueType font with Polish glyphs.
On Ubuntu install `ffmpeg fonts-dejavu-core lsof`. From the repository root run

```sh
mise exec -- cargo build --locked -p cinebase
python3 apps/cli/tests/travel_workflow.py target/debug/cinebase /usr/share/fonts/truetype/dejavu/DejaVuSans-Bold.ttf
```

Substitute any compatible local font on macOS. The Linux media job runs the same
test. It creates six dated videos with test patterns and tones in a temporary
directory, scans and analyzes them, prepares proxies and starts a loopback-only
Studio. It checks the listener PID and working directory before use. It approves
two synthetic stories and extends the vlog shots to ten seconds each to exercise
embedded chapter markers. The fixture verifies both review copies, notes, locks,
stale-write rejection, a Studio restart, idempotent render retries, project
history, both orientations, chapter titles, private ZIPs and offline Resolve
bundles. A nonzero exit means a failed check. The temporary workspace is removed
on exit.

With Playwright and its Chromium installed, run
`node apps/cli/tests/travel.mobile.cjs /absolute/path/to/node_modules/playwright`.
This separate browser test uses synthetic responses. It checks a 320 px viewport,
missing proxies, a failed refresh, recovery and desktop chapter navigation.

## Private pilot

1. Create a new local directory readable only by the operator. Use an empty
   catalog and cache. Mount the selected sources read-only or verify checksums
   of private copies. Preserve originals, existing edits and running servers.
   Choose material from at least two distinct events, with enough recording time
   for a minute of edited video. Use only finished JPEG exports for stills.
2. Follow [Studio setup](README.md#cinebase-studio) with the same explicit
   `--db` on every command. With a binary on PATH, set `WORK`, `CARD` and
   `PORT` to the new absolute workspace, video source and unused local port.
   Use actual capture IDs from search in place of the sample numbers.

```sh
cinebase --db "$WORK/catalog.sqlite" scan card "$CARD" --probe
cinebase --db "$WORK/catalog.sqlite" search --collection card --kind video
cinebase --db "$WORK/catalog.sqlite" analyze "$CARD" 1 2
cinebase --db "$WORK/catalog.sqlite" web-cache card "$CARD" "$WORK/cache"
```

3. Set `caption_font` in `$WORK/cache/director.json` to the absolute path of
   a trusted local font as in [director settings](EDITING.md#automatic-direction).
   Run Studio in the private workspace. Record its PID and leave the terminal open.

```sh
cd "$WORK"
cinebase --db "$WORK/catalog.sqlite" studio --cache "$WORK/cache" --port "$PORT" &
pid=$!
lsof -nP -iTCP:"$PORT" -sTCP:LISTEN
lsof -a -p "$pid" -d cwd
ps -p "$pid" -o pid,command
```

4. Before opening Studio or sending requests, verify a single listener at
   `127.0.0.1:$PORT` owned by that PID, with the expected working directory,
   catalog and cache. Stop on any mismatch. Never use a default or deployed
   instance as a fallback. Repeat after any restart.
5. On a phone-sized local viewport open **Wyjazdy → Nowy wyjazd**, assign
   the card collection and check the time zone. Open **Projekty → Rolka i vlog**.
   Check the proxy count, then **Skrzynka wyjazdów** for import or backup issues.
   Restore the source mount and rerun analysis or cache generation for missing
   files. Choose **Odśwież stan**. In **Wydarzenia** check clocks and event splits.
6. Use **Zaplanuj vlog** and **Zaplanuj rolkę** separately. Inspect the proposed
   excerpts, chapter titles and reused takes before approving each project.
   In **Historia**, review the saved plan, add a timed note, and reopen to verify
   the note. For embedded MP4 chapters use at least two titled shots and at least
   1,800 output frames at 30 fps. Shorter multi-chapter previews support Studio
   navigation. Extend trims only within verified source handles and update audio
   positions and durations together. Review and lock the version before rendering.
7. On desktop choose **Montuj zapisaną wersję**. Reopen **Projekty** and
   check the saved versions. The guide links the most recent project and the
   latest available movie per format. A prior movie can predate the current
   draft. Check the version and inspect 9:16 for the reel, 16:9 for the vlog,
   chapter jumps, transitions, focus, color, dialogue sync, music rights,
   captions, faces, sensitive locations and on-screen text.
8. Inspect the [private kit report](EDITING.md#private-export-kit). Resolve
   errors, record warnings and obtain explicit editorial approval before
   downloading a kit. Keep the rendered movie for chapter checks because the
   kit strips metadata. Follow the [Resolve handoff](EDITING.md#private-resolve-studio-handoff)
   in a new private folder per cut. Run the generated bridge without arguments
   for offline verification. Record live Resolve import and human playback
   separately. Stop only the verified pilot process when done.

## Agent checklist

Use only the verified loopback address. Send JSON with `X-Cinebase: 1` on writes.
Keep all responses local. Never replay a stale approval or overwrite a draft.

| Stage | Action and evidence |
| --- | --- |
| Ingest | Compare `GET /api/library` items and playable IDs with the intended collection. Check the trip ID and assignments before proceeding. |
| Plan | Read `GET /api/slate/{trip}` before **each** approval. Check `vlog` chapter beats and `cinematic` shots. After approval, POST the exact revision and format with `approve: true`. Save the returned project ID. |
| Review | Read `/api/projects/{project}/timeline`. Use the draft version for `/{version}/review` and `/{version}/notes`. Use the current top-level version and source for [patches and locks](EDITING.md#timeline-api). On 409 reload, compare and seek a fresh decision. |
| Recovery | After restart verify notes and locks. POST `version` and `source` to the timeline's `/render`. Check the returned ID against `/api/direction/runs` and `/api/cuts`. Check missing files and the font on failure. Retry an unchanged version only after checking for an existing result. |
| Finish | Match the cut family to the project's outputs. Check both MP4s with ffprobe, then run kit preflight and offline Resolve verification. Do not publish, request remote processing or start a live Resolve import. |

## Private verification report

Record counts and decisions only. Keep the report private. Omit names, paths,
locations, transcripts, thumbnails and links.

| Check | Reel | Chaptered vlog |
| --- | --- | --- |
| Source integrity, ingest and playable counts | | |
| Mobile status, missing media and recovery | | |
| Saved version, timed note, restart and retry | | |
| Frames, dimensions, sound and chapter count | | |
| Desktop playback, audio sync and crop | | |
| Caption coverage and privacy review | | |
| Kit preflight, warnings and approval | | |
| Offline handoff, four stems and original links | | |
| Live Resolve import, if separately authorized | | |
| Remaining limits and decision | | |

Mark each unchecked item **not tested**. Automated verification alone cannot
establish editorial quality, consent or release readiness.
