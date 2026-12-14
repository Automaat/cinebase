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

Choose a saved board or supply one query per shot. Board order follows insertion order. Queries choose distinct captures from the top 50 matches, with a small preference for thumbnail quality. Add `--model /private/model` for visual queries. Keep projects and music outside the repository.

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
- Output must be a new directory. Studio lists completed bundles under `CACHE/edits/SLUG` with ASCII letters, digits, hyphens or underscores. The **Montaże** dialog plays both MP4s and offers the plan. Other bundle files stay local. Keep external inputs such as fonts and music to reproduce a render.

## Timeline handoff

Preserve the entire output folder. Each OTIO file links to individual rendered shots by relative path and one stereo `mix.wav`. Reorder or trim these shots in an editor. Their crop, text, motion and look are baked in. For new source handles or separate sound changes, edit the plan and render another revision.

Validate a Resolve import in an isolated 30 fps project at the chosen dimensions. Check media links, first and last frame, clip count, grades and sync against the matching MP4. Relink to the orientation subdirectory and the mix if needed. OTIO parsing alone does not confirm Resolve compatibility.
