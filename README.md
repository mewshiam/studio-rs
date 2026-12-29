<div align="center">

<img src="docs/assets/banner.svg" alt="studio-rs — Pure Native Rust Broadcast Node & Operator Desk" width="100%" />

<br />

[![Build & Release Windows](https://github.com/mewshiam/studio-rs/actions/workflows/build.yml/badge.svg)](https://github.com/mewshiam/studio-rs/actions/workflows/build.yml)
[![Latest Release](https://img.shields.io/github/v/release/mewshiam/studio-rs?color=3B82F6&label=release)](https://github.com/mewshiam/studio-rs/releases/latest)
[![Whisper Mirror](https://img.shields.io/badge/Whisper%20Models-GitHub%20Mirror-4CC38A)](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models)
[![Rust](https://img.shields.io/badge/Rust-stable%20MSVC-orange)](https://www.rust-lang.org/)
[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6)](https://github.com/mewshiam/studio-rs/releases/latest)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

<p>
  <strong>Pure Native Rust</strong> multi-system video capture, crisp GPU overlay compositor, clean fullscreen Display 2 projector,<br />
  one-way operator talkback, raw Hot Recording with local offline <strong>Whisper Large</strong>, and authenticated LAN control desk.
</p>

[Features](#-features) ·
[Topology](#-system-topology) ·
[Hot Record & Whisper](#-hot-recording--offline-whisper-large) ·
[Shortcuts](#-keyboard-shortcuts--global-hotkeys) ·
[Quick Start](#-quick-start) ·
[Docs](#-documentation) ·
[راهنمای فارسی](#-راهنمای-سریع-فارسی)

</div>

---

## ✨ Features

`studio-rs` ships as **two standalone native Windows executables** — zero Electron, zero Python, zero bundled `ffmpeg.exe`:

| Capability | `studio-node.exe` (System 2) | `operator-desk.exe` (System 3) |
| --- | :---: | :---: |
| **Low-latency Media Foundation capture** (`NV12` BT.709 GPU shader, `RGB32` fallback, `1080p60` test pattern) | ✅ | Remote select |
| **Crisp physical-pixel Studio monitor** (4-tap RGSS WGSL downscaling + `100%–500%` cursor-anchored zoom/pan) | ✅ | ✅ (preview zoom) |
| **Clean Display 2 Projector** (borderless, zero UI, hidden from taskbar/Alt+Tab, topmost, cursor clip, never zoomed) | ✅ | Remote toggle |
| **Overlay compositor** (Unicode / Persian RTL text, `Ctrl+V` paste images, files, live window capture) | ✅ | ✅ |
| **Overlay Lock** (amber border, padlock toggle, blocks drag/resize/edit/delete via UI, `Delete`, and LAN) | ✅ | ✅ |
| **One-way Operator Talkback** (System 2 mic → User 1 headphones, auto-ducking, Toggle & PTT, soft-clipping) | ✅ | Remote control |
| **Hot Recording (Raw System 1)** (pre-overlay video + capture-only audio → `.mp4` H.264/AAC + 16 kHz `.wav`) | ✅ | Remote trigger |
| **Local Offline Whisper Large** (CUDA + auto CPU `--no-gpu` fallback, 5 selectable models, repo mirror, `.txt` output) | ✅ | Full view & copy |
| **System-wide Win32 global hotkeys** (`F8` Talkback, `F9` Clean Feed, `F10` Hot Record — customizable) | ✅ | ✅ |
| **Authenticated LAN sync** (`TCP_NODELAY` + token auth + `720p Q85` preview stream) | Server | Client |

---

## 🧭 System Topology

```mermaid
flowchart LR
    S1["System 1\n(Game / User 1 PC)"] -- "HDMI Video + Audio" --> CC["GameLink U3\n(or any UVC Card)"]
    CC -- "Raw NV12 + Raw Audio" --> SN["System 2: studio-node.exe"]

    subgraph SN_BOX["System 2 — Capture, Mixer & GPU Compositor"]
        direction TB
        D1["Display 1: Studio Control UI\n(100–500% Zoom/Pan, Overlays, Lock)"]
        D2["Display 2: Clean Projector\n(User 1 Monitor — NEVER zoomed)"]
        REC["Hot Recorder (Raw Tap)\nIMFSinkWriter MP4 + 16k WAV"]
        WH["Local whisper-server.exe\n(CUDA -> Auto CPU Fallback)"]
        MIX["Lock-Free Audio Mixer\n(Capture + One-Way Talkback)"]
        REC --> WH
    end

    SN --> D1
    SN --> D2
    SN --> REC
    SN --> MIX

    MIC["System 2 Operator Mic"] -. "One-Way Only\n(Auto-Ducking / PTT)" .-> MIX
    MIX -- "Mixed Audio" --> HP["User 1 Headphones"]

    OD["System 3: operator-desk.exe\n(Remote Control & Live Window Share)"] <-- "LAN TCP :9420\n(Token + bincode)" --> SN
```

> **Strict isolation guarantees:**
> - **Zoom & Pan** applies **only** to the operator's Studio preview (Display 1) — Display 2 (User 1's monitor) always stays at native full-frame 1:1.
> - **Hot Recording** taps **raw System 1 video** (before overlays/zoom) and **raw System 1 audio** (never includes the operator talkback mic, works even when passthrough is off or muted).
> - **Talkback** is strictly one-way (`Operator Mic → User 1 Headphones`) with zero audio returned into the operator mic.

---

## 🎙 Hot Recording & Offline Whisper Large

Press **`F10`** (or click **`● Rec`** in the top bar) to start/stop recording the raw System 1 feed into `./recordings/`:

1. **Simultaneous outputs:**
   - `rec_YYYYMMDD_HHMMSS.mp4` — Hardware-accelerated Windows Media Foundation (`IMFSinkWriter`) H.264 `8 Mbps / 60 fps` + AAC `48 kHz` stereo (gracefully falls back to WAV-only if MF H.264 encoding is unavailable).
   - `rec_YYYYMMDD_HHMMSS.wav` — 16 kHz mono 16-bit PCM WAV fed directly to local Whisper (automatically cleaned up once `.mp4` and `.txt` both succeed).
   - `rec_YYYYMMDD_HHMMSS.txt` — UTF-8 transcription saved alongside the recording.
2. **Local offline transcription (`whisper-server.exe`):**
   - Keeps the selected model warm in VRAM/RAM for fast repeated transcriptions.
   - Runs **hidden** (`CREATE_NO_WINDOW`) on `127.0.0.1` with Windows system proxy bypassed for localhost.
   - **Automatic CUDA → CPU fallback:** If CUDA fails to launch or hits VRAM limits, `studio-rs` transparently restarts with `--no-gpu` CPU inference.
   - Appears in **both** `studio-node` and `operator-desk` with proper Persian RTL shaping plus 1-click **`Copy text`** and **`+ Text Overlay`** buttons.

### Mirrored Models & Windows Runtimes

All assets are mirrored inside this repository on the non-latest [`whisper-models`](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models) release (with automatic fallback to HuggingFace / `ggml-org/whisper.cpp` `b5907`):

| Asset | Purpose | Size | Notes |
| --- | --- | ---: | --- |
| `ggml-large-v3-turbo-q5_0.bin` | Whisper Model | ~547 MB | **Default** — best speed & accuracy balance |
| `ggml-large-v3-q5_0.bin` | Whisper Model | ~1031 MB | Best accuracy for Persian speech |
| `ggml-large-v3-turbo.bin` | Whisper Model | ~1549 MB | Full F16 turbo |
| `ggml-medium-q5_0.bin` | Whisper Model | ~514 MB | Balanced medium model |
| `ggml-small-q5_1.bin` | Whisper Model | ~181 MB | Ultra-fast on CPU-only machines |
| `whisper-runtime-cuda12-x64.zip` | Windows Runtime | ~690 MB | CUDA 12.4 + cuBLAS + bundled CPU fallback DLLs |
| `whisper-runtime-cpu-x64.zip` | Windows Runtime | ~4–6 MB | Lightweight CPU-only runtime |

See **[`docs/WHISPER.md`](docs/WHISPER.md)** for full details, folder layout, manual offline `.bin` loading, and proxy/VPN behavior.

---

## ⌨️ Keyboard Shortcuts & Global Hotkeys

### System-Wide Global Hotkeys (Win32 — works even while unfocused/minimized)

| Default Key | Action | Customizable |
| :---: | --- | :---: |
| **`F8`** | Operator Talkback (Toggle or Push-to-Talk hold) | Yes (in *Global hotkeys*) |
| **`F9`** | Clean Feed Bypass (instantly hides/restores all overlays) | Yes |
| **`F10`** | Hot Record Start / Stop + Auto-Transcribe | Yes |

### In-App Studio Shortcuts

| Shortcut / Gesture | Action |
| :---: | --- |
| **`Ctrl + V`** | Paste clipboard image as an overlay |
| **`B`** | Toggle Clean Feed Bypass |
| **`H`** | Show / Hide selected overlay |
| **`L`** | Lock / Unlock selected overlay |
| **`Del`** | Delete selected overlay (blocked while locked) |
| **`Mouse Wheel` / Pinch** | Cursor-anchored zoom (`100%`–`500%`) on Studio preview only |
| **`Middle / Right Drag`** | Pan zoomed Studio preview (or left-drag empty background) |
| **`0` / Double-click** | Reset Studio preview zoom to `100%` |

---

## 🚀 Quick Start

### 1. Download
Download `studio-rs-windows-x64.zip` from the **[Latest Release](https://github.com/mewshiam/studio-rs/releases/latest)** and extract it.

### 2. System 2 (`studio-node.exe`)
1. Run `studio-node.exe`. On first launch it generates `config.json` with a random token and port `9420`.
2. Pick your capture card under **Video input** (or **`Test Pattern (1080p60)`** to test without hardware).
3. Configure **Audio mixer** and optional **Talkback (Mic → User 1)**.
4. Select your extended display under **Display 2 projector** and click **Open clean projector**.
5. (Optional) Under **Hot record & Whisper**, download **CUDA** (or **CPU**) runtime and a model, then press **`F10`** or **`● Rec`**.

Optional CLI flags:
```powershell
.\studio-node.exe --port 9420 --token my-secret --auto-projector
```

### 3. System 3 (`operator-desk.exe`)
1. Run `operator-desk.exe`.
2. Enter `<System-2-IP>:9420` and the **Token** shown in `studio-node.exe`'s top bar, then click **Connect**.
3. Control overlays, live window sharing, talkback, Display 2 projector, Hot Recording, and view/copy Whisper transcripts remotely.

> **Firewall note:** Allow `studio-node.exe` on Private/LAN networks in Windows Defender Firewall for TCP port `9420`.

---

## 🛠 Building from Source

Requires Rust stable (`x86_64-pc-windows-msvc` recommended on Windows):

```powershell
cargo test --workspace
cargo build --workspace --release
```

Output binaries:
- `target/release/studio-node.exe`
- `target/release/operator-desk.exe`

---

## 📚 Documentation

| Document | Description |
| --- | --- |
| **[`docs/README.fa.md`](docs/README.fa.md)** | راهنمای کامل فارسی (نصب، تنظیم صدا، تاک‌بک، ضبط و ویسپر آفلاین، رفع خطا) |
| **[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)** | Crate map, GPU compositor pipeline, lock-free audio mixer, MF recorder, and LAN protocol |
| **[`docs/WHISPER.md`](docs/WHISPER.md)** | Whisper model catalog, repo mirror & fallback downloads, CUDA→CPU fallback, offline setup |
| **[`CHANGELOG.md`](CHANGELOG.md)** | Version history from `v0.1.0` to `v0.4.0` |

---

## 🇮🇷 راهنمای سریع فارسی

- **`studio-node.exe` (سیستم ۲):** دریافت تصویر و صدای کم‌تاخیر از کارت کپچر (`GameLink U3` یا مشابه)، رندر اورلی‌ها روی GPU (`wgpu`)، پنل کنترل با زوم `100%–500%` روی **Display 1**، خروجی کاملاً تمیز (Clean Feed) بدون زوم روی **Display 2**، ضبط خام **Hot Recording** (`F10`) و تبدیل خودکار صدا به متن با **Whisper Large** آفلاین (CUDA + فال‌بک CPU).
- **`operator-desk.exe` (سیستم ۳):** برنامه کنترل ریموت روی شبکه محلی (LAN) با پیش‌نمایش زنده، قفل لایه‌ها (`L`)، پیست فوری تصویر (`Ctrl+V`)، متن فارسی راست‌به‌چپ (RTL)، اشتراک‌گذاری پنجره، کنترل تاک‌بک یک‌طرفه (`F8`) و مشاهده/کپی خروجی متنی ویسپر.
- دانلود مدل‌های ویسپر از میرور داخل همین ریپو ([`whisper-models`](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models)) انجام می‌شود تا با اینترنت ایران راحت‌تر دانلود شوند.
- **مستندات کامل فارسی را اینجا بخوانید:** [`docs/README.fa.md`](docs/README.fa.md)

---

## License

Licensed under the [MIT License](LICENSE).
