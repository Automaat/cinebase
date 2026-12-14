# Local visual search

Build the optional CPU backend with Rust and mise. The build downloads ONNX Runtime. Keep weights outside the repository. Review the [pinned model files](https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/tree/dedd1e35000301332db9d8d769b3c0f9d5af72ad) before use.

```sh
mise exec -- cargo build --locked --release --features vision
mkdir -p "$HOME/.cinebase/model"
(
  set -e
  cd "$HOME/.cinebase/model"
  base=https://huggingface.co/onnx-community/siglip2-base-patch16-224-ONNX/resolve/dedd1e35000301332db9d8d769b3c0f9d5af72ad
  curl -fL "$base/onnx/vision_model_quantized.onnx" -o vision.onnx
  curl -fL "$base/onnx/text_model_quantized.onnx" -o text.onnx
  curl -fL "$base/tokenizer.json" -o tokenizer.json
  shasum -a 256 -c <<'HASHES'
5f2b401c1a4fc095702a5d45348e17ad46c4f87064085365b43c6e8eaa5c0070  vision.onnx
3a0603d3a00c05a80a6ded4743c16aaac7b1e62cdcc7e362e7ce418659b96400  text.onnx
cb9140fae3ac5122c972d37adf83e1248471a38147ad76f8215c8872c6fd8322  tokenizer.json
HASHES
)
target/release/cinebase analyze /path/to/card 4 11 --model "$HOME/.cinebase/model"
target/release/cinebase moments "ptak na skałach" --model "$HOME/.cinebase/model"
target/release/cinebase mcp --model "$HOME/.cinebase/model"
```

Use the same model for analysis and retrieval. The text encoder accepts up to 64 tokens including special tokens. The pinned encoder uses normalized RGB and pooled output. The CLI loads a model per command, so batch multiple IDs and keep MCP warm for interactive use.

## Ranking

A match adds one point per lexical field containing all query words, plus cosine similarity for compatible vectors. Results expose the contributing signals. Repeated embeddings with identical labels, speech and signals collapse to one result before pagination. Different speech remains searchable. Approximate mode compares vector signs. Both modes scan the selected collection. Neither is an approximate nearest neighbor index.

## Pilot measurements

A local Apple silicon CPU run used 4 stills and 19 video windows from 8 clips, including proxy-only inputs. Probing and indexing 12 captures took 13.54 s across three cold analysis invocations, or 1.70 indexed items per second including startup. Ten Polish visual queries had manually marked relevant moments. No transcripts were supplied. A separate writer repeatedly imported 2,500 synthetic paths into a snapshot during the measurement.

| Warm MCP mode | Mean recall at five | p95 per request |
| --- | ---: | ---: |
| Exact cosine | 70.0% | 39.1 ms |
| Sign agreement | 63.3% | 45.3 ms |

A second run expanded the index to 1,506 items across 316 captures. Local verification, probing and indexing took 180 s (8.37 items/s), excluding network transfer. During inventory import, exact search had a p95 of 34.6 ms and sign agreement had a p95 of 33.9 ms. With only the original relevance judgments, recall at five fell to 40% and 25% respectively. Additional relevant scenes in the larger set were unmarked. This measures retrieval of specific previously selected spans, not the relevance of every result.

These numbers describe an exploratory sample. The exact scorer remains the default. Measure a representative library before making latency or accuracy commitments.

## Repeat the measurement

Create a private JSON object mapping Polish queries to arrays of relevant moment IDs, for example `{"ptak na skałach":[2],"łódź":[4,5]}`. Inspect the cached previews to mark relevance before running retrieval. The Rust example snapshots the catalog in a disposable directory and runs five rounds per mode with a concurrent writer. Recall is the share of marked IDs in the first five results, averaged across queries. The measured interval includes embedding, retrieval, stdio and JSON processing after one warm-up.

```sh
mise exec -- cargo run --release --locked --example measure -- \
  target/release/cinebase /local/catalog.sqlite "$HOME/.cinebase/model" /local/marks.json
```
