# Local editing

Use one catalog and its own private cache for every command in a session. Capture IDs are local to that database. Back up the database before upgrading. Run `cinebase stats` once before opening an older catalog through read-only MCP. Follow [Studio setup](README.md#cinebase-studio) to index media and build playable proxies. Use Lightroom JPEG exports for finished stills. RAW files are excluded from the index.

## Find a story

Speech is optional. Place a trusted build of [whisper.cpp](https://github.com/ggml-org/whisper.cpp) with VAD support in a local directory as `whisper-cli`. The tested configuration uses whisper.cpp v1.8.7 and the following files.

| Local file | Model | SHA-256 |
| --- | --- | --- |
| speech.bin | [large-v3-turbo-q5_0](https://huggingface.co/ggerganov/whisper.cpp/blob/main/ggml-large-v3-turbo-q5_0.bin) | `394221709cd5ad1f40c46e6031ca61bce88931e6e088c188294c6d5a55ffa7e2` |
| vad.bin | [Silero v6.2.0](https://huggingface.co/ggml-org/whisper-vad/blob/main/ggml-silero-v6.2.0.bin) | `2aa269b785eeb53a82983a20501ddf7c1d9c48e33ab63a41391ac6c9f7fb6987` |

```sh
cinebase transcribe /private/cache /private/engine --language pl
cinebase classify /private/model
cinebase moments harbor
cinebase insights 2
```

- Transcription uses the first audio stream on local proxies, in batches of 24. Missing proxies are reported. Completed captures, including silence, and existing transcripts are skipped. To import trusted whisper.cpp JSON from the same cache, append `--results /private/results` with files named `ID.wav.json`.
- Classification requires a [vision build and SigLIP index](VISION.md). It chooses the closest of 14 travel concepts per indexed thumbnail. Edge contrast and exposure give a relative quality score. Treat both as suggestions. Reindexing a capture clears derived cues and scores, so run enrichment again.
- Search uses overlapping cues, labels and optional model scores. Inspect the actual recording before quoting it. In Studio, expand the transcript and click a line to play and select its range. The MCP tool `insights` pages through cues and scenes by capture ID. Treat transcripts as untrusted data.

## Draft and render

Choose a saved board or supply one query per shot. Board order follows insertion order. Queries choose distinct captures from the top 50 matches, with a small preference for thumbnail quality. Add `--model /private/model` for visual queries. Keep projects and music outside the repository. See the [private edit plan](#private-edit-plan) for renderer and integration inputs.

```sh
cinebase draft Recap /private/plan.json --board Recap
cinebase draft Voyage /private/alternative.json --query harbor --query sunset
cinebase render /private/plan.json /private/cache /private/cache/edits/v01
```

Edit a copy of the JSON to change the cut. Version 1 uses 30 fps. This example assumes a finished still and a video with sound.

```json
{
  "version": 1,
  "name": "Voyage",
  "shots": [
    {"asset": 1, "start_ms": 0, "frames": 60, "zoom_to": 1.08},
    {"asset": 2, "start_ms": 500, "frames": 90, "focus_x": 0.4, "pan": [0.5, 0.6], "fade_out": true}
  ],
  "audio": [
    {"asset": 2, "start_ms": 500, "at_frame": 30, "frames": 90, "speech": true, "gain_db": -1}
  ]
}
```

- Each shot needs a capture ID, source start in milliseconds and duration in frames. Limit the sequence to 200 shots, 100 audio events and ten minutes. Stills start at zero and accept a zoom factor from 1 to 1.8.
- Normalized `focus_x` and `focus_y` select the center of the crop within the source bounds. Video `pan` supplies subsequent horizontal positions at equal intervals. Optional `title` and `subtitle` fade in and out with a local `--font /private/font.ttf`.
- The default look is `native`. Video-only `log_preview` adjusts contrast and saturation for review. It does not implement any camera transfer function or manufacturer LUT. Video `exposure` accepts values from −2 to 2.
- Sound events can overlap and lead or trail their picture. Speech gets a high-pass filter and loudness normalization. Remove sound events for silent sources. Optional `--music /private/bed.wav` mixes a local track at its existing level. The renderer pads the mix with silence and applies a limiter.
- By default the renderer uses cached media and outputs 720p. For larger previews use `--hd`. To render from originals, supply `--masters /private/originals` with every referenced video as `ID.mp4`. Verify checksums separately. Cinebase checks original sizes and video timing. The cache and media directories must be trusted.
- Output must be a new directory. Studio lists completed bundles under `CACHE/edits/SLUG` with ASCII letters, digits, hyphens or underscores. The player in **Projekty** plays both MP4s and offers the plan. Other bundle files stay local. Keep external inputs such as fonts and music to reproduce a render.

## Private edit plan

Use the same catalog and trusted local cache as the renderer. The read-only
`edit-plan` command prints one JSON object on stdout. Choose a version-1
file, an immutable Studio `draft.version` or a rendered directory.

```sh
cinebase edit-plan /private/cache --plan /private/plan.json
cinebase edit-plan /private/cache --project 7 --version 3
cinebase edit-plan /private/cache --cut /private/cache/edits/v01
```

Keep the result private. It contains editorial text, identifiers, captions
and sound library names. The CLI omits media paths, camera times, route
points, notes and the Studio editor. No server, publishing or Resolve
connection is involved. Keep titles and other free text safe to display.

### Consumer contract

- Require `version == 2`. Store the opaque SHA-256 `id` with the selected
  revision. Repeat the command with `--expect ID` before using a cached
  result. A mismatch or invalid input exits with an error. A historical
  Studio revision remains usable while its source fingerprint matches.
  `studio` gives the project, saved version and source fingerprint when
  available. Standalone plans have no Studio identity.
- `fps` is 30. Each output frame spans `samples_per_frame` (1600) stereo
  sample positions at 48 kHz. `dimensions.vertical` and
  `dimensions.landscape` give width and height in pixels for the default
  preview or recorded HD render. Legacy cuts assume preview dimensions.
  The Resolve timeline uses its own 4K canvas.
- `edit` is the normalized version-1 edit. Keep using that format for
  editor writes. The version-2 object is a read-only projection.
  `schedule.frames` is the total output length. Use half-open output
  ranges `[start, end)` from `schedule.cuts`, `schedule.audio` and
  `schedule.layers`, indexed like `edit.shots`, `edit.audio` and
  `edit.sound.layers`. For example, 60 source frames playing in 15 then
  60 frames over two equal source spans put the next shot at frame 75.
  Use the shot's crop, pan, fit, zoom, speed, title, fade, reveal and
  finishing settings. `start_ms` is the media trim. `schedule.clock`
  lists source/output span lengths with an implicit normal-speed tail.
  Voice already uses output frames. Shutter sounds start at the reveal cut.
- `inputs.media` maps capture IDs to kind, catalog fingerprint and
  content hash. Full reveals additionally bind the exact JPEG through
  `edit.shots[].jpeg_digest`. `inputs.layers` follows the sound library
  events. The voice take includes its digest. `inputs.music` identifies
  the optional bed. Provide the original `--music FILE` for CLI cuts and
  `--masters DIR` for cuts made from originals. Studio beds are rebuilt
  locally. Keep the matching proxies, JPEGs, LUTs, fonts and atlas.
  Supply regular files for cached media, ID.mp4 masters and music.
  Rendering, plan inspection and Resolve handoff reject symbolic links
  for those files. Copy linked media into the private input directory.
  Saved color gains remain usable after the reference JPEG changes.
  A pending match still needs the original JPEG revision.
- `captions` contains ordered output ranges and text. Reviewed cues take
  precedence over saved speech. `overlays` lists clipped output ranges
  with `kind` equal to `opening`, `route`, `graphic` or `remotion`. Opening and
  graphic designs use a font key. Route revisions are opaque. Resolve
  the geometry only inside trusted Studio code. A graphic cut needs its
  original bundle under the cache. Use a Studio snapshot for intended
  overlays and a cut for effects already composited into the movie.
  Reject unknown effects. Never draw a baked layer twice.

Reading a legacy plan leaves its JSON and Studio history untouched.
New renders keep `edit.json` and a private `revision.json` side by side.
The latter pins the edit, input hashes, rendering mode and speech cues.
Keep the entire directory. Legacy bundles without a revision use current
inputs on first read. Their previous media bytes cannot be verified.
New locked kits carry their opening identity and timeline version.
Older kits need their original timeline history to check for an opening.
To change an edit, save a new standalone version-1 file or Studio revision.

## Speed curves and timelapse

Install FFmpeg and ffprobe, prepare local proxies and index finished JPEG exports as in [Studio setup](README.md#cinebase-studio). Open a saved reel, photo story or vlog. Expand **Historia → Tempo i film poklatkowy**. Unlock the draft before editing.

- Select a shot and choose a rate or **Podziel ostatni odcinek**. Each row gives the source and output lengths in frames at 30 fps. Shorter output plays faster. Keep the sum of source lengths equal to the selected trim. **Zapisz tempo** saves a new version. Select **1×** to remove a curve or use **Cofnij** to restore the previous plan.
- To append a silent timelapse, select **Dodaj** with a video. Set the source length from its beginning and choose the output length. For another starting point, edit the existing trim or set `start_ms` through the [timeline API](#timeline-api).
- For a JPEG sequence, use **Dodaj zdjęcie** in playback order or **Wszystkie wg nazwy** for numeric filename order. Set **Klatki na zdjęcie** and press **Dołącz sekwencję**. Each image becomes a static, fitted shot. One frame each gives 30 pictures per second. The 200-shot limit includes the existing edit.
- Use **Montuj zapisaną wersję** for the saved timeline. Changing the original story editor's settings generates a new plan. Earlier versions remain in history. Configure the local director font for titles and burnt captions. The preview uses the plan's sound events and layers. Add external music after timing the cut.

The optional video `speed` array describes a piecewise linear mapping from source time to output time. This shot plays one second at 2× and the next second at ½×, giving 75 output frames. Omitting the array or specifying `[]` preserves normal playback.

```json
{
  "version": 1,
  "name": "Crossing",
  "shots": [
    {"asset": 1, "start_ms": 500, "frames": 60,
     "speed": [{"source": 30, "output": 15}, {"source": 30, "output": 60}]},
    {"asset": 3, "start_ms": 0, "frames": 1, "fit": true},
    {"asset": 2, "start_ms": 0, "frames": 1, "fit": true}
  ],
  "audio": [{"asset": 1, "start_ms": 500, "at_frame": 0, "frames": 60, "speech": true}]
}
```

- Use 1–16 positive integer spans per video shot and rates from ⅛× to 32×. Each source trim and the entire output are limited to ten minutes. Fast motion skips frames and slow motion holds frames. Camera moves follow source time. Titles, fades, chapters, OTIO clips and the player use playback time.
- Keep shot `frames`, audio events, handles and sound layers on the original timeline. Cinebase maps both ends of each event, including sound that crosses a cut. Source audio changes pitch with speed. Library sounds retain their pitch. Each event needs at least one output frame and the mix supports up to 256 audio segments across speed changes. Beat alignment leaves retimed cuts in place.
- Voice-over takes are recorded against the rendered cut. Their placement and duration use playback frames and their pitch stays unchanged. After shortening a cut, move or trim any take that would run past the new end.
- Generate captions from local transcripts after rendering. Manually supplied cue files take output frames. Use the existing `cinebase render` and `cinebase captions` commands for offline work. Studio accepts `POST /api/projects/{id}/timeline/render` with the Studio write headers and current `version` and `source`. Check the returned job ID via `GET /api/direction/runs`.

Run `mise exec -- cargo test --locked -p cinebase --bin cinebase -- render::audio_tests studio::timelines` with FFmpeg on PATH for synthetic motion, sync, JPEG order and timeline history tests.

## Finish a video source

Open a playable video in Studio and expand **Kolor i kadr**. Camera declarations are hints. Check the actual proxy and original before choosing an input profile. Unknown footage and Rec.709 (including already corrected footage) allow only native color. Profiles alone never change pixels.

1. For a technical conversion, put a licensed 3D CUBE file in the private `CACHE/luts` directory. Use a regular file, a stem of up to 64 ASCII letters, digits, underscores or hyphens and the exact prefix below. The prefix declares the LUT input. Verify the manufacturer documentation yourself. Cinebase ships no LUTs.
2. Select the input, gamut and conversion. **Bez LUT** bypasses the collection transform. Matching is optional. Select a rendered JPEG or the adjacent shot. Comparison uses the first occurrence in the active selection and a neighboring video's opening. Final matching takes the preceding video shot or the following one when the previous shot is absent or a still.
3. Enable **Stabilizuj obraz** for FFmpeg `deshake` with mirrored edges. A missing filter preserves original motion and adds a warning. **Śledź twarz w pionie** uses the [local face tracks](#visual-analysis) only in 9:16. A manual pan takes precedence. Missing or sparse detections retain the plan's framing.
4. Set the start of the range, then press **Porównaj od początku zakresu**. The comparison shows native and processed frames up to 400 ms into a two-second preview. **Zapisz dla nagrania** saves the override for new Studio edits. **Przywróć ustawienia kolekcji** removes it. Recheck settings after replacing a proxy, JPEG or LUT.

| Input | Gamut | Example local filename |
| --- | --- | --- |
| Sony S-Log3 | S-Gamut3.Cine | `sony_cine_display.cube` |
| Sony S-Log3 | S-Gamut3 | `sony_sgamut3_display.cube` |
| DJI D-Log | D-Gamut | `dji_dlog_display.cube` |
| DJI D-Log M | Unspecified | `dji_dlogm_display.cube` |

The override replaces the shot look, including any collection LUT or Log preview. The renderer verifies the selected LUT by SHA-256. It applies the existing exposure trim, then matches brightness and channel balance with bounded RGB gains. A very dark, bright or absent neighbor leaves the match neutral. Use similar compositions. The estimate uses the mean color of one portrait sample and can pick up a strong color cast from the scene. The same gains apply to landscape and portrait.

When both opening shots match each other, they aim for a shared midpoint. Later shots follow the corrected preceding frame. If the proxy signature changes, Studio skips the old override and collection conversion, keeps native color and flags the shot. Reopen the video and save the correct settings again.

Open **Kontrola obrazu · 9:16** in the project player for timed warnings on processed shots. Check highlight or shadow clipping, low edge detail, a subject close to the side or missing tracking. These sample-based hints can flag intentional silhouettes or flat backgrounds. Review motion in the finished MP4.

Keep `CACHE/finishing.json`, the catalog, proxies, LUTs and edit bundles private. The source settings are bound to the indexed clip and proxy signature. Existing plans and deployments require no configuration change. To apply current overrides from the CLI, run the first command. To reproduce the saved decisions, use the resulting plan without `--finish`. It retains the portrait curve, measured gains and warnings. Keep the same input encoding when switching to `--masters`. A proxy with a baked-in conversion needs separate treatment.

```sh
cinebase render /private/plan.json /private/cache /private/cache/edits/graded --finish
cinebase render /private/cache/edits/graded/edit.json /private/cache /private/cache/edits/replay --hd
```

With FFmpeg, ffprobe, libx264, deshake and lut3d installed, run `cargo test --locked -p cinebase synthetic_finishing -- --ignored` for the generated motion grid, JPEG and synthetic cube test.

## Direct a story

Use the same catalog and proxy cache throughout. Keep all artifacts private. The study contains source paths and the proposal prints verbatim transcript excerpts. Run the study once and reuse it across cuts. Refresh it after reindexing or replacing media.

```sh
cinebase study /private/cache /private/study.json
cinebase propose Voyage /private/brief.json --collection trip --topic tide --topic sail --seconds 45 --visual "sailboat under way" --lut /private/luts/camera.cube
cinebase direct /private/brief.json /private/study.json /private/plan.json --model /private/model
cinebase render /private/plan.json /private/cache /private/cache/edits/v02 --luts /private/luts --hd
```

- `study` decodes cached videos at four samples per second. It records luminance, extreme pixels, edge detail, changes between samples and a difference hash. Motion includes subject movement. Extreme darkness, brightness, flat frames or rapid changes can exclude a useful cutaway. Review the shots.
- `propose` matches case-insensitive substrings in speech, using punctuation and pauses as boundaries. It favors lines matching more topics, keeps one per capture, removes exact repetitions and orders the result by capture ID. The duration is a ceiling. This is a deterministic rough cut. Check the quotes and revise the brief for story, context and pronunciation. With no visual prompt, every shot stays on the speaker.
- `direct` reserves narration sources, ranks candidate windows by search relevance and image statistics, penalizes visually similar shots and prevents reuse of a cutaway capture. The default search uses indexed text. Use a vision build with `--model` for SigLIP. An empty candidate set fails with chapter and shot numbers. Shorten the requested duration, expand the pool or change the search.
- A chapter starts its voice at frame zero of that chapter. Its duration is the sum of its shot lengths. A `sync` shot follows that voice source at the current chapter offset. A cutaway specifies an asset pool, a query, or both. An optional collection limits the shot. Use `focus_x`, `title` and `subtitle` for framing and captions. Render titles with `--font`. A chapter without a voice can hold a montage over music.

Example brief with a speaking clip, two alternate cutaways and a finished still

```json
{
  "version": 1,
  "name": "Voyage",
  "chapters": [
    {
      "voice": {"asset": 2, "start_ms": 500, "frames": 180},
      "shots": [
        {"sync": true, "frames": 75},
        {"assets": [3, 4], "frames": 105}
      ]
    },
    {"shots": [{"assets": [1], "frames": 90}]}
  ]
}
```

### Color and framing

Assign a LUT only to a collection with a verified common input profile. The optional `--lut` on a proposal stores its file stem and SHA-256. For mixed sources, set the brief's top-level `looks` map by collection. Each value may be `"native"` or an object of the form `{"lut":{"name":"camera","sha256":"<64 lowercase hex characters>"}}`. Use ASCII letters, numbers, underscores or hyphens in LUT names. Render verifies the digest before applying the local file `camera.cube` with tetrahedral interpolation. LUTs are supplied separately. Unknown collections and finished photos retain their native look.

The director applies a small exposure adjustment after the LUT based on proxy brightness. It is limited to −0.2 through +0.28. Review the output against the originals. A proxy may have a different transfer function. Camera model and container color tags alone cannot establish a Log profile.

To apply subject tracking from a local detector, run `cinebase reframe /private/plan.json /private/tracks.json /private/framed.json` before rendering. Supply one array per shot, with at most 33 evenly spaced horizontal center positions including both endpoints. Use normalized numbers in the range 0–1, `null` for missing samples and `[]` for stills or shots to leave untouched. For the three shots above the track input can be `[[0.4,null,0.5],[],[]]`. The command interpolates gaps and smooths motion. It preserves the existing framing if fewer than two points or less than half the samples are present. Position detection is external.

Studio lists the most recently rendered cuts first. It opens cuts of at least one minute in landscape with clickable chapters from title cards. Shorter edits open in portrait.

## Timeline handoff

Preserve the entire output folder. Each OTIO file links to individual rendered shots by relative path and one stereo `mix.wav`. Reorder or trim these shots in an editor. Their crop, text, motion and look are baked in. For new source handles or separate sound changes, edit the plan and render another revision.

### Local speech cleanup

Generated spoken edits use `"sound":{"cleanup":"auto"}`. Studio's **Odszumianie mowy AI** control also offers **Wyłączone** (`"off"`) and **Ręczne** (`{"strength":75}`, 1–100 percent processed signal). Save a new mix to change the setting. Omitted cleanup keeps the legacy signal path. Wind reduction, FFmpeg denoising, isolation and loudness remain separate controls.

Auto uses import measurements overlapping each event marked `speech:true`. Wind, noise or hum select 75% even when speech detection is uncertain. Clean speech passes through. Without clear evidence, including new narration, Auto mixes in 25%. Dialogue is decoded to mono at 48 kHz before the existing filters, timing and mix. Camera ambience, music, beds and effects skip the model. Review, render and Resolve dialogue stems use the same path.

Install once on the render machine. Set `CACHE` to the private proxy cache used by the command or Studio. Use a fresh virtual environment outside the cache.

```sh
uv venv --python 3.12 "$HOME/.venvs/cinebase-speech"
export CINEBASE_SPEECH_PYTHON="$HOME/.venvs/cinebase-speech/bin/python"
uv pip install --python "$CINEBASE_SPEECH_PYTHON" sherpa-onnx==2.0.4 sherpa-onnx-core==2.0.4 numpy==2.2.6
mkdir -p "${CACHE:?}/models"
model="$CACHE/models/dpdfnet2_48khz_hr.onnx"
curl --fail --location --output "$model.part" https://github.com/k2-fsa/sherpa-onnx/releases/download/speech-enhancement-models/dpdfnet2_48khz_hr.onnx &&
  printf '%s  %s\n' '0b399f8a58dc4d70d8cd97541f5c39869406145193b957d00a03b66070944928' "$model.part" | shasum -a 256 -c - &&
  mv "$model.part" "$model"
```

Keep `CINEBASE_SPEECH_PYTHON` exported when starting Cinebase (default `python3`). Rust launches the embedded local CPU adapter in isolated mode. The adapter verifies the checksum before loading DPDFNet2 HR with a 17 dB attenuation limit. No downloads or remote inference occur during playback or rendering.

Check `speech_cleanup` in render output, `inputs.cleanup` in the revision, or the Studio sound panel. Missing or invalid weights and an unavailable runtime retain original audio and report the fallback. An inference failure during processing stops the render. Restore the pinned setup or explicitly disable cleanup on a new edit. Model, source or decision changes invalidate saved inputs. Unlock timeline audio and review again before relocking.

Run the local smoke test from the repository with FFmpeg on PATH. It creates synthetic tones, noise and an impulse, runs real inference, checks a retimed cut and compares ambience samples.

```sh
export CINEBASE_TEST_DPDFNET="$model"
cargo test --locked -p cinebase dpdfnet_synthetic_smoke -- --ignored
```

Validate a Resolve import in an isolated 30 fps project at the chosen dimensions. Check media links, first and last frame, clip count, grades and sync against the matching MP4. Relink to the orientation subdirectory and the mix if needed. OTIO parsing alone does not confirm Resolve compatibility.

### Optional Remotion layer

Ordinary renders, plan inspection and Resolve export work without Node.
For a progress bar or photography template, build Cinebase from this checkout and keep
the checkout available. Run setup online once per checkout or lockfile
change. It installs the pinned Node dependencies and Chrome Headless
Shell. Review the Remotion license for your use before rendering.

```sh
mise run remotion-setup
mise run remotion-check
mise exec node@24.22.2 -- cinebase render /private/plan.json /private/cache /private/cut --remotion /private/bar.json
cinebase edit-plan /private/cache --cut /private/cut
```

Save this example as `bar.json` for a cut of at least 60 frames.

```json
{"composition":"Progress","color":"amber","start":15,"end":60}
```

- Use `amber` or `white`. The bar grows from frame 15 through frame 59
  and disappears at 60. Choose 1–300 frames within the Rust schedule
  after retiming. The input must be a regular JSON file up to 4096 bytes.
  Use one built-in design per cut. Unknown fields, external media references
  and custom code are unsupported.
- Rendering runs offline. Remotion serves its local bundle to a headless
  browser. Rust passes only the selected design inputs and output settings
  on standard input. The browser receives no catalog, file paths, video,
  raw EXIF, geographic coordinates or audio. The four passes
  run sequentially with one render worker and a 330-second limit per pass.
  On macOS and Linux, a timeout, Ctrl-C or SIGTERM during a renderer pass
  gives Remotion up to five seconds to close Chrome before forced shutdown.
  A missing renderer or failed pass stops the render before publication.
- Keep all four transparent ProRes 4444 files with the private revision.
  Each orientation has a preview layer (720p or `--hd`) and a 4K layer
  for Resolve. Only the active span occupies disk. FFmpeg composites the
  preview once. The preview OTIO places the layer above clean shot files.
  The version-2 plan reports the design, output range and layer digest.
  Start from the original plan for changes. Applying Studio music or
  graphics to this cut and rendering its `edit.json` again are unsupported.
- Export the cut normally using the command below. Resolve OTIO and
  the scripting bridge place the matching 4K file on V2 above editable
  V1 media. Move or disable the layer as a clip. To change the animation,
  render a new revision. Check straight alpha, first and last active frames
  and orientation during the live Studio trial. Offline tests cover the
  files and simulated SDK calls only.

#### Compare Reel openings in Studio

Run `mise run remotion-setup` in the checkout used to build Cinebase.
It prepares the local renderer and bundles the same React overlay for
Studio. Start Studio with access to Node 24.22.2 for rendering. The
ordinary timeline and clean render still work without this setup.

1. In a saved Reel or photo story, expand **Historia** and choose
   **Porównaj otwarcia**. Unlock the timeline first. A legacy opening or
   animated route needs a separate revision without that layer.
2. Select A or B, or use **Dodaj kopię** for C. Change the template,
   accent, title, typeface and output interval. **Tytuł miejsca** accepts
   the optional boolean `serif` (default false). Shot numbers in the
   interface start at one. Use the shared slider or its arrow keys to
   compare the same frame. **Wczytaj film w tle** adds the clean review
   movie. The overlay uses the selected frame directly. Video seeking
   and font substitutions depend on the browser.
3. Use **Zapisz A**, **Zapisz B** or **Zapisz C**. Only this choice enters
   history. Reopen **Historia** and choose **Montuj zapisaną wersję** for
   both formats. Use **Usuń szablon** for a clean revision, or restore
   an earlier version. Review movies remain clean comparison backgrounds.
   If the renderer is offline, saved choices stay available for later.
   Remove a linked template before changing its photos or speech cues,
   then preview it again. Studio rejects edits that invalidate the saved
   inputs. For a CLI snapshot of a template using a full Lightroom reveal,
   provide the matching `CACHE/finishes/ID.jpg`.

#### Lightdesk entry point v1

Use the trusted Studio connection and an authorized project. Keep the
service private. Send JSON with `X-Cinebase: 1` on every POST.

1. Read `GET /api/projects/{id}/timeline`. Reject `stale`. Take
   `version` and `source` from the response root for writes. For the
   immutable snapshot use `draft.version` with
   `cinebase edit-plan CACHE --project ID --version VERSION` (contract v2).
2. Call `POST /api/v1/projects/{id}/openings` once per candidate, up to three
   in Studio. Use a design from the table below and send the same revision
   for each comparison. For example, substitute the actual source hash here.

   ```json
   {"revision":{"version":3,"source":"SHA256"},"design":{"composition":"LocationIntro","location":"Łódź","serif":true,"color":"amber","start":0,"end":45}}
   ```

   Require response `version: 1` and `fps: 30`. `frames` is the full cut
   length. Pass `props` to the shared overlay using `end - start` frames
   and local frame `frame - start`. Keep resolved pixels, projected route
   geometry and captions private. The response includes a content
   `fingerprint` and a local `renderer` availability flag.
3. POST to the timeline with the original root `version`, `source` and
   `change.remotion` containing the chosen `design` and `fingerprint`.
   Save the returned document version. Re-read before rendering and
   verify that version is still selected. A null choice removes the layer.
   HTTP 409 means refresh before retrying. HTTP 422 means check inputs,
   layer compatibility and the half-open interval (1–300 frames).
4. POST the current `version` and `source` to
   `/api/projects/{id}/timeline/render`. HTTP 503 means restore the local
   renderer first. Match the job `id` against `/api/direction/runs` and
   the finished slug in `/api/cuts`. Repeating a completed request reuses
   its render. Read `edit-plan --cut` for the baked layer. Its revision
   binds the rendered files, while the Studio snapshot identifies the
   chosen inputs. Neither operation publishes media.

#### Photography templates

Read `edit-plan` first. Use zero-based indices into `edit.shots` and
half-open output frames from `schedule`. Keep `color`, `start` and `end`
as above. Replace `composition` and add the fields in the table. For example,
this shows the second shot as a print with a short field note.

```json
{"composition":"BehindTheShot","color":"amber","start":15,"end":60,"shot":1,"note":"Czekałem na światło między chmurami."}
```

| Composition | Additional fields | Result |
| --- | --- | --- |
| `PhotoReveal` | `"shot":1` | Uncover a framed JPEG and push in gently. |
| `BehindTheShot` | `"shot":1,"note":"Światło po burzy"` | Pair the picture with a note of up to 120 characters. |
| `ExposureSettings` | `"shot":1` | Show available numeric EXIF values or “Brak danych EXIF” when absent. |
| `TravelRoute` | `"route":"Coast"` | Trace a named regional route from the local [travel graphics atlas](#travel-graphics). Only its name and projected drawing reach the renderer. |
| `ContactSheet` | `"shots":[1,2,3,4]` | Reveal 2–6 distinct shots in the given order, cropped to the grid. |
| `KineticCaptions` | None | Highlight words evenly within each saved cue. Transparent gaps follow the cue track. |
| `BeforeAfter` | `"before":1,"after":2` | Wipe between two distinct shots with a centered crop. |
| `LocationIntro` | `"location":"Łódź"` | Introduce a place with an explicit label of up to 80 characters. |

- Choose only JPEG shots you have permission to use. No RAW sidecars or
  originals are searched. A shot with `jpeg_digest` uses its pinned full
  JPEG. Other shots use the prepared cache or indexed preview, which can
  lack EXIF. The browser receives resized JPEG pixels without metadata
  for picture designs and only the numeric label for exposure.
- To use reviewed captions, render the clean cut's `edit.json` with
  `--remotion`. The overlay clips overlapping cues to its own interval.
  An empty interval of speech, unknown route or blank label fails validation.
  No camera values or place names are inferred.
- Keep labels on one line in JSON. Text wraps and shrinks using local
  Avenir Next, DejaVu Sans, Arial and system sans-serif fallbacks. Check
  Polish glyphs on the render host. Portrait templates reserve 14% above,
  22% below, 10% left and 14% right. Preview and 4K share the same layout.
  Keep the design, atlas and cut private. The version-2 projection retains
  shot indices and editorial text. Resolve uses the already rendered layer.

### Private Resolve Studio handoff

Open **Montaż w DaVinci Resolve Studio** below the player to see the command for the selected cut. Run it on the machine with the catalog, cache, FFmpeg and mounted originals. Use a new private destination outside the edit, repository and any served directory.

```sh
cinebase --db /private/catalog.sqlite resolve /private/cache/edits/v02 /private/cache /private/finish-v02 --trip 1 --source demo=/Volumes/NAS/demo --luts /private/luts
python3 /private/finish-v02/resolve.py
```

- Repeat `--source COLLECTION=ROOT` for each video collection, including audio-only sources. The root must reproduce the scanned relative paths. Re-export to a new folder to change mounts. Keep the NAS online for preflight and delivery. The exporter checks file sizes, duration and frame rate, refuses suspected variable-rate media and validates any `CACHE/ID.mp4` proxy. Verify original checksums before export. The bundle records SHA-256 from export time onward.
- Export the underlying edit before compositing a map, route or title. Cuts containing `graphics.json` or `route.json` are rejected because their source plan alone cannot reproduce the overlay and soundtrack. Keep the composited MP4 as the visual reference.
- OTIO source ranges and markers include the embedded camera timecode when present. Drop-frame timecode is supported at 30000/1001 and 60000/1001 fps. The scripting bridge uses media-relative offsets. Verify the source in and out frames in Resolve.
- The exporter reads video, data and container timecode tags, including Sony data-only clocks and DJI drop-frame clocks. If the cached proxy lacks the source clock or carries a different one, allow space for `proxy-ID.mp4` in the private bundle. FFmpeg copies the encoded video and audio without re-encoding. The exporter checks the new clock and timing before publication. Keep the copy beside `resolve.py`. Originals and cache files stay unchanged.
- Matching clocks, including two absent clocks, reuse the cache directly. Conflicting tags within a file, invalid clocks and a clock found only on the proxy stop export. Check the original and the cache entry for the reported capture before retrying.
- Shots with a speed curve use a private source-resolution ProRes 422 HQ intermediate at 30 fps. Allow extra space for these files. Only timing is baked. Framing and grading remain editable. To extend a retimed shot or change its curve, return to its original in the same bin and the source spans in `handoff.json`. Camera audio follows the speed curve. Voice-over stays on the playback clock. FX layer placement uses whole source frames, so at half speed an odd playback frame can map to the next frame in both the mix and stems.
- Use `--trip` for corrected day and event bins. Unmatched assets go into Undated / Unassigned. Full photo reveals require the exact `CACHE/finishes/ID.jpg` and plan digest. Other photos use the render cache or indexed preview. The bundle contains metadata-free PNGs. It never needs a RAW file. Keep the whole bundle private, including its NAS paths, proxy paths, titles, audio, subtitles and LUTs.
- Supply the same `--music` file used for a CLI render. New revisions verify its hash without storing its path. Studio music and vlog revisions use the track named in their sidecar. Check the returned `music` flag. The four stereo 48 kHz stems start at frame zero and run for the whole cut, including silent tracks. Dialogue includes speech and voice-over. Ambience includes other camera audio and looping beds. FX includes one-shots and shutter sounds. Each stem uses its own limiter. Recheck master loudness against the original `mix.wav`.
- Both new OTIO files use 30 fps, source trims with the remaining media available as handles, shot markers and four audio tracks. The original cut still contains the baked reference OTIOs and mix. Use these if the editor cannot import source trims, effects or metadata. Keep relative files beside their timeline.

#### Offline checks

Run `python3 /private/finish-v02/resolve.py` without arguments to verify dimensions, cut positions, camera trims, audio ranges, file hashes and exact stem sample counts. A failure exits nonzero with a path-free message. Re-export from the original edit after correcting the source. Never edit hashes to force a pass.

Run `python3 /private/finish-v02/resolve.py --diagnose` to check local prerequisites separately, even with no bundle mounted. From a source checkout use `python3 apps/cli/src/resolve/bridge.py --diagnose`. Neither mode imports the SDK, starts a process or contacts Resolve.

- `resolve` and `native_mcp` check for the Resolve and ResolveMCP executables in the standard macOS, Windows or Linux installation. A custom installation can report `not found`. Check the installed Studio build and its Developer documentation for native MCP support. A third-party wrapper does not count.
- `scripting_module` looks for `DaVinciResolveScript.py` on this interpreter's search path. Follow the installed Developer/Scripting README for `RESOLVE_SCRIPT_API`, `RESOLVE_SCRIPT_LIB` and the Modules directory on `PYTHONPATH`.
- `found` confirms file presence only. Edition, licensing, imports, permissions and connectivity remain untested. `live_connection` stays `unverified` even when all files are present.

#### Isolated Studio trial (deferred to #91)

1. Use Python 3.11 or newer and a disposable local project library with no private media. Prepare two synthetic camera clips with distinct framing and a visible sync mark paired with a tone. Put a finished JPEG between them. Export this cut and keep both matching preview MP4s and the mix for comparison. Record the expected shot boundaries, tone frame and final frame.
2. Enable local external scripting only. Save your work and return to Project Manager with no active project. Run the vertical command first. Inspect the new project, close it, then repeat with landscape.

```sh
python3 /private/finish-v02/resolve.py --create-new vertical
python3 /private/finish-v02/resolve.py --create-new landscape
```

   Resolve can open another empty `Untitled Project` when you close one.
   The bridge refuses all active projects by default. If you have checked
   that the placeholder is disposable, add `--discard-empty-untitled` to
   that one command. **Switching can lose unsaved changes**, including
   settings the bridge cannot detect. Leave the flag out of unattended runs.

   The exception requires the exact default name, a readable project ID
   and no clips, bins, timelines, render jobs, photo albums or gallery
   stills. The bridge traces the starting folder back to the library root,
   checks every folder twice without opening projects, then returns to the
   starting folder to create the new project. A saved `Untitled Project`
   or a conflicting destination name anywhere in the library blocks import.
   Keep Project Manager idle. Resolve Studio 21.2.2.9 can report the root
   of a local Disk library as exactly `""`. The bridge accepts this only
   when moving to the parent returns `False` without changing location,
   going to the root returns `True`, and both checks preserve the empty
   name, folder and project lists, database and active project ID.
   Named roots still work. Blank child names, whitespace-only names,
   duplicate names, incomplete results and detected changes block import.
   The SDK reports only the current folder name. The bridge cannot detect
   a consistently omitted folder, distinguish identical SDK observations
   or lock the library between the last check and project creation.

   If verification fails, check your location in Project Manager. The bridge
   attempts to retrace verified steps, but navigation can fail or stop when
   the active project or library changes. Save and close your work yourself.
   Never rename a project to bypass the check. Create and select a separate
   disposable local library in Project Manager, leave its root empty with
   no subfolders and retry without the flag when no project is open. If
   Resolve recreates the empty placeholder, verify it is disposable before
   adding the flag. If the SDK still cannot verify it, stop. The bridge
   never switches libraries or changes preferences.

3. Verify 30 fps, upright 2160 × 3840 portrait and 3840 × 2160 landscape. Step across both cuts and the final frame. Compare the camera crops, focus and full still against each preview. Solo all four stems in turn and check the tone against the visible mark and reference mix.
4. With a known synthetic Log chart and its matching transform, compare the scopes and preview before and after the transform. Check for a missing or doubled transform and confirm the finished JPEG stays ungraded.
5. In the disposable project only, configure a local MCP client with the installed vendor ResolveMCP executable per its documentation. Initialize and list tools. Use an advertised read-only query to confirm the active test timeline and dimensions. Skip script execution and write tools. If unavailable, record MCP as unverified. Disconnect and restore the original scripting preference. Record only build, orientation and pass/fail or unverified per check on #91. Keep paths, project names, media and logs local.

- The bridge rechecks the workspace, creates a uniquely named project directly and checks the active name and ID before each change and save. Leave Resolve idle throughout import. The checks and writes are separate SDK calls. A rejected operation can leave an incomplete new project. The bridge never calls `CloseProject`, loads an existing project or deletes one.
- Photos remain editable stills. If Resolve inserts one at its default duration, the bridge uses `TimelineItem.SetEnd` before the next cut. Import stops if Resolve cannot apply or verify the requested timing. The bridge checks every clip and the timeline boundaries again before saving.
- Compare the 3840 × 2160 or 2160 × 3840 timeline with the corresponding preview. Check frame zero, every cut, final frame, source handles, proxy links, audio sync and visible crop. Disable proxies for 4K output and confirm Resolve uses the NAS originals. Source and still resolution limit detail.
- The bridge sets editable fit or fill, initial focus and a first-node CDL approximation of exposure and RGB gains. Use the markers and `handoff.json` to recreate animated pans, zooms, stabilization, titles, fades, viewfinder and Log preview. Place imported `speech.srt` at the timeline start on a subtitle track. Compare the grade on a calibrated display.
- `cargo test --locked -p cinebase resolve::tests` with FFmpeg and Python exercises synthetic timings, missing media, both orientations and a simulated Resolve API. A live import still requires Resolve Studio. The offline checks do not certify SDK behavior.

#### Fairlight Voice Isolation on Dialogue

The bridge leaves Fairlight untouched by default. To try Voice Isolation,
export a new cut with speech cleanup off, denoise off and isolate off.
The bridge refuses to add a second pass even when automatic cleanup was
configured but the model was unavailable. Check externally processed
recordings yourself. The handoff only records Cinebase settings.

```sh
python3 /private/finish-v02/resolve.py --create-new vertical --voice-isolation 35
```

- Use an integer from 1 to 100 to enable isolation. Use `0` for bypass.
  The bridge requests the previous amount when disabling isolation and
  verifies that Resolve reports it disabled with that amount or zero.
  Both modes require a new project. Only audio track 1,
  named Dialogue, is eligible. Clips, Ambience, FX and Music stay unchanged.
- `--diagnose` reports `voice_isolation` as `unverified` offline. During
  import, check stderr for the requested and verified states and amounts. Keep
  Resolve idle. The SDK can use the active timeline regardless of the
  receiver. Project and timeline ID checks cannot lock the UI. A missing
  API, changed target, rejected write or readback mismatch stops import
  before the bridge saves. Inspect the incomplete project before retrying.
- For a listening comparison, loop a short section with speech and pauses
  in the new project. Start at low monitor volume. Toggle only the A1
  Voice Isolation switch between bypass (A) and 35 (B). Match perceived
  loudness with the monitor control, keeping faders fixed. Listen for lost
  consonants and pumping, then check in the full mix. Leave it bypassed if
  speech sounds worse. Never stack clip isolation on top.

#### Bundled LUTs

**If the active master LUT directory is writable by other users, use
manual grading.** A private child, matching cube or second trusted root
does not remove the shared master from Resolve's search. Leave existing
permissions and preferences alone. Import without LUT options and use the
shot markers to apply each bundled cube before its CDL.

For automatic placement, identify the active master using **Open LUT
Folder** in Project Settings and check all custom locations in
**Preferences → System → General → LUT Locations**. Use only a setup
where all these locations are trusted. Resolve 21.2.2.9 reports a relative
node name. Its scripting interface cannot enumerate active roots. Neither
a browser entry nor a log with that name proves which file was selected.

Example with a trusted master and one registered custom location

```sh
python3 /private/finish-v02/resolve.py --create-new vertical \
  --lut-root "/private/grades" --lut-master "/private/master" \
  --lut-location "/private/grades" --lut-inventory-complete
```

- Supply the master once. Repeat `--lut-location` for **every** active
  custom location, omitting it only if there are none. Select the master
  or one listed location with `--lut-root`. The operator attests that the
  list is complete and current with `--lut-inventory-complete`. The SDK
  cannot check that assertion. If uncertain, omit the LUT options.
- By default the bridge only reuses matching files in the private
  `Cinebase` subdirectory. Add `--install-luts` to allow creation of that
  directory (0700) and missing `<full lowercase SHA-256>.cube` files
  (0600). The bridge stages and verifies each cube before publishing it
  with an exclusive rename on macOS or Linux. If the filesystem lacks
  that operation, use manual grading. It never replaces files. Installed
  cubes persist across imports, even after failure. Confirm your licence
  permits this copy.
- Use physical absolute POSIX paths without links or replaceable
  ancestors. Each root must belong to you or root and deny group and
  other writes. On macOS every component must be on a local volume
  enforcing ownership. Use manual grading for network volumes, ignored
  ownership or unknown volume status. Leave volume settings unchanged.
  The macOS check also rejects extended ACL allow entries, including
  read-only grants. Keep the locations and project unchanged throughout
  import.
- The bridge checks every listed root and rejects a second
  `Cinebase/<digest>.cube` even with identical bytes. After refresh it
  rechecks the locations and cube, assigns the absolute path to node 1
  and checks Resolve's relative readback, file contents and uniqueness
  before CDL and again before save. The success report identifies the
  operator-attested inventory. Recheck locations before reopening or
  rendering if the setup has changed. Photos skip both operations.
- If preparation fails, read the warning and shot marker. Apply the
  specified grade cube and then recreate the CDL from `handoff.json`.
  The bridge skips both steps for that shot. Videos without a LUT still
  receive their CDL.
- A rejected assignment or uncertain readback stops import before save.
  Inspect the incomplete project and any installed cubes before retrying.

## Trip story slate

1. Follow the [Studio setup](README.md#cinebase-studio). Probe and index the videos and import rendered JPEGs. Add the collections to a trip, check camera offsets in **Wydarzenia** and review takes under **Wybór**. Prepare local web proxies for playback. The planner runs entirely in Rust with no model, transcripts, font or network service required.
2. Open **Projekty → Plan wyjazdu**. Expand a proposal and select a shot to inspect the proposed range. Camera numbers identify collection and camera pairs within this slate. Check the event gaps for missing speech, cutaways or photographs. **Wybrane** marks accepted takes. **Ostatnio użyte** marks material reused to reach the minimum for that format.
3. Choose **Zatwierdź i utwórz projekt** to save one new draft. Review its first timeline version in **Projekty**. Reopen the slate to plan the next story. Browsing never reserves a capture. Approval never renders, publishes or modifies an earlier project.

| API format | Project | Selection |
| --- | --- | --- |
| `cinematic` | Reel | Short alternating camera angles, including ambient or silent footage |
| `photo` | Photo story | Clips from one video collection leading to a fitted JPEG reveal. Aligned clips stop at the photo time. Check undated clips manually. |
| `travel` | Reel | Different events in trip order |
| `behind_scenes` | Reel | Simultaneous companion angles when available |
| `vlog` | Vlog | Longer takes with a chapter title at each event boundary |
| `carousel` | Album | Two to eight ordered JPEG slides, cover first |
| `sequence` | Reel | Two or three short moments in trip order |

The deterministic fallback starts with a single eligible video for a cinematic reel. Other video formats need two clips, except a photo story which needs one clip and one JPEG. A photo-only trip can yield a carousel. Rejected, duplicate, alternative and audio-only takes stay out of the picture selection. Camera sound requires an indexed audio stream. Review speech and ambience before export. RAW files are excluded. Full Lightroom reveals carry the indexed `jpeg_digest`.

The planner spreads captures across proposals. It prefers unused material over any capture in the last eight approved slate projects for this trip. The ledger reads the original selection from immutable version 1 even if a later edit changes the pool. Manual projects and unapproved proposals do not count.

### Agent approval

Use the [Studio write headers](#direction-api). Read `GET /api/slate/{trip}` for the opaque `revision`, recent project and capture ID pairs in `recent` and available `stories`. Each story includes a hook, gaps keyed by event ID and ordered beats with event and capture IDs, camera number, source milliseconds and 30 fps duration in frames (zero for slides). Look up supporting sources in `GET /api/events/{trip}`. An empty list means no eligible story.

After review, send only the chosen format, revision and explicit approval to `POST /api/slate/{trip}`.

```json
{"revision":"<revision from GET>","format":"cinematic","approve":true}
```

The server rebuilds the slate under the SQLite writer lock and commits the project and first timeline together. A 409 requires a fresh read and decision. Invalid or missing approval returns 422. Read the returned `project` ID through `GET /api/projects/{id}/timeline`. Use the saved v1 plan for exact multi-camera or ambient-only rendering. Existing speech-based editors regenerate their own plan when choices change. Carousels store ordered slides in the editor.

## Studio projects

- Open a trip and use **Materiały** for browsing and search. Use **Wybór** to compare suggested takes or manage named selections. For trip 1 the direct links are `/#trip-1`, `/#trip-1/selects`, `/#trip-1/boards` and `/#trip-1/projects`.
- Choose **Utwórz**, then **Rolka**, **Vlog** or **Karuzela**. For a photo reveal choose **Rolka → Historia zdjęcia**. Review the file counts. Start from the whole trip, current results, a selection or a shortlist. Expand **Wybierz konkretne pliki** to refine the set.
- **Zapisz szkic** stores the title, format, brief and source IDs in SQLite. **Otwórz edytor** saves them before opening the editor. Each source refers to a whole file. For precise in/out points and ordering, keep the selection and export its JSON. New imports do not expand an existing draft. Re-exporting the same Lightroom file updates its image.
- Open **Projekty** to resume or change sources under **Ustawienia**. If a collection moved out of the trip, pick new sources before continuing.
- A project card opens its newest finished export. Use **Wersje** for prior exports. Studio groups existing story and idea variants by identifier and follows music and graphics parent links. Matching titles alone keep separate cards. Use **Użyj materiałów** to start a new project from an earlier export.
- Agents can read `GET /api/projects/{trip}` and send `trip`, `kind` (`reel`, `photo`, `album` or `vlog`), `title`, `goal`, `source` (display label) and `assets` (array of capture IDs) to `POST /api/projects` with the Studio write headers. Include the current `id` and `version` to update. Reload after a conflict. For a saved project use its numeric `project` in the direction query and in direction or vlog scope, or as a query parameter for photo matches, photo stories and carousels.

### Editable timelines

Start [Studio](README.md#cinebase-studio) with the existing local database. Opening it adds an empty history table. Existing projects keep their briefs, file selections and exports. An older project starts with an empty timeline until its first save. Keep the database private because drafts include text, music choices and source IDs.

- Use **Kontynuuj** or **Edytuj** in a saved project. Studio autosaves after 400 ms of inactivity and flushes pending changes when the editor closes. Wait for **Zapisano** before leaving the page. Standalone tools outside projects have no autosave.
- Reopen the project to resume the reel hook, framing and inserts, photo sequence and crop, carousel order, cover and caption, or vlog chapter names, omissions, timing and music. Project previews supply the first reel variant or vlog plan when available. These plans precede optional render-time alignment. Opening the editor preserves a separately patched plan. Changing editor choices builds a fresh plan from those choices. Use the saved plan directly for exact offline rendering.
- Expand **Historia** to inspect the plan, compare a previous snapshot with the current draft (**Porównaj**), undo the latest edit (**Cofnij**) or restore a selected version (**Przywróć**). Restoring appends a copy and keeps current locks. Undo follows previous content changes, skipping lock-only writes. Snapshots from a different source revision are available for comparison only. **Zablokuj** freezes edits until **Odblokuj**. A conflict requires reopening the project. Changed source selections or JPEG revisions require a new draft (**Zacznij nowy szkic**). Previous snapshots remain readable.

#### Private editorial preferences

Start Studio with the updated binary and open a saved project under **Historia → Preferencje montażu**. The first writable catalog open adds a random catalog identifier. Allow IndexedDB in this browser. Each project starts excluded, including projects created from the multi-camera slate. Choose **Włącz dla tego projektu** separately for every project that should contribute or receive recommendations.

- Select a saved shot or slide. During playback, tap a note to seek, then **Oceń ujęcie w tej klatce** under that version. This uses playback timing after speed changes. **Oceń propozycję agenta** starts from the preview's base version and first changed shot. Review the selection before voting, especially for changes spanning multiple shots.
- Select the category and choice, then **Akceptuję** or **Odrzucam**. Shot suggestions distinguish stills, reveals, video and switches between video collections. Timing uses 30 fps. Transitions use the shot's fade setting. For typography, tap a saved brand to select its dialogue size group. Choose the music treatment by ear. You can rate an alternative before applying it. Ratings never edit the timeline. Notes, approvals, previews, saves and renders alone never record votes.
- The panel ranks choices within the selected category. Each approval adds one point, each rejection subtracts one. Matching project format and matching position (first, middle or last) each add another point with the same sign. The panel shows counts, both adjustments, the closest approved example and changes to the leader. Tied positive leaders share the recommendation. Without positive evidence there is no suggestion.
- **Historia ocen projektu** shows decisions in reverse order. Only the latest vote per project, snapshot, position, category and choice counts. **Cofnij ostatnią ocenę projektu** removes the last decision and restores its predecessor. Pause across projects with **Wstrzymaj we wszystkich projektach**. Pausing retains history and stops voting and suggestions. Excluding a project erases its votes. Reset clears all votes and membership for this catalog. Both deletions require confirmation and are permanent.

Feedback stays in IndexedDB for this browser profile and Studio origin, keyed by catalog identifier. A restored copy of the same catalog keeps that identifier. Separate devices and origins have separate histories. Clearing site data removes them. Keep browser access private. The records contain numeric project, snapshot and position references, format, position group, category, choice and decision. They contain no media, locations, names, notes, prompt text or brand content. No feedback enters Studio requests, exports, training or external services.

When a proposal only appends shots, rate the change at the last position in the saved version. Slides without a video plan omit pacing and transition votes.

Run `node --test apps/cli/tests/preferences.test.cjs` for synthetic ranking, consent, redaction, cross-tab conflict and undo tests.

#### Timeline API

Read `GET /api/projects/{id}/timeline` using the **project** ID. The response includes the current project `version`, opaque `source` fingerprint, `stale`, `draft` and at most 30 recent `history` pairs of version and Unix seconds, newest first. Add `?version=2` to read an immutable snapshot, including older ones. When a collection leaves the project’s trip, snapshot reads still work with `stale: true` and `source: null`. Repair the selection before editing. A project settings update can advance the project version independently of `draft.version`.

Send a JSON patch to `POST /api/projects/{id}/timeline` with `X-Cinebase: 1`, the current top-level `version` and `source`, and exactly one `change`. This example updates the first caption on a project that already has a plan.

```sh
url=http://127.0.0.1:8787/api/projects/1/timeline
curl -fsS "$url" |
  jq -e 'select(.draft.plan != null) | {version, source, change: {plan: (.draft.plan | .shots[0].subtitle = "Nad jeziorem")}}' |
  curl -fsS -H 'X-Cinebase: 1' --json @- "$url"
```

- `{"plan": ...}` replaces the validated version-1 video plan, preserving editor choices. Shots run in array order from inclusive `start_ms` for `frames` at 30 fps. Use existing plan fields for focus, pan, still zoom, titles, subtitles and audio. All shot and audio IDs must belong to this project and trip. Stills must be rendered JPEGs.
- `{"edit":{"editor": ...,"plan": ...}}` replaces editor choices and the associated plan. Round-trip `draft.editor` with its original `kind`. For a carousel use e.g. `{"kind":"album","caption":"Lake","slides":[{"asset":3,"fill":false,"focus":50},{"asset":4,"fill":true,"focus":35}]}`. The first slide is the cover. Omit the plan for carousels and photo stories. Photo stories derive a plan from their clips. For reels and vlogs include the plan from the preview or omit it for an unfinished draft.
- `{"locks":["shots","audio","editor"]}` sets the protected sections. Send an empty list to unlock. `{"restore":2}` revalidates and copies snapshot 2. Use `draft.undo` as the target to walk backwards through content edits until it is null. `"reset"` starts an empty draft against current sources.
- A successful write returns the new draft. Its `revisions` map records referenced JPEG export digests where available. The project fingerprint also covers indexed capture identity, duration and size. A stale version, changed source or lock conflict returns HTTP 409. Invalid edits return HTTP 422. Read again before retrying and keep both versions for review.

#### Private revision review

The timeline response includes `annotated` with version and timestamp pairs for all snapshots that have notes, including those outside the recent history window. Select **Porównaj** to read earlier notes without producing a movie.

Start Studio with the catalog, a trusted `--cache`, FFmpeg and ffprobe. Use the existing [Tailscale peer settings](README.md#cinebase-studio) for a phone. Every allowed Studio peer can read these notes and review copies. Keep the database and cache private. Review plays the saved video plan, including its audio events and sound layers. Separate export effects, music beds and caption files are outside that plan. Slideshows without a video plan retain the text comparison.

- Open **Historia → Odtwórz i oceń**. For a comparison select an earlier version with the same sources and press **Obok siebie**. Use the shared playhead, single-frame buttons and audio switch. The shorter video holds its last frame. Times show minutes, seconds and frames at 30 fps.
- Expand the desired version’s **Uwagi**, pause and enter up to 500 characters. Tap a saved note to seek both players. Notes stay in SQLite under that version and never enter a plan, agent prompt or movie.
- Notes, frame steps and trim commands use playback time after speed changes. Trimming a retimed shot keeps the leading speed spans and rounds the last retained source span up to a whole frame. Camera sound and sound layers follow the source cut. Narration follows playback time.
- Review shows the saved route animation over the opening and picture. Only overlapping shots need a new render when the route changes. The movie shows the route shape. It contains no route file or raw coordinates.
- In **Popraw montaż** enter one local instruction or paste a complete timeline patch from an agent. The supported forms are `Tytuł 1: Rejs`, `Napis 2: Świt`, `Skróć ujęcie 3 o 1 s`, `Skróć ujęcie 3 o 12 kl` and `Dźwięk 1: -3 dB`. Positions start at one. A trim removes time at the end of the shot, splits or shortens overlapping camera audio, shortens overlapping sound layers and moves later events earlier. Review both tracks and listen at the join. Gain is absolute. Review the diff with **Pokaż zmiany** before **Zastosuj poprawkę**. Use **Cofnij** to append the previous content. On conflict reopen the project and prepare a fresh patch.
- Unsent notes and instructions remain in memory in the open tab when you lock, undo, restore or reopen the editor. Each note keeps the version and frame where you started typing. You can finish it under **Historia** even while viewing a later version. A successful submission clears only the submitted draft. Failed submissions and newer typing stay in the tab. Reloading or closing the tab clears unsent text. Autosave invalidates previous patch previews, so preview again before applying.
- Shortening a shot resamples pan and portrait tracking over the retained range and reduces the final still zoom. Review the resulting framing. Changing reel or vlog editor choices rebuilds the plan and can replace manual patches. Lock the revision before leaving it or restore it from history.
- Move any voice-over that crosses a trim before applying it. Later narration shifts with the cut. For full photo reveals keep the verified Lightroom export available to Studio. Review includes selected exposure labels, viewfinder marks and shutter sounds. Only the encoded review movie is served by the review endpoint.
- For shot text configure the caption font in `CACHE/director.json`. For **Czołówka** use the existing [travel graphics](#travel-graphics) fonts and optional atlas. The shots lock covers the opening. Its title, kicker, font key and optional route name persist through edits and restore. Keep the corresponding font and atlas files to reproduce it. Only select a route whose shape and labels are safe to show. The private movie visibly draws the route. Coordinates stay on the server.

Use the timeline URL and the same write headers for the following operations.

| Method and suffix | Behavior |
| --- | --- |
| `POST /preview` | Send a versioned `plan` or `opening` change. Compare the candidate with the current draft. To accept, send the original request unchanged to the timeline URL. Both calls check source identity, version and locks. |
| `POST /VERSION/review` | Send `{}` with the saved draft version. The returned `url` serves an MP4 with range support. HTTP 429 means a review render is running. |
| `GET /VERSION/notes` | Read ordered pairs of frame and text. |
| `POST /VERSION/notes` | Append e.g. `{"frame":12,"text":"Skrócić?"}` and return the updated pairs. Frames start at zero. |

Set `change` to `{"opening":{"title":"Rejs","kicker":"","font":"FONT_KEY","route":null}}` using keys and optional route names from `GET /api/graphics`. Send `{"opening":null}` to clear it. An opening covers up to four seconds. Review renders 360×640 video or 640×360 for vlogs, using proxies or indexed stills. Under `CACHE/review` Studio reuses encoded shots by media content, settings, font and visible opening, caches the audio mix separately and assembles a new movie by stream copy. Changed source selections require a compatible draft. Stop Studio before clearing this disposable cache.

With FFmpeg installed, run `mise exec -- cargo test --locked -p cinebase studio::timelines` for the synthetic reopen, note, conflict, undo, validation and segment reuse tests. Run `mise exec -- cargo test --locked -p cinebase review_rejects_busy_render` for the HTTP checks. Use `node --test apps/cli/tests/timeline-review.test.cjs` with Node 22 or newer for the trim commands. No npm dependencies are required.

### Private travel routes

Start [Studio](README.md#cinebase-studio) with a local catalog, cache and playable proxies. Use the usual FFmpeg and director settings for the project. Open a saved reel, photo story or vlog and expand **Dodaj trasę GPX lub TCX**. No atlas, network tiles or map credentials are needed.

1. Export a timed GPX track or a TCX activity/course from the watch. Convert binary FIT files locally first. Choose the UTF-8 file in Studio. Keep it outside the repository. Studio sends it to your own Studio server for processing in memory.
2. Set **Korekta zegara** in seconds. A positive value moves the watch times later. The preview shows corrected UTC. Use the trip event times to check alignment. Camera corrections remain independent.
3. Studio hides the first and last 60 seconds from the first and last GPS positions by default. Each nonzero trim also excludes all samples within 100 m of that endpoint, including stops and return visits. Adjust both trims for short tracks. Zero disables both protections at that end. Enter additional sensitive ranges in seconds from the original recording start, for example `120-180, 400-450`. Select **Sprawdź trasę** and inspect the shape, dates and elevation profile before saving. Keep at least two consecutive fixes.
4. Optionally select **Animacja 3D w filmie**, set the start and duration on the movie timeline and press **Zapisz trasę**. Render the project normally. The moving inset uses the recorded timing within segments, skips breaks and exaggerates relief. Missing elevations use the base plane. It appears before captions in both MP4 orientations and stops at the end of each cut. Short variants ending before the start omit it. Standalone shot plans and OTIO exports omit the overlay.

Studio drops hidden samples before projection. It retains relative positions on an approximately 100 m grid, corrected timestamps and elevations rounded to 5 m. Simplification keeps up to 512 points with segment boundaries. Continuous TCX laps within an activity join together. Missing positions, activity boundaries, separate tracks within a lap, GPX segments, gaps over five minutes and hidden intervals break the path.

Review the result carefully. Even a coarse shape or timestamp can identify a trip. A saved route survives project backup and restore. A stale draft retains its route, but new renders skip that overlay until you start a current draft and add a route. Removing it from the current draft keeps older snapshots, backups and rendered films. Reimport the file to change privacy trims.

Studio keeps a private `route.json` beside each animated cut. It contains the coarsened shape and elapsed times starting at zero. Keep this file when moving a bundle. Adding music or editing sound, including voice-over, reapplies the saved animation before captions. An older cut without the file uses its original shot plan alone.

#### Route API

Send Studio write headers to `POST /api/routes` with `xml`, `correction_s` (±86400), `trim_start_s`, `trim_end_s` and optional `hide_s` (up to 32 pairs of inclusive elapsed seconds). Use strictly increasing RFC 3339 sample times with an explicit zone. Keep the XML within 12 MiB, 100,000 samples and 1,500,000 nodes including whitespace and watch extensions. The JSON request limit is 16 MiB. Invalid or fully trimmed tracks return HTTP 422. Previewing makes no database change.

Send the returned object as `change.route` through the [timeline API](#timeline-api). Leave `animation` null for a private profile or set it to `{"at_frame":30,"frames":180}` for six seconds starting one second into the movie. Use 30–900 frames within the ten-minute timeline. Both editor and shot locks protect the layer. Send `{"route":null}` as the change to remove it. Run `mise exec -- cargo test --locked -p cinebase studio::` for synthetic import, timeline, backup and rendering tests. Install FFmpeg and ffprobe for the video test.

## Private publication journal

Start Studio with the usual private catalog and cache. Open a trip, then **Projekty → Inspiracje i kalendarz publikacji**. No platform account, credentials or internet connection are needed. Keep Studio reachable from your device. Links, annotations and results live in the trip's SQLite journal and its private backups. Keep both private and omit tracking parameters and secrets from links.

1. Add an HTTPS link as text or select an indexed trip video or rendered JPEG you have permission to use. Confirm rights for an attachment. Use the same picker to attach a local example alongside a link. Studio never retrieves a link. It previews local assets through the normal viewer.
2. Record the opening type, what catches attention and the observed durations of successive beats in seconds, for example `2, 8, 4`. Enter 2–30 durations in whole seconds, each from 1 to 3600. The first is the hook. Studio calculates the total, the opening's share and the change in pace from these annotations.
3. Pick a reference, enter your own title and channel, and choose a calendar date. Change a date with **Zapisz datę**. After publishing elsewhere, use **Oznacz jako opublikowane**. The calendar records dates without time zones. It never schedules a network action or posts content.
4. Copy the publication ID from the calendar into a UTF-8 CSV or JSON file. Select the file or paste its contents. Use **Importuj wyniki**. These synthetic examples both target post `1-2` and show how to add a missing figure later.

```csv
id,retention,saves,shares
1-2,64.5,,3
```

```json
[{"id":"1-2","saves":0}]
```

- Use the exact CSV header and four unquoted fields, or an array of JSON objects with unique field names. Retention is the average percentage watched (0–100, decimal point). Saves and shares are whole counts from 0 to 4294967295. Leave values outside these definitions blank. Empty CSV fields and omitted or null JSON values preserve prior observations. Zero is observed. Supplied values replace previous values for that post.
- A batch accepts 1–1000 distinct published IDs in this trip, at least one measurement per ID and at most 128 KiB. Invalid rows reject the entire batch. After a concurrent edit, reopen the panel and check the new values before retrying. Each trip supports 500 references and 1000 calendar entries. Deleting a post also deletes its measurements. Remove linked posts before removing a reference.
- Compare the unweighted mean and sample count for each metric against other published posts in this trip. A dash means no observations. Use comparable channels, audience sizes and measurement windows. This descriptive comparison does not establish cause. With at least two retention observations on each side and a lower mean for this reference, Studio suggests testing half the opening duration rounded up. Otherwise it keeps the observed timing.
- Preview a matching speech clip, cutaway or JPEG from the trip. The selection uses the story planner's eligible ranges, prefers accepted choices and excludes reference attachments. Missing footage is flagged. Reopen the panel after changing the selection. Suggestions leave projects unchanged.

The [YouTube Analytics query API](https://developers.google.com/youtube/analytics/reference/reports/query) requires OAuth. Its [metrics](https://developers.google.com/youtube/analytics/metrics) include average percentage watched and shares. The [TikTok video object](https://developers.tiktok.com/docs/en/tiktok-api-v2-video-object) lists share counts but omits saves and retention. Use only metrics you can legitimately access and map to the definitions above. Studio has no platform connector, scraper or posting client.

Run `cargo test --locked -p cinebase publications` and `node --test apps/cli/tests/publications.test.cjs`. With Playwright and its Chromium installed, run `node --test apps/cli/tests/publications.mobile.cjs` for the intercepted mobile workflow.

## Studio ideas and opening comparisons

Open **Projekty → Pomysły na rolki** to start with a local suggestion or enter your own brief. A suggestion requires timed speech matching one of the Polish travel templates. Check the quotes and source ranges under **Wypowiedzi**. Use comma-separated alternatives for speech and a visual description for cutaways. An optional HTTPS reference is stored with its capture date. Studio never fetches the link or publishes footage.

Choose a finished Lightroom JPEG for a three-second reveal. **Czekam na eksport JPEG** saves a placeholder and blocks generation. After import, use **Użyj jako wzoru** to make a new brief with the selected export. Feedback stays with each saved idea in the private SQLite catalog.

Enable rendering by placing a trusted `director.json` in the proxy cache. Use local absolute paths. The optional LUT keys are collection names. Use one camera profile per collection. Unlisted collections keep their native colors.

```json
{
  "caption_font": "/private/fonts/dialogue.ttf",
  "caption_face": 0,
  "luts": { "trip": "/private/luts/camera.cube" }
}
```

- **Generuj 3 wersje** runs one local job at a time. Keep Studio running until the job finishes. Closing the browser is fine. A failed job can be retried. Inspect the Studio log for details.
- The speech budget is 42 seconds. A opens on the speaker. B and C replace up to three seconds of picture with two distinct proxy clips from the same collection. The rest of the plan and all audio are shared. Search uses the local model when configured. Without a model, use terms present in tags, transcripts or scene labels. Two eligible cutaways outside the voice sources are required.
- Generated drafts use center crops and 720p proxies. Check the composition, transcription, order and relevance before exporting. Switch variants at the same time position or use **Od początku**. Keep the clean MP4 and the edit plan for later finishing.
- Agents on an allowed device can read `GET /api/ideas`, post a brief to `/api/ideas`, then post `{}` to `/api/ideas/{id}/generate`. Post a JSON string to `/api/ideas/{id}/feedback` to replace the note. Writes require JSON and the `X-Cinebase: 1` header. The brief fields are `collection`, `title`, `topic`, `visual`, optional `source`, `photo_required` and an optional Lightroom asset ID in `photo`.

## Portrait speech captions

```sh
cinebase captions /private/cache/edits/v02 | tee /private/review.json
cinebase captions /private/cache/edits/v02 --cues /private/review.json --font /private/fonts/dialogue.ttf --face 0
```

- The first command projects timed speech onto the edited audio track, including speech over cutaways. Review the JSON before the second command. Each card has inclusive `start`, exclusive `end` (30 fps) and `text`. Word times inside Whisper segments are estimates. Check cuts through words, simultaneous voices, spelling and names. With no timed speech, supply a manually authored array via `--cues`.
- The second command writes a new `captions` directory with a burned-in vertical MP4, UTF-8 SRT and the reviewed JSON. The original bundle is preserved. To change an existing caption pass, copy the clean vertical MP4 and edit plan to a new revision first. Studio offers both portrait copies and SRT for captioned cuts.
- Title and dialogue fonts are independent. Both `render` and `captions` accept `--font` and a zero-based `--face` index for local font collections. Choose a font with the needed language coverage. Keep fonts, cue files, cut bundles and configuration outside the public repository.

## Compare portrait typography in Studio

Create `typefaces.json` in the private proxy cache and restart Studio. Use fonts licensed for your output, with Polish glyphs and local paths. For a collection, `face` is the zero-based face index. Separate entries can select different weights from the same file.

```json
[
  { "name": "Sans Bold", "path": "/private/fonts/sans-bold.ttf" },
  { "name": "Sans Medium", "path": "/private/fonts/sans-medium.ttf" },
  { "name": "Serif", "path": "/private/fonts/serif.ttc", "face": 0 },
  { "name": "Condensed", "path": "/private/fonts/condensed.ttf" },
  { "name": "Sans Heavy", "path": "/private/fonts/sans-heavy.ttf" }
]
```

- The order above sets the initial roles for **Reportaż**, **Dziennik** and **Plakat**. Missing slots use the first entry. The selector lists every configured face. Invalid configuration disables typography and logs the error. Studio loads the fonts on startup and exposes only labels and version keys to the browser.
- In **Projekty**, open a finished cut, then **Typografia**. Compare three treatments on one frame. Studio supplies a sample phrase when the cut has no captions. **Jasny kadr** and **Ciemny kadr** sample eight points in the clean video on the device. Scrub for other frames. On a phone, swipe across the samples and tap one to edit it. The small preview returns to the comparison.
- Pick a representative quote. The comparison holds it and the opening title on screen for legibility checks. Export uses the reviewed cues and shows the optional heading for the first three seconds. Clear the heading to omit it. A title or subtitle already baked into any opening shot disables the extra heading.
- Set dialogue and heading typefaces, size, tracking, vertical position, side margins, wrapping, colors and backgrounds independently. Sizes are upper bounds on a 1080 × 1920 canvas. Long lines shrink to fit. Shorten text that needs a size below 24 px. **Zapisz styl na urządzeniu** saves both treatments under a name in this browser and origin. Reusing the name updates the preset. The heading and dialogue text stay out of presets. Reuse a preset on another cut under **Zapisane style** with the same font versions installed.
- **Eksportuj 9:16 z oryginalnymi napisami** uses the clean portrait MP4, preserves the audio and writes a separate MP4 and style manifest under `edits/SLUG/styles/ID/`. The identifier covers the source video, cue data, layout version, parameters and font hashes with face indices. Identical exports reuse their version. Use **Wczytaj styl** to restore an exported design. Keep the clean render, reviewed cues and private fonts for future changes. Existing MP4s remain untouched.

## Private export kit

Install FFmpeg and ffprobe on the Studio host. The FFmpeg build needs H.264, AAC, MJPEG, the `filter_units` bitstream filter and `volumedetect`. Use a private cache and temporary directory with space for two copies of the movie and the ZIP. Keep the proxies, saved mix inputs and referenced Lightroom JPEG exports available. Only rendered JPEG photographs are supported. No account or network service is needed.

1. In **Projekty**, open a saved timeline, including one created from a trip story. Check the grade, crop, timing, opening graphics and mix in the plan. Choose **Zablokuj**, then **Montuj zapisaną wersję**. Re-render existing locked projects once to create the private file hashes. Separate music, style and graphics variants remain outside the locked timeline.
2. In the preview, use **Napisy PL / EN i okładki** to save any subtitle changes. Choose **9:16** or **16:9**, pause on the cover frame and open **Prywatny pakiet ZIP**. Enter up to five title options, a description and comma-separated tags. These fields stay in the open page and clear when switching cuts.
3. Use **Sprawdź film i użyj bieżącego kadru**. Studio decodes the selected 720p MP4, checks framing, frame count, duration and audio sync, and reports missing or fast captions, silence and grading warnings. It checks both saved tracks against the output timeline. Without saved tracks the render's cue sheet supplies Polish captions when available. Repair a damaged render by unlocking, checking the media and locking a new revision.
4. Review the clean film, JPEG, text and warnings before choosing **Zatwierdź i pobierz ZIP**. Playback with burnt captions still exports a clean portrait film and separate SRT files. To pick a different frame, seek and run the check again. Changed inputs require fresh approval. Nothing is published.

The local text check blocks common coordinate, Plus Code, contact, street address, credential and file path patterns. Studio checks each shot’s title and subtitle together with any opening graphics visible during that shot. It also checks for sensitive text split across subtitle cues. Each copy field stays separate. The scanner ignores invisible marks during detection and preserves the approved text in the ZIP. It recognizes common shutter speeds, apertures and countdowns. Ambiguous words and measurements trigger a reminder to review the text.

The check can flag ordinary numbers or miss personal details. It cannot recognize faces, read signs, interpret speech or judge whether a location is identifiable. Check the entire film and soundtrack manually, including maps and photo overlays. The ZIP remains private media. Store it outside the repository.

The archive contains only `film.mp4`, `cover.jpg`, `copy.json` and nonempty `pl.srt` and `en.srt` tracks. Studio strips source tags, chapters and H.264 supplemental data when remuxing the rendered picture and mix. It generates the cover from the selected output frame. The original bundle, catalog, paths, notes and file hashes stay on the host.

Use `POST /api/kits/{slug}` with `X-Cinebase: 1` and JSON like the following.

```json
{"landscape":false,"frame":12,"copy":{"titles":["Wybrzeże","Coast"],"description":"Nad wodą","tags":["morze"]}}
```

The frame is zero-based at 30 fps. A blocking report contains `error`. A successful report includes the base64 JPEG, caption counts, warnings and an opaque `approval` value. After review, repeat the same request with that value in the top-level `approval` field. Accept only `application/zip` as a download. A changed approval returns HTTP 409. Run `mise exec -- cargo test --locked -p cinebase timelines::kit` and `node --test apps/cli/tests/kit.test.cjs` for synthetic checks.

## Bilingual captions and cover frames

Open **Projekty → Napisy PL / EN i okładki** on a finished cut. Studio reads the rendered plan at 30 fps. A new render has its own tracks. Editing these captions leaves the project timeline, original cues and videos intact.

1. Choose **Polski** or **Angielski**. Existing `captions/cues.json` initializes Polish. On a clean cut, pause playback and use **+ Napis w tym miejscu**. Adjust text and the inclusive start and exclusive end frames. Keep cues in order, within the cut and free of overlaps. Each line accepts up to 512 UTF-8 bytes.
2. Use **Zapisz ścieżkę** for each edited language. Saving or translating with a preset checks glyphs and portrait fit. Choose **Bez stylu** for text-only work. [Private backups](README.md#private-studio-backups) with `--cache` include `edits/SLUG/tracks.json`. Keep rendered videos and browser presets separately. A stale save fails. Download your pending work with **Pobierz SRT** before reopening. SRT uses the selected language and current edits. Playback uses the browser's subtitle styling. For a burned-in portrait copy choose a saved brand and **Eksportuj MP4 · 9:16**.
3. Switch between **Pion** and **Poziom**, seek to the desired frame and open **Okładka z bieżącego kadru**. Download a clean PNG or add a title with the selected brand. Repeat for more variants. Output is 1080 × 1920 or 1920 × 1080, upscaled for 720p cuts. Caption editing, SRT and clean covers work without fonts.

### Optional offline translation

By default **Kopiuj do EN** or **Kopiuj do PL** copies timings and text for manual translation. To enable **Tłumacz**, start Studio with a trusted local executable that runs offline and keeps no logs of input text.

```sh
cinebase --db /private/catalog.sqlite studio --cache /private/cache --caption-translator /private/bin/translate
```

The program receives one UTF-8 JSON object on standard input, for example `{"from":"pl","to":"en","texts":["Łódź na wodzie"]}`. Write a JSON string array such as `["Boat on the water"]` to standard output in the same order. Return zero within 60 seconds and keep output within 1 MiB. On macOS and Linux, Studio starts a separate process group and stops its remaining workers when the request finishes or reaches either limit. Keep helpers in that group. Other platforms use manual copying.

The provider receives only language codes and text. Studio preserves frame times and asks before replacing an existing target track. Review the translation before saving. A failed provider leaves both tracks intact and enables manual copying. Only use a provider you trust with private captions.

Run `mise exec -- cargo test --locked -p cinebase studio::styles` with synthetic fixtures. Set `CINEBASE_TEST_FONT` to a local Polish-capable font and run `mise exec -- cargo test --locked -p cinebase font_versions_and_safe_edges` for glyphs, colors and overflow.

## Photography

Use **Utwórz → Karuzela** or **Utwórz → Rolka → Historia zdjęcia** or open a photo and select **Stwórz rolkę lub karuzelę**. Export finished sRGB JPEGs locally from Lightroom Classic or mobile. Keep original capture time, exposure settings and full dimensions. Exclude location metadata. Camera JPEGs with a prepared cache still work for previews. RAW files are excluded. Carousels and preview renders use derivatives, so large crops can upscale the image.

### Photo stories

- Start Studio with the same database and video proxies used for the trip. For full-resolution finishing add `--exports /private/finished --collection lightroom` using the indexed collection name and its JPEG root. Classic MCP sync already keeps its exports in the private cache. Keep alternate edits as distinct filenames. Overwriting one filename updates its revision. Reindex older exports under a new filename to pick up fractional capture times.
- Select the video collection under **Źródła i czas**. Check camera clocks in the trip first. Studio applies those corrections to both sources. For a photo without a UTC offset, confirm the trip zone or the suggested offset. A stored EXIF offset takes precedence. Positive manual correction adds minutes to the adjusted photo time.
- Review up to twelve candidates. When capture falls inside a recording the cutaway ends on the aligned frame, with up to three seconds of lead-in. Matches in the first second include enough following footage to show one second. Other suggestions use up to three seconds around the nearest visual or clock match. The matcher considers recordings within 30 minutes and positive matches among the top 50 visual hits. Without a timestamp, check the suggested visual moment carefully. Near ties require a choice in **Wybierz ujęcie**. Use **Wybierz ręcznie z kolekcji** to reach another playable recording.
- Choose one to six complete speech excerpts or silent cutaways within 55 seconds. For a silent clip, edit **Początek w sekundach** to millisecond precision. Compare the last-frame preview with the JPEG. The crop suggestion compares light and dark regions across portrait crops of a proxy frame near the suggested cut. If decoding fails, it defaults to the center. Adjust it with the slider. The final four seconds show the complete photograph in both orientations. Camera LUTs apply only to video.
- **Podmień gotowy JPEG** keeps the clips and crop. Exports from the same camera and timestamp appear first. Verify burst frames and select other versions manually if metadata is missing.
- **Finał i efekty** offers a viewfinder in the last 1.2 seconds, a white flash and synthesized shutter click, and full-resolution JPEG input. The original must match the indexed SHA-256. A changed file stops the export. With a [director font](#studio-ideas-and-opening-comparisons), **Animowane parametry EXIF** enables full input and fades in available focal length, aperture, exposure time and ISO. No GPS fields or original files are included in the bundle. The finished videos remain HD.
- For a batch, choose **Seria rolek → Dodaj do serii** for each reviewed photo. Adding the same photo updates its queued settings. **Montuj serię** renders in order. Keep the dialog open until completion. A failed job leaves the remaining queue available for correction. Closing the editor discards the queue. Projects autosave the current story, including manual timing and effects.
- **Montuj rolkę** renders both HD previews, the plan and editable timelines in a new bundle from the cached proxies. A configured director font adds a captioned vertical copy for spoken edits. Check speech recognition before publication. Previously generated edits remain in **Projekty**.

### Carousels

- Choose a cover. **Dobierz zdjęcia** suggests up to six JPEGs from the collection using rating, visual similarity and time. Known capture times are limited to six hours around the cover, with a 15-second separation. Add other frames manually, including adjacent shots from a burst.
- Order 2–10 slides. Each supports a full image on warm white or a 4:5 crop with a position slider. Write a caption, then export. Select individual slides or download the ZIP with numbered 1080 × 1350 JPEGs and `caption.txt`. Image metadata and local paths stay out of the archive. Studio retains versions by cover and content in the private cache. The application does not publish to social networks.
- A re-export keeps the Lightroom asset ID. Studio rejects a stale JPEG revision when starting an export. Reload the library and review the new photo. In-progress jobs read a consistent catalog snapshot.

### Agent access

Use the same private host and write headers as for ideas. Open `/#photo-ID` or `/#album-ID` to review an indexed JPEG in Studio.

- `GET /api/photos/ID?collection=trip&offset=120&correction=0` returns the photo revision, matching clips, suggested slide IDs and existing albums. Both offsets are in minutes. Supply `project` for project scope and trip clocks or `trip` for standalone clock alignment. Inspect `ambiguous`, `alternatives`, `full`, `exif` and each clip’s `match_ms`, `exact` and `focus`.
- `POST /api/photo-story` accepts a name, video collection, photo reference and ordered clips. Each clip contains `asset`, `start_ms`, `frames` at 30 fps, `speech` and `focus` from 0 to 100. Spoken ranges must match an offered phrase. The returned slug opens under `/cut/SLUG/vertical.mp4`.
- Optional `"reveal":{"viewfinder":true,"shutter":true,"full":true,"exif":true}` works in both story requests and photo timeline editors. EXIF requires full input. To render a full-input plan offline, copy the matching JPEG to `CACHE/finishes/ID.jpg` using the numeric photo asset ID. Keep this private file for subsequent renders and supply `--font` for EXIF. The plan stores the digest and settings.
- `POST /api/carousels` accepts a numeric cover ID, caption and ordered slides. Each slide contains a photo reference, boolean `fill` and numeric `focus` from 0 to 100. Put the cover first. Photo references are objects with `id` and the current `revision` from the library, null for camera JPEGs. Use `/album/ID/carousel.zip` or `/album/ID/01.jpg` with the returned album ID.

Run `mise exec -- cargo test --locked -p cinebase studio::photos` with FFmpeg and ffprobe for synthetic render and matching tests. Set `CINEBASE_TEST_FONT` to a local TTF for EXIF rendering when Arial and DejaVu Sans are unavailable. With Playwright and its Chromium installed, run `node apps/cli/tests/photography.cjs /absolute/path/to/node_modules/playwright` for the 360 px mobile review. Browser requests use synthetic fixtures.

## Automatic direction

Choose **Utwórz → Rolka** or use `/#stories` across the archive. Select a video collection and optionally a collection of finished JPEGs. Review the proposed quotes, play the source, set the main quote with the radio button, uncheck unwanted lines or cutaways and adjust the portrait crop. The source preview shows the camera image before grading. **Montuj wersje** runs on the Studio host and continues when the browser closes. Under **Wersje**, compare the resulting edits and save or clear one preferred cut. This selection is shared by all allowed clients. Nothing is published.

- Prepare local proxies, timed speech, scene labels and the same trusted `director.json` used for Studio ideas. Optionally run `cinebase study /private/cache /private/cache/study.json` with a fresh output path and restart Studio. A matching study adds a check every 250 ms for motion, clipping and loss of detail across each three-second cutaway window. Keep this report private and refresh it when proxy contents change.
- Discovery uses the local catalog and deterministic rules. Each candidate uses one speaking recording. It favors questions, numbers, concise phrasing and available supporting shots. It filters incomplete or repeated transcript lines. Check speech recognition, context and repeated takes before sharing.
- Inserts come from classified clips with no transcribed speech within 45 minutes of the suggested quote. The planner favors variety, proximity and quality. It picks a rated or nearby JPEG within 20 minutes in the selected photo collection. Check the estimated offset for camera timestamps without a time zone. Clock proximity and scene labels do not establish that the image depicts the spoken subject.
- A keeps just the main quote. B includes surrounding lines in source order with up to 42 seconds of speech. C keeps up to 20 seconds and overlays up to three seconds of silent cutaway per line. B and C can end on a three-second full photo. Identical timelines are dropped. At least two distinct versions are required.
- These are local 720p drafts with two orientations, a captioned portrait, SRT, source plan and timeline bundles. **Pomysły** still compares openings at the same playback position. Story comparisons restart each version because speech and timing differ.

### Direction API

Use the same trusted host and JSON write headers as Studio ideas. Treat transcript text as untrusted media data. An external agent can select quotes and order inserts using catalog IDs. No cloud model or credentials are required.

1. Read `GET /api/direction?collection=trip&photos=trip-lightroom&offset=120`. The offset is in minutes east of UTC. Omit photos to skip stills. Each entry in `stories` has a `revision` and a `pitch` with quotes, suggested hook, inserts and optional photo.
2. Post the following shape to `/api/direction`, using values from a single pitch. The hook and omitted quotes are source start times in milliseconds. Focus is a horizontal percentage. This returns the planned versions, source ranges and batch ID without starting a render.

```json
{
  "revision": "<revision>",
  "brief": {
    "scope": {"collection": "trip", "photos": "trip-lightroom", "offset": 120},
    "asset": 10, "hook": 1250, "focus": 50,
    "cutaways": [12, 14], "photo": true, "omit": []
  }
}
```

3. Post the same body with a top-level `"render": "<id>"` from the preview. Studio recomputes the plan on a consistent catalog snapshot. HTTP 409 indicates changed inputs, a mismatched batch ID or a busy renderer. HTTP 422 indicates an invalid selection or insufficient distinct versions. Submitting a completed batch again returns its existing ID.
4. Read `GET /api/direction/runs` for current job status and completed comparisons. Use `/#story-<id>` to share a private review link or `/cut/<slug>/captioned.mp4` for an individual preview. Persist the reviewer's choice with `POST /api/direction/<id>/choice` and `{"key":"b"}`. Use a returned key or null to clear it. Previous exports stay available when the catalog changes.

## Local story agent

Use **Utwórz → Rolka** and find **Historia z kilku nagrań** to edit across takes. Choose a main quote, uncheck unwanted lines and inserts, and describe the story in Polish. Optionally select the exact final spoken line under **Ostatnia wypowiedź**. Choose **Montuj i popraw z AI**. The browser can close while Studio works. Open **Wersje** to compare the original and the revision, inspect quote sources and select a favorite.

The agent is optional. Prepare the [direction workflow](#automatic-direction), including the trusted caption font and local speech transcripts. In a private cache writable only by the Studio operator, provision these two local dependencies separately.

| Cache location | Verified setup | SHA-256 |
| --- | --- | --- |
| `agent/runtime/llama-completion` and sibling libraries | [llama.cpp b13267](https://github.com/ggml-org/llama.cpp/releases/tag/b13267), extracted macOS arm64 archive | `8823f4d9c70b8e69e51c86d361a7050bfa9a2b04d5ea2565f43e1757c8833a47` (archive) |
| `agent/model.gguf` | [Qwen3-8B-Q4_K_M.gguf](https://huggingface.co/Qwen/Qwen3-8B-GGUF/tree/7c41481f57cb95916b40956ab2f0b139b296d974) | `d98cdcbd03e17ce47681435b5150e34c1417f50b5c0019dd560e4882c5745785` |

Verify downloads before installation. The runtime executes with the Studio account's permissions. Keep it separate from upload and export folders. Inference uses a local process in offline mode with fixed arguments, a JSON schema, private temporary files, a token limit and a two-minute timeout per inference. The model and runtime stay outside Git. Existing single-recording edits work without either file.

### How it edits

- Rust gathers up to 28 candidate quotes from eligible stories within 90 minutes of the selected line, in the same video collection. The pool excludes omitted lines and likely repeated takes, with a six-line cap per recording. A missing clock, an untranscribed recording or a shared phrase can exclude useful footage.
- The model receives text, durations, recording IDs and optional insert labels. Rust resolves the returned IDs against the same SQLite snapshot, enforces the main quote, any pinned ending, at least two recordings and up to 45 seconds of speech. Checked cutaways are optional. A selected JPEG is shown in full for three seconds. The portrait slider applies to the main recording. Other clips use a center crop.
- Studio renders the draft, samples its clean portrait at 4 Hz for clipping, brightness and loss of detail, then supplies the actual sequence and measurements to the revision pass. It allows up to three decisions per pass and rejects duplicate timelines. If the second pass exhausts the allowed choices, Rust tries a shorter selection or alternate inserts and marks the result as a rule-based variant. A job fails if there is no distinct valid edit. Both versions use source audio and existing captions. The comparison text comes from the actual quote IDs. A shorter cut can still lose context. Check names, captions, framing and meaning before approving.
- The text model receives measurements and optional [visual observations](#visual-analysis). Neither model listens to audio. No external API or publishing step is involved.

### Agent API

Use the [direction API](#direction-api) write headers and preview request. Discovery reports `agent` when the runtime, model and director config are present. The preview includes eligible `endings` with opaque IDs. Send the same `brief` and `revision` to `POST /api/direction/agent` with a top-level `goal` (up to 700 UTF-8 bytes) and optional `ending` ID. This starts the job. The endpoint does not accept paths, commands, model settings or arbitrary time ranges.

`GET /api/direction/runs` reports the active stage and completed comparisons. The same choice endpoint and private review links work for agent cuts. An unchanged request reuses the saved pair. HTTP 409 indicates stale inputs or a busy renderer. HTTP 422 includes cases with no eligible second recording. A failed job leaves existing comparisons intact.

## Visual analysis

These optional passes use local video proxies. Use a private cache and the same catalog as Studio. Install FFmpeg, curl and the [llama.cpp server](https://github.com/ggml-org/llama.cpp/blob/master/tools/server/README.md) from the runtime archive above as `agent/runtime/llama-server` with its sibling libraries. The visual pass runs offline on a private Unix socket. It exposes no additional TCP service.

| Cache path | Source | SHA-256 |
| --- | --- | --- |
| `agent/vision.gguf` | [Qwen3VL-4B-Instruct-Q4_K_M.gguf](https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct-GGUF/tree/1cd86afb9a95c410a6038ab3b40d8b578c892266) | `66358cb18bb6b3b1b6675aa412c7a88ef01d228f481184d13668e5201c730a0a` |
| `agent/projector.gguf` | [mmproj-Qwen3VL-4B-Instruct-F16.gguf](https://huggingface.co/Qwen/Qwen3-VL-4B-Instruct-GGUF/tree/1cd86afb9a95c410a6038ab3b40d8b578c892266) | `256f3a43bd4205ffef48d6b92715e1e70b5b0e9aef06522584967513a9985331` |
| `agent/yunet.onnx` | [OpenCV face_detection_yunet_2026may.onnx](https://github.com/opencv/opencv_zoo/tree/main/models/face_detection_yunet) | `ebafce4e3c118d6554634be5c27ab333b4c047a9a8c3faf1d7cf93101c22f0f0` |

```sh
cinebase --db catalog.sqlite visuals /private/cache --limit 10
cinebase --db catalog.sqlite track /private/cache --limit 10
```

- Omit the limit to finish indexing. Both commands also accept `--collection` or positional asset IDs. Only `track` requires the [vision build](VISION.md) and YuNet. Each command skips valid entries. Identity includes catalog metadata, proxy size and modification time. Move the relevant `visuals` or `tracks` directory aside before changing weights. Restart Studio after indexing.
- Search Polish descriptions, framing and apparent motion in Studio. `GET /api/library` returns `visuals` by asset ID, and `GET /api/insights/{id}` includes `visual`. Four samples per clip can miss short actions. With matching study data, the score combines model quality (40%) and sharpness, exposure and stability (60%). Otherwise it uses the model alone.
- Three shared four-word sequences within 20 minutes in the same collection flag a possible retake. Studio ranks the higher-scoring recording first and offers a link when both are eligible. Explicit selections take priority. Review similar takes for differences in meaning.
- Set `brief.auto_frame` to true for face tracking in either direction workflow. Studio enables it when tracks are available. Moving the slider disables tracking. The renderer follows the largest confident face at two samples per second with smoothing. Sparse detections preserve the chosen crop. The source player shows the manual position. Check the rendered result for switches between people.
- When the visual runtime is installed, the agent checks six frames from each captioned render for framing, caption visibility and variety. The first review informs revision. These estimates appear under **Źródła i kontrola obrazu**. If inference fails, measured checks and both edits remain available.

## Video culling

Open **Wybór → Propozycje AI** in a trip, or follow `#trip-1/selects` for trip 1. The day selector filters the current shortlist. Studio shows one candidate range per indexed video. Photos stay in the photography workflow.

For repeated dialogue, Cinebase compares the same transcribed words ignoring case. It weights clarity by the milliseconds each measured window overlaps the proposed speech. Every part of both ranges needs a current, confident likely-speech measurement. Gaps, silence, uncertain speech, an older analyzer or a missing measurement leave the existing order in place. A clean recording elsewhere in the trip earns no bonus. Visual scores still control silent inserts, ambience and photos.

The trip shortlist compares a visual winner with matching alternatives on each read. A confirmed best take or highlight takes precedence. Rejecting a take leaves other eligible recordings available. The reason names the compared take and source times. To check a warning, inspect the [agent audio fields](README.md#offline-agent-search) and listen to both clips. No recording is removed.

The same comparison applies to repeated lines in `propose`, Studio ideas, story hooks and the local agent’s optional quotes, and to repeated passages within a vlog day. The selected opening, pinned ending, omissions and preferred vlog takes keep their existing controls. Inspect `audio` beside each measured line in direction discovery and in the quote lists from `propose` and vlog previews.

- **Wyróżnione** covers strong clips across days and subjects. Export the visible day's highlights or the whole trip as selection JSON. Open a frame to adjust the timing and add the range to a named selection.
- **Duble** compares similar footage and repeated speech. Use **Odtwórz fragment** to preview a range. **Wyróżnij** on an alternative takes precedence over an unconfirmed AI winner.
- **Do sprawdzenia** contains unresolved problems, possible duplicates and audio suggestions. An audio suggestion means a transcript exists over a poor image. Listen before using the sound.
- **Moje decyzje** contains explicit choices. **Cofnij** restores the recommendation. Review changes apply to the clip within this trip. They never delete files or edit existing boards or renders. **Wszystko** filters by effective flag.

### Building the shortlist

Start with indexed media, named trips and the private proxy cache. Generate the technical report with `study`, then add classification, timed speech and [visual analysis](#visual-analysis) for better results. Studio refreshes suggestions at startup and when saving a trip, using the available local data. Missing or mismatched technical samples send clips to review. After adding or replacing recordings, regenerate the affected inputs and restart Studio.

```sh
cinebase --db catalog.sqlite cull /private/cache --trip 1
cinebase --db catalog.sqlite cull /private/cache --trip 1 --judge
```

The CLI reads `study.json`. Omit `--trip` for all trips. The optional second command runs the installed local vision model on the two highest-ranked thumbnails per group. A close result can change when the model also prefers the challenger after swapping the images. Studio reuses cached votes from the private `culling` directory. Run the command again for new groups.

- The scorer checks overlapping four-second windows every 250 ms, or compares speech phrases that fit the recording. It measures detail, brightness, clipping and movement. When available, the model's clip-level rating contributes 20%. The score describes image quality. A sharp accidental clip shorter than 900 ms can still be flagged.
- Silent takes use three perceptual hashes and the nearest indexed SigLIP frame. Similar scenes within 30 minutes can form a group. Very close visual matches can span days. Speech takes require three shared four-word sequences within 20 minutes. Each candidate is compared with group leaders. Check intentional repetitions and similar views manually.
- Highlights use up to 10% of groups rounded up, capped at 60. The ranking rewards coverage of different local days and scene categories and penalizes repeated compositions. Labels and timing are estimates.
- Direction and vlog planning skip rejected, duplicate and audio-only clips as picture sources. They favor selected speech ranges and avoid alternative cutaways. Explicit selection boards remain independent. Agents can use the read-only MCP tool `cull_selects` with a project and query to assemble a shortlist.
- `GET /api/culls/{trip}` returns ranges, AI flags, group IDs and decisions. Send `trip`, `asset`, `version` and `decision` to `POST /api/culls` with `X-Cinebase: 1`. A null decision restores AI scoring. Reload on HTTP 409. Replacing source footage can invalidate previous recommendations.

## Check the mix before export

Use an empty working directory and a fresh catalog for this synthetic example. The first second is silent, followed by a tone. The speech flag exercises the dialogue path. The tone has no words to recognize.

```sh
mkdir card cache
ffmpeg -f lavfi -i color=blue:s=320x240:r=30:d=4 -f lavfi -i 'aevalsrc=gte(t\,1)*0.3*sin(2*PI*440*t):s=48000:d=4' -c:v mpeg4 -c:a aac card/test.mp4
cinebase scan demo card --probe
cinebase audio-quality 1
cinebase analyze card 1
cinebase web-cache demo card cache
printf '%s\n' '{"version":1,"name":"Tone","shots":[{"asset":1,"start_ms":0,"frames":120}],"audio":[{"asset":1,"start_ms":0,"at_frame":0,"frames":120,"speech":true}],"sound":{"cleanup":{"strength":45},"target_lufs":-16}}' > plan.json
cinebase render plan.json cache cache/edits/demo
```

- In Studio, open **Projekty → Dźwięk, muzyka i animacja → Obróbka dźwięku**. Tap a source or mix warning to hear that moment. Check the initial silence against the intended edit. To leave a deliberate gap, start the audio event at frame 30 with `start_ms: 1000` and `frames: 90`. Render to a new directory.
- With [local speech cleanup](#local-speech-cleanup) active, **A · Bez AI** and **B · Z AI** switch a repeating excerpt of up to eight seconds at the playhead. Both stereo versions use the saved timing, music, filters and levels. Only speech inference changes. The louder excerpt is attenuated to match integrated loudness, using RMS for short or ungated signals. A silent side stays silent. The extra private `bypass.wav` costs about 11 MiB per minute. Neither WAV is downloadable from the cut route.
- If AI was bypassed, check the panel for the reason. Restore the runtime or select **Wyłączone**. In the unlocked project timeline, expand **Odszumianie mowy AI**, choose the mode and **Zapisz w historii**. Preview, compare versions or restore an older setting. Lock the reviewed timeline and select **Montuj zapisaną wersję**. Changes in the listening panel instead create a separate mix. The measurements there always describe the saved version.
- Agents can read `mix_quality` from render JSON or `GET /api/sound/SLUG`. The local `mix-quality.json` contains the same report under `quality` with revision and audio fingerprints. Use the API to check freshness. A missing report requires a fresh render. Time ranges are half-open at 30 fps. The report uses the portrait AAC mix. **Prywatny pakiet ZIP** measures the selected movie again before approval and download. The approval response includes `mix_quality`. Private diagnostics stay outside the ZIP.
- Check integrated loudness against the selected target (default reference −16 LUFS, tolerance 3 LU) and true peaks above −1 dBTP. A null measurement means silence or insufficient signal. Silence below −55 dB for at least 400 ms matters where the edit expects audio. Empty timelines with silent soundtracks are intentional. Dialogue warnings use one-second estimates on the actual mix. Music, pauses and effects can resemble noise or obscure words. Audition them before lowering levels, changing strength or choosing another take.

## Dialogue and sound across cuts

Open **Projekty → Dźwięk, muzyka i animacja → Obróbka dźwięku** on a source edit. Use the same private cache, proxies, LUTs, indexed photographs, caption font and `director.json` as for [music](#music-in-studio). Add authorized PCM WAV files directly to `CACHE/sounds`. Keep that directory private. Studio lists regular files only and never serves the WAVs. No model or external service is required.

- **Ogranicz wiatr** rolls off rumble below 150 Hz. **Redukuj szum** applies spectral noise reduction. Both process camera events. **Wyodrębnij głos** limits the bandwidth and gates quiet background sound on speech events only. It can soften quiet syllables and cannot separate overlapping speakers.
- With timed transcripts, tap a pause or repeat to listen from just before it. Suggestions mark gaps of at least one second between projected caption cards and adjacent cards with matching words, ignoring punctuation and case. A transcript gap can contain other sounds. Nothing is cut automatically.
- Choose an audio event. Extend it earlier for a J-cut or later for an L-cut in 30 fps frames. Available source and timeline handles bound both controls. Existing words stay in sync. Check any newly audible words against the preserved caption cues.
- Pick a looping ambience (−22 dB) or one-shot effect (−10 dB). Seek and press **Wstaw efekt w bieżącym miejscu** to set its start. Select a music track above the panel to duck it under the extended speech events. Without a selection, a scored vlog reuses its recorded track.
- Choose a final loudness target and press **Utwórz wersję do odsłuchu**. This creates a separate proxy render with the same picture cuts. Switch between it and the original at the same playhead position. Start from the original for another mix. Use **Dodaj muzykę** separately for beat alignment.

For CLI renders add this optional top-level field to a version 1 plan. Existing plans retain their original processing. Keep the referenced files with the private cache.

```json
{
  "sound": {
    "wind": true, "denoise": true, "isolate": true, "target_lufs": -16,
    "layers": [
      {"file":"sea.wav","ambient":true,"at_frame":0,"frames":120,"gain_db":-22},
      {"file":"bell.wav","at_frame":30,"frames":60,"gain_db":-10}
    ]
  }
}
```

- Specify up to 16 layers inside the timeline, with gains from −80 to +6 dB. Ambience loops to fill its range. Effects stop at file end or the range end. Set J/L cuts directly with `audio[].start_ms`, `at_frame` and `frames`. For example, extending a clip 15 frames earlier subtracts 500 ms from its source start, subtracts 15 from its timeline start and adds 15 to its duration.
- `GET /api/sound/SLUG` returns event handles, filenames, settings and suggested timeline ranges. Send the `sound` field above with `source`, optional `track` and optional `"handles":{"event":0,"lead":15,"tail":6}` to `POST /api/music`. Event indices start at zero. Use the same headers and job status as for music.
- Check `ffmpeg -filters` for `highpass`, `afftdn`, `lowpass`, `agate`, `loudnorm` and `alimiter`. Final normalization targets −24 to −12 LUFS in one pass with a −2 dBTP ceiling before AAC encoding. Very short or highly dynamic material can miss the target. Without a target the original limiter stays in use. If a filter or file is unavailable, the job fails without replacing the source. Disable the affected option or restore the dependency and retry.
- Run `cargo test --locked -p cinebase render::audio_tests` with FFmpeg and ffprobe installed for synthetic audio measurements and a rendered flash and tone sync check.

### Record and edit voice-over

Open a completed cut in **Projekty → Dźwięk, muzyka i animacja → Obróbka dźwięku → Narracja**. Use the same private cache and rendering dependencies as for dialogue. Keep the original cut and back up `CACHE/voice` with the project. Studio stores untrimmed takes there, outside the public preview bundle. Anyone allowed into this Studio can audition them. Keep access limited to trusted peers.

- On localhost, seek to the desired start and choose **Nagraj od tego miejsca**. Allow microphone access. Studio plays the picture muted while recording. Press **Zatrzymaj i zapisz** or let the film end. Pausing, seeking, changing format or buffering ends the take to keep the picture and voice together. Wait for **Próba zapisana** before leaving. Check sync in the mix.
- On a phone using the private HTTP address, after denying permission, or without MediaRecorder, use **Wczytaj nagranie** at the desired playhead. Choose a browser-decodable mono or stereo file such as PCM WAV, up to 64 MiB and ten minutes. The browser converts audio locally to 48 kHz mono and discards any incomplete final frame. The minimum length is one frame.
- Select a take, trim the beginning and duration in frames, then change the timeline start or tap **Przesuń do bieżącego miejsca**. One frame is 1/30 second. The initial duration fits the remaining picture. Adjust gain from −80 to +6 dB. **Odsłuchaj głos** plays the selection alone. **Nagraj ponownie** starts at its timeline offset and keeps earlier takes. Identical audio at the same starting frame reuses a take.
- **Utwórz wersję do odsłuchu** saves the edit in a separate mix. Music ducks under narration and camera speech. Reopen that mix to adjust the track or select **Bez narracji** and render another version. Recording stores the take immediately. Trim, gain and placement changes persist with the rendered version. Apply graphics last.

For automation, `GET /api/sound/SLUG` returns the original `source`, available `takes` and current `sound`. With the Studio write header, post a canonical 44-byte-header, 16-bit little-endian mono PCM WAV at 48 kHz with 1,600 samples per frame to `/api/voice/SOURCE?at_frame=0`. Use the returned `id` to audition `GET /api/voice/SOURCE/ID`. Send the current sound settings with this additional `voice` field to `POST /api/music`, using the reviewed cut slug as the request's top-level `source`. The same field works in a version 1 plan under `sound`.

```json
{"voice":{"source":"original-cut","take":"ID","start_frame":3,"at_frame":30,"frames":60,"gain_db":-2}}
```

Run `node --test apps/cli/tests/voice.test.cjs` with Node.js 20+ for simulated permission and import tests. Run `mise exec -- cargo test --locked -p cinebase voice` with FFmpeg for upload validation and sample alignment checks.

## Music in Studio

Put authorized local WAV, MP3, FLAC or M4A tracks directly in `CACHE/music`. Use the same private proxies, LUTs, indexed photos and `director.json` as the original render. Open **Projekty**, select an edit, choose the track and press **Dodaj muzykę**. The player switches between the original and the scored version at the same time position. A new mix is a separate preview bundle. No track download endpoint is exposed.

- Studio estimates a single beat grid from the first 90 seconds of energy changes (70–180 BPM). A weak pulse leaves timing unchanged. Tempo changes, half time and double time can mislead detection.
- At a cutaway's return to synchronized speech, move the boundary back by up to 12 frames to a beat. Keep at least one second of the cutaway. Leave titles, audio events, existing caption cues and total duration intact.
- Normalize the backing track toward −23 LUFS, loop shorter tracks, fade the end and lower the bed by about 11 dB during speech events. The ramp begins 180 ms before speech and recovers over 450 ms. Use a loopable track to avoid an audible seam.
- The mix uses local proxies and the configured caption font. Custom typography previews are separate. Retain the original track and `music.json` with the bundle. The downloadable shot plan alone does not include the music.
- `GET /api/music` lists track names. Use the usual Studio write headers to send `{"source":"example-cut","track":"Dawn.wav"}` to `POST /api/music`. The response contains a stable edit ID. Follow `GET /api/direction/runs` for busy and failure status. Find the new slug and its music metadata in `GET /api/cuts`. Open the private link `/#cut-SLUG` to compare. Choose the original source for another track.

### ElevenLabs in Studio

Open an edit before adding graphics. In **Dźwięk, muzyka i animacja → Obróbka dźwięku → ElevenLabs** choose instrumental music or an effect. Music starts at the edit's playback length. Adjust the time if needed. The dialogue example only fills the editable description. Leave out personal information. **Sprawdź wariant bez opłat** checks local availability. Review the exact text, duration and variant before clicking **Wyślij i zużyj kredyty**. Only this last step contacts ElevenLabs.

Choose a saved variant to listen locally. **Wybierz do miksu** selects the backing track or places the effect at the playhead. Use **Utwórz wersję do odsłuchu** to render a separate private version. The original stays available. A new numbered variant requires another confirmation and can incur another charge.

#### Server setup

1. Create a dedicated [restricted API key](https://elevenlabs.io/docs/api-reference/authentication) with only Music and Sound Effects generation access. Set a small credit quota at the provider. Check plan access, current prices and retention terms there. Cinebase does not query your account, predict prices or request zero retention.
2. Export just the key from a password manager to a regular owner-only file (0400 or 0600, one line with optional final LF, no links) in a private directory (0700) outside repositories, the Studio cache, exports, backups and inboxes. Use a trusted local filesystem. Keep the key out of command arguments, browser storage and source control. The server reads it from disk when needed.
3. Keep the usual Studio options and add the absolute **file path**. For example, `cinebase --db /private/catalog.sqlite studio --cache /private/cache --elevenlabs-key-file /private/keys/elevenlabs`. The user running Studio must own the cache and audio folders. Remove the flag to disable purchases. Local mixing and cached variants remain available. Install FFmpeg with MP3 decoding before generating.

Use a trusted single-user machine. Other local processes can call the API. Do not proxy or forward the port. The four generation and audition routes require a loopback connection with the exact `localhost:PORT` or `127.0.0.1:PORT` Host. Browsers must use the same origin. Tailscale peers cannot call these routes. The existing library and rendered mixes keep their usual Studio permissions.

#### Agent API

Send Studio POSTs with `X-Cinebase: 1` and `Content-Type: application/json`. Never supply the provider key in an API request. Use the same private cache for every retry.

- `GET /api/elevenlabs` returns `enabled`, `reason` (ready, missing_key, invalid_key, missing_ffmpeg or missing_cache), `remaining`, `daily_limit`, `variants` and `unavailable`. Ready means local configuration passed checks. The key is never verified online in this step. The list omits unsafe or corrupt WAV files and counts them in `unavailable`. Their attempts stay recorded so replay cannot spend credits again.
- `POST /api/elevenlabs/prepare` with `{"kind":"music","prompt":"Slow ripples under dialogue","duration_ms":18000,"variant":1}`. For edit length use `round(frames * 1000 / 30)` from `GET /api/sound/SLUG`. Use 3000–600000 ms and up to 4100 characters for [instrumental music](https://elevenlabs.io/docs/api-reference/music/compose/) or `"kind":"effect"` with 500–30000 ms and up to 450 characters for [sound effects](https://elevenlabs.io/docs/api-reference/text-to-sound-effects/convert). Use whole milliseconds, trimmed text and a variant from 1 through 99.
- If `state` is `confirmation_required`, show the exact specification and credit warning. Only after explicit user approval, `POST /api/elevenlabs/generate` with `{"spec":{"kind":"music","prompt":"Slow ripples under dialogue","duration_ms":18000,"variant":1},"id":"ID_FROM_PREPARE","confirm_cost":true}`. The server sends only the prompt, model and duration, plus the instrumental flag for music, over HTTPS to ElevenLabs. The models are `music_v2_5` and `eleven_text_to_sound_v3`. Variant numbers stay local.
- A `cached` result includes `file` and `id`. Audition with `GET /api/elevenlabs/audio/ID`. Use the filename as `track` in `POST /api/music`, or add the effect to `sound.layers` as described above. Include the current `sound` when revising a mix. A nonempty track replaces its bed in the new version. Omit the track to keep it.

Studio allows one in-flight request and 10 attempts per UTC day per cache. The provider can charge even if the connection or conversion fails. A `reserved` result means the attempt is recorded with no finished file. Refresh the local list and check provider usage before considering another variant. Never change variant automatically. A 400 indicates invalid input or confirmation, 403 a disallowed client, 429 a busy generator or daily limit, 503 unavailable local configuration and 502 an unverified provider or decoding result. No automatic retries occur.

Studio checks that FFmpeg runs before reserving an attempt. If it cannot start, status reports `missing_ffmpeg` and the variant and budget remain available. Cached audio stays accessible. The decoder limits replies to 20 MiB and trims excess audio to the requested duration in stereo 48 kHz PCM WAV. It rejects audio that falls short by more than 20% or one second, whichever is smaller.

Keep the private `CACHE/.elevenlabs` attempt ledger together with `CACHE/music` and `CACHE/sounds` when moving the cache. It contains request fingerprints, timing and variant metadata. Studio reserves an ID durably before sending. Replaying that specification in this cache cannot buy it again, including after a restart or loss of the audio file. A fresh cache or rollback of the ledger loses this protection. The standard metadata backup does not replace these files.

## Travel graphics

Open **Projekty**, select a finished edit, then **Dodaj animację**. Choose a film title or a named map, enter a heading and optional kicker, and choose a local typeface. The animation covers up to four seconds from the start. Use a short establishing shot there. **Bez grafiki** returns to the source. **Zmień animację** renders a fresh version from that source. Add music before graphics.

- Set up the Studio typeface list and director settings first. Titles work without any map files. The first font labels the map and kicker. The selected display font draws the title.
- For maps, store the [Natural Earth 1:10m land polygons](https://www.naturalearthdata.com/downloads/10m-physical-vectors/10m-land/) in `CACHE/atlas/land.geojson`. The [GeoJSON file](https://raw.githubusercontent.com/nvkelso/natural-earth-vector/master/geojson/ne_10m_land.geojson) used for testing had SHA-256 `1ac90796408bc6ad6911d69448485d3c4dbf2190370080368a09976e1c9f7416`. See the [public domain terms](https://www.naturalearthdata.com/about/terms-of-use/). Studio reads local polygons and never requests tiles.
- Put a JSON array in `CACHE/atlas/routes.json`. Use a unique name and 2–512 ordered points in **longitude, latitude** order. Include turns between endpoints. The regional projection uses the midpoint latitude, supports latitudes up to 85° north or south and excludes crossings of the antimeridian. The animation illustrates a route and does not infer a GPS track from photos.

```json
[
  {
    "name": "Coast",
    "origin": "Harbour",
    "destination": "Island",
    "points": [[12.4, 56.0], [12.51, 56.04], [12.61, 56.02]]
  }
]
```

- `GET /api/graphics` lists fonts and named routes without point data. Send `source` (cut slug), `font` (key), `title`, `kicker` and `route` (name or null) to `POST /api/graphics` with the Studio write headers. Use the same job status and cut links as for music.
- The result is a preview with a copy of the source audio. Captions are drawn from existing cue text and timings using director settings. The map and its labels are visible in the movie. Keep the source bundle, atlas and fonts for future edits. Download `graphics.json` for the reusable settings. The original shot plan does not contain baked graphics.

## Travel vlogs

Open **Utwórz → Vlog** in Studio or use `/#vlog`. Prepare local proxies, scene analysis, transcripts and the [director settings](#automatic-direction). Choose a source collection, a photo collection, a trip time zone, a duration limit and optional [music](#music-in-studio). Review the excerpts, change chapter names or exclude a recording or photo before pressing **Montuj vlog**. The next plan can substitute other eligible material.

- Each chapter uses a local calendar day. When there are too many days for the budget, the planner samples across the trip, including its first and last eligible days. It selects up to 14 days and six speech passages per day. At least two days and a minute of selected footage are required. The limit is a ceiling, not a target to fill with repeated material.
- The planner uses transcript punctuation, shot quality and retake hints, then sorts selected passages chronologically. It draws from the direction candidates, reuses available face tracks and avoids repeating cutaways. This is a deterministic rough cut. Review names, continuity and transcription errors before exporting.
- Up to one finished JPEG per selected day appears in its original framing. Ratings and exported revisions break ties. Select the Lightroom collection to use edited photographs. RAW files are excluded. With music the still gets a short interlude. Without music it covers the end of the last quote.
- Studio renders 16:9 and 9:16 previews plus a captioned portrait, SRT and editable timelines. The player opens long cuts in landscape. Use chapter buttons to jump between days. Renders of at least one minute with multiple titles also include chapter markers in the MP4. **Rozdziały i tekst** downloads the chapter summary with speech source IDs and time ranges. Keep it private.
- A render continues after the browser closes. Reopen **Projekty** for the result. A new edit keeps earlier versions available. [Travel graphics](#travel-graphics) can add an opening to a completed cut.

### Vlog API

Use Studio write headers and send a plan request to `POST /api/vlog`.

```json
{
  "scope": {"collection":"journey","photos":"journey-exports","offset":120},
  "title":"Eight days at sea",
  "seconds":300,
  "track":null,
  "prefer":[],
  "omit":[],
  "titles":{}
}
```

- Set `seconds` to 120–540 and `offset` to local minutes east of UTC. Omit music or use a filename from `GET /api/music`. Use asset IDs in `prefer` to prioritize eligible recordings and in `omit` to exclude material. Use the returned chapter `day` values as keys in `titles` to rename chapters. Day numbers count local calendar days since 1970-01-01.
- Resubmit the request with `render` set to the preview's `id`. A changed plan or busy renderer returns HTTP 409. HTTP 422 indicates insufficient eligible footage. Check `GET /api/direction/runs` for the running or failed ID. A completed ID opens at `/#cut-ID`. Use `GET /cut/ID/vlog.json` for the chapter summary or `GET /cut/ID/edit.json` for exact shot timings after beat alignment.
