"""Private binary pipe for Cinebase. All input and output is mono float32."""
import hashlib
import sys

import numpy as np
import sherpa_onnx as sherpa


def load(path, checksum):
    if sherpa.__version__ != "2.0.4" or np.__version__ != "2.2.6":
        raise RuntimeError("expected sherpa-onnx 2.0.4 and numpy 2.2.6")
    with open(path, "rb") as model:
        if hashlib.file_digest(model, "sha256").hexdigest() != checksum:
            raise RuntimeError("invalid DPDFNet2 HR checksum")
    config = sherpa.OfflineSpeechDenoiserModelConfig(
        dpdfnet=sherpa.OfflineSpeechDenoiserDpdfNetModelConfig(
            model=path, attenuation_limit_db=17
        ),
        num_threads=1,
        provider="cpu",
    )
    denoiser = sherpa.OfflineSpeechDenoiser(
        sherpa.OfflineSpeechDenoiserConfig(config)
    )
    if denoiser.sample_rate != 48000:
        raise RuntimeError("expected 48 kHz model")
    return denoiser


def enhance(denoiser, strength):
    # Bound native memory for long takes. Give each block context on both
    # sides and flush partial model frames, including one-frame edits.
    audio = np.memmap(sys.stdin.buffer, dtype="<f4", mode="r")
    block, tail = 48000 * 30, 24000
    for start in range(0, len(audio), block):
        # Warm up the model on the preceding four seconds after a restart.
        context = 48000 * 4 if start else tail
        end = min(start + block, len(audio))
        lo, hi = max(0, start - context), min(len(audio), end + tail)
        padded = np.pad(audio[lo:hi], (
            context - (start - lo), tail - (hi - end) + (start - end) % 960
        ))
        result = denoiser.run(padded, 48000)
        if result.sample_rate != 48000 or len(result.samples) != len(padded):
            raise RuntimeError("unexpected speech output length")
        wet = np.asarray(result.samples, dtype="<f4")[context:context + end - start]
        out = audio[start:end] * (1 - strength) + wet * strength
        if not np.isfinite(out).all():
            raise RuntimeError("invalid speech samples")
        sys.stdout.buffer.write(out.astype("<f4", copy=False).tobytes())


engine = load(sys.argv[1], sys.argv[2])
if len(sys.argv) == 4:
    enhance(engine, int(sys.argv[3]) / 100)
