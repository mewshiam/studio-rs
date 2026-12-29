# Hot Recording & Offline Whisper Guide

`studio-rs` integrates zero-dependency raw capture recording (`IMFSinkWriter` MP4 + 16 kHz WAV) with a local, fully offline `whisper.cpp` sidecar (`whisper-server.exe` `b5907`) supporting **CUDA acceleration with automatic CPU fallback**.

---

## Model Catalog & Selection

All 5 models are mirrored on the repository's [`whisper-models`](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models) release. If a mirrored asset is unavailable, the downloader automatically falls back to HuggingFace (`ggerganov/whisper.cpp`).

| Model ID | Filename | Size | VRAM (est.) | Recommended Use |
| --- | --- | ---: | ---: | --- |
| `large-v3-turbo-q5_0` | `ggml-large-v3-turbo-q5_0.bin` | ~547 MB | ~1.5 GB | **Default** — fast with strong multilingual quality |
| `large-v3-q5_0` | `ggml-large-v3-q5_0.bin` | ~1031 MB | ~2.5 GB | **Best Persian (`fa`) accuracy** |
| `large-v3-turbo` | `ggml-large-v3-turbo.bin` | ~1549 MB | ~3.0 GB | Full F16 turbo weights |
| `medium-q5_0` | `ggml-medium-q5_0.bin` | ~514 MB | ~1.5 GB | Balanced older/medium option |
| `small-q5_1` | `ggml-small-q5_1.bin` | ~181 MB | ~0.8 GB | Fast transcription on CPU-only systems |

---

## Windows Runtimes (CUDA & CPU)

Downloaded automatically via **Get CUDA** or **Get CPU** in the *Hot record & Whisper* card (mirror-first from `whisper-models`, automatic fallback to `ggml-org/whisper.cpp` `b5907`):

- **CUDA 12.4 runtime** (`whisper-runtime-cuda12-x64.zip`, ~690 MB) → extracted flat into `./whisper/cuda/`
  - Contains `whisper-server.exe`, `whisper-cli.exe`, `whisper.dll`, `ggml-cuda.dll`, CUDA 12.4 libraries (`cublas64_12.dll`, `cublasLt64_12.dll`, `cudart64_12.dll`, `nvrtc*.dll`), **and** all `ggml-cpu-*.dll` variants so `--no-gpu` CPU fallback works even without downloading the separate CPU zip.
- **CPU runtime** (`whisper-runtime-cpu-x64.zip`, ~4–6 MB) → extracted flat into `./whisper/cpu/`
  - Lightweight runtime with `whisper-server.exe`, `whisper-cli.exe`, and CPU SIMD backends (`x64`, `sse42`, `sandybridge`, `haswell`, `skylakex`, `icelake`, `alderlake`, etc.).

---

## Directory Layout

Paths are relative to `studio-node.exe`'s working directory (all ignored by `.gitignore`):

```text
studio-node.exe
config.json
recordings/
  rec_20261229_170412.mp4     # Raw System 1 H.264 + AAC (no overlays, no talkback)
  rec_20261229_170412.txt     # UTF-8 Whisper transcript
  rec_20261229_170412.wav     # 16 kHz mono WAV (auto-deleted after MP4 + TXT succeed)
whisper/
  cuda/
    whisper-server.exe
    ggml-cuda.dll
    ...
  cpu/
    whisper-server.exe
    ggml-cpu-*.dll
    ...
  models/
    ggml-large-v3-turbo-q5_0.bin
    ggml-large-v3-q5_0.bin
```

---

## Automatic CUDA → CPU Fallback

When **CUDA + CPU fallback** is checked (default `true`):
1. If `./whisper/cuda/whisper-server.exe` is installed, `studio-rs` launches it with GPU acceleration.
2. If startup fails, the process exits unexpectedly, or `POST /inference` returns an error (such as VRAM exhaustion or missing NVIDIA driver), the process is terminated and automatically restarted with `--no-gpu`.
3. The fallback prefers `./whisper/cpu/whisper-server.exe`, or reuses `./whisper/cuda/whisper-server.exe --no-gpu` if only the CUDA runtime is installed.
4. The card badge displays **`CUDA`**, **`CPU (fallback)`**, or **`CPU`**, and each transcript entry stores which backend processed it.

---

## Offline & Manual Model Setup

If System 2 has no internet access:
1. Download any `ggml-*.bin` model from [`whisper-models`](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models) (or HuggingFace) and either:
   - Click **Browse…** in `studio-node.exe` → *Hot record & Whisper* to pick the `.bin` file directly, **or**
   - Drop it into `./whisper/models/`.
2. Download `whisper-runtime-cuda12-x64.zip` or `whisper-runtime-cpu-x64.zip` and extract its `.exe` and `.dll` files flat into `./whisper/cuda/` or `./whisper/cpu/`.

---

## Windows Proxy & VPN Behavior

- **External downloads** (GitHub mirror / HuggingFace) use `ureq 3` with `native-tls` (Windows SChannel) and `win-system-proxy`, so Windows system proxy/VPN settings and corporate root certificates work automatically.
- **Local inference** (`http://127.0.0.1:<port>/inference`) explicitly sets `.proxy(None)` so system proxies never intercept localhost traffic.

---

## Re-running the Mirror Workflow

Maintainers can refresh or repopulate the `whisper-models` GitHub Release anytime via **Actions → Mirror Whisper Models & Runtimes → Run workflow** (`.github/workflows/mirror-whisper.yml`), with an optional `force` toggle to re-upload existing assets.
