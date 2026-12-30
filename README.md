<div align="center">

<img src="docs/assets/banner.svg" alt="studio-rs — Native Blood + C23 Broadcast Node & Operator Desk" width="100%" />

<br />

[![Build & Release Windows](https://github.com/mewshiam/studio-rs/actions/workflows/build.yml/badge.svg?branch=blood)](https://github.com/mewshiam/studio-rs/actions/workflows/build.yml)
[![Prerelease](https://img.shields.io/badge/prerelease-v0.6.0--blood.1-purple)](https://github.com/mewshiam/studio-rs/releases/tag/v0.6.0-blood.1)
[![Whisper Mirror](https://img.shields.io/badge/Whisper%20Models-GitHub%20Mirror-4CC38A)](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models)
[![Blood](https://img.shields.io/badge/Blood-v0.0.28%20%2B%20C23-crimson)](https://github.com/anomalyco/blood)
[![Platform](https://img.shields.io/badge/Platform-Windows%20x64-0078D6)](https://github.com/mewshiam/studio-rs/releases/tag/v0.6.0-blood.1)
[![License: MIT](https://img.shields.io/badge/License-MIT-yellow.svg)](LICENSE)

<p>
  <strong>Native Blood (<code>v0.0.28</code>) + C23 Win32/COM</strong> multi-system video capture, crisp D3D11 overlay compositor, clean fullscreen Display 2 projector,<br />
  one-way operator talkback, raw Hot Recording with local offline <strong>Whisper Large</strong>, and authenticated LAN control desk.<br />
  <em>(The stable Rust <code>v0.5.0</code> release remains untouched on branch <code>main</code>.)</em>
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
| **Color-accurate physical-pixel Studio monitor** (sRGB-view gamma fix + BT.709 chroma scale + 4-tap RGSS + `100%–500%` zoom) | ✅ | ✅ (preview zoom) |
| **Clean Display 2 Projector** (borderless, zero UI, topmost, **system-wide Cursor Shield**, never zoomed) | ✅ | Remote toggle |
| **Overlay compositor** (Unicode / Persian RTL text, `Ctrl+V` paste images, files, live window capture) | ✅ | ✅ |
| **Overlay Lock** (amber border, padlock toggle, blocks drag/resize/edit/delete via UI, `Delete`, and LAN) | ✅ | ✅ |
| **Per-section Audio Routing** (System 1 capture, User 1 direct headphones, independent Studio Monitor, Talkback output, Record input) | ✅ | Remote control |
| **One-way Operator Talkback** (System 2 mic → User 1 headphones or dedicated output, auto-ducking, Toggle & PTT, soft-clipping) | ✅ | Remote control |
| **Dual Recording Modes** (**Full background** composited + all audio `● Full`, & **Hot** raw System 1 `● Hot` / `F10` — simultaneous!) | ✅ | Remote trigger |
| **Clean capture-card screenshots (`Shot`)** (raw pre-overlay frame → clipboard + PNG folder + history & thumbnail) | ✅ | Remote trigger & copy |
| **Settings & in-app self-updater** (custom `recordings` / `screenshots` / `whisper` paths + GitHub Releases updater & changelog) | ✅ | ✅ |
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
        D1["Display 1: Studio Control UI\n(sRGB Accurate, 100–500% Zoom/Pan)"]
        D2["Display 2: Clean Projector\n(Cursor Shield, NEVER zoomed)"]
        HOT["Hot Recorder (Raw Tap)\nIMFSinkWriter MP4 + 16k WAV"]
        FULL["Full Background Recorder\n30fps Composited + All Audio"]
        WH["Local whisper-server.exe\n(CUDA -> Auto CPU Fallback)"]
        MIX["Lock-Free Audio Mixer\n(Dual Outputs + One-Way Talkback)"]
        HOT --> WH
    end

    SN --> D1
    SN --> D2
    SN --> HOT
    SN --> FULL
    SN --> MIX

    MIC["System 2 Operator Mic"] -. "One-Way Only\n(Auto-Ducking / PTT)" .-> MIX
    MIX -- "Direct + Talkback" --> HP["User 1 Headphones"]
    MIX -- "Capture Only (No Talkback)" --> MON["System 2 Studio Monitor"]

    OD["System 3: operator-desk.exe\n(Remote Control & Live Window Share)"] <-- "LAN TCP :9420\n(Token + bincode)" --> SN
```

> **Strict isolation guarantees:**
> - **Zoom & Pan** applies **only** to the operator's Studio preview (Display 1) — Display 2 (User 1's monitor) always stays at native full-frame 1:1.
> - **Cursor Shield (`Hide S2 cursor on Display 2`)** uses a system-wide `WH_MOUSE_LL` hook (plus 16 ms UIPI fallback) so System 2's mouse never appears on Display 2 even when switching apps.
> - **Independent Audio Routing:** User 1 headphones (direct + optional talkback), System 2 Studio Monitor (System 1 capture **only**, duplicate-output deduplicated), Talkback playback output, and Hot Record audio input each have their own device selector and live controls.
> - **Dual Recording Modes:**
>   - **Hot Recording (`● Hot` / `F10`)** taps **raw System 1 video** (before overlays/zoom) and **capture-only audio** (never includes the operator talkback mic, works even when passthrough is off or muted) into `./recordings/rec_*.mp4` + `.txt`.
>   - **Full Background Recording (`● Full`)** records the **full composited scene** (video + overlays + System 1 audio + live talkback mic) at 30 fps into `./recordings/full_*.mp4` with optional **Auto-start on launch**. Both modes run independently and simultaneously.
> - **Talkback** is strictly one-way (`Operator Mic → User 1 Headphones / Selected Output`) with zero audio returned into the operator mic.

---

## 🎙 Recording & Offline Whisper Large

`studio-rs` provides **two independent recording modes** that can run simultaneously:

- **`● Full` (Full background record — amber pill):** Records the composited program output (video + overlays + System 1 audio + live Talkback mic with soft-clipped ducking) into `./recordings/full_YYYYMMDD_HHMMSS.mp4` (`30 fps / 8 Mbps H.264 + AAC 48 kHz`). Supports **Auto-start on launch**.
- **`● Hot` / `F10` (Hot record raw — red pill):** Records raw System 1 feed (pre-overlays, pre-zoom, capture-only audio without Talkback) into `./recordings/rec_YYYYMMDD_HHMMSS.mp4` + 16 kHz `.wav` and auto-transcribes offline via Whisper:

1. **Simultaneous Hot Record outputs:**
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
Download `studio-rs-blood-windows-x64.zip` from the **[`v0.6.0-blood.1` prerelease](https://github.com/mewshiam/studio-rs/releases/tag/v0.6.0-blood.1)** and extract it (or grab `studio-rs-windows-x64.zip` from the stable Rust [`v0.5.0` release](https://github.com/mewshiam/studio-rs/releases/latest)).

### 2. System 2 (`studio-node.exe`)
1. Run `studio-node.exe`. On first launch it generates `config.json` with a random token and port `9420`.
2. Pick your capture card under **Video input** (or **`Test Pattern (1080p60)`** to test without hardware).
3. Configure **Audio mixer** (System 1 input, User 1 direct headphones, and optional independent System 2 Studio Monitor) and **Talkback (Mic → User 1)** playback output.
4. Select your extended display under **Display 2 projector**, optionally enable **Hide S2 cursor on Display 2**, and click **Open clean projector**.
5. (Optional) Under **Recording & Whisper**, start **Full background record** (`● Full`, or enable **Auto-start on launch**), or download **CUDA** / **CPU** runtime + model and press **`F10`** / **`● Hot`**.
6. (Optional) Click **`Shot`** for a clean pre-overlay screenshot (saved to `screenshots/` and copied to clipboard), or open **`Settings`** to customize `recordings/`, `screenshots/`, and `whisper/` folders and check for in-app updates (with changelog & 1-click restart).

Optional CLI flags:
```powershell
.\studio-node.exe --port 9420 --token my-secret --auto-projector
```

### 3. System 3 (`operator-desk.exe`)
1. Run `operator-desk.exe`.
2. Enter `<System-2-IP>:9420` and the **Token** shown in `studio-node.exe`'s top bar, then click **Connect**.
3. Control overlays, live window sharing, per-section audio routing, talkback, Display 2 projector & cursor shield, both recording modes, clean screenshots, remote storage paths & updates, and view/copy Whisper transcripts remotely.

> **Firewall note:** Allow `studio-node.exe` on Private/LAN networks in Windows Defender Firewall for TCP port `9420`.

---

## 🛠 Building from Source

Requires [Blood](https://github.com/anomalyco/blood) `v0.0.28`, Clang (`18+`), and MSVC / Windows SDK on Windows (Linux/macOS builds compile against `pkgs/studio_win/csrc/studio_win_stub.c` for tests):

```powershell
blood check
blood test
blood build studio_node.main -o dist/studio-node.exe
blood build operator_desk.main -o dist/operator-desk.exe
```

Output binaries:
- `dist/studio-node.exe`
- `dist/operator-desk.exe`

Architecture on branch `blood`: 7 Blood packages (`studio_protocol`, `studio_core`, `studio_net`, `studio_win`, `studio_ui`, `studio_node`, `operator_desk`) backed by pure-C23 Win32/COM shims in `pkgs/studio_win/csrc/` (Media Foundation capture & `IMFSinkWriter`, WASAPI mixer/talkback, D3D11 compositor + GDI/Uniscribe RTL text rasterizer, `WH_MOUSE_LL` Cursor Shield, `PrintWindow` capture, and WinHTTP updater/Whisper client).

---

## 📚 Documentation

| Document | Description |
| --- | --- |
| **[`docs/README.fa.md`](docs/README.fa.md)** | راهنمای کامل فارسی (نصب، روتینگ صدا، تاک‌بک، دو حالت ضبط و ویسپر آفلاین، محافظ موس) |
| **[`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md)** | Rust `v0.5.0` architecture reference (`main` branch) |
| **[`docs/WHISPER.md`](docs/WHISPER.md)** | Whisper model catalog, repo mirror & fallback downloads, CUDA→CPU fallback, offline setup |
| **[`CHANGELOG.md`](CHANGELOG.md)** | Version history from `v0.1.0` to `v0.6.0-blood.1` |

---

## 🇮🇷 راهنمای سریع فارسی

- **`studio-node.exe` (سیستم ۲):** بازنویسی‌شده با **Blood `v0.0.28` + C23 Win32/COM** — دریافت تصویر و صدای کم‌تاخیر از کارت کپچر (`GameLink U3` یا مشابه)، رندر اورلی‌ها روی GPU (`D3D11` + `GDI/Uniscribe RTL`)، پنل کنترل با زوم `100%–500%` روی **Display 1**، خروجی کاملاً تمیز (Clean Feed) بدون زوم روی **Display 2**، ضبط خام **Hot Recording** (`F10`) و تبدیل خودکار صدا به متن با **Whisper Large** آفلاین (CUDA + فال‌بک CPU).
- **`operator-desk.exe` (سیستم ۳):** برنامه کنترل ریموت روی شبکه محلی (LAN) با پیش‌نمایش زنده، قفل لایه‌ها (`L`)، پیست فوری تصویر (`Ctrl+V`)، متن فارسی راست‌به‌چپ (RTL)، اشتراک‌گذاری پنجره، کنترل تاک‌بک یک‌طرفه (`F8`) و مشاهده/کپی خروجی متنی ویسپر.
- دانلود مدل‌های ویسپر از میرور داخل همین ریپو ([`whisper-models`](https://github.com/mewshiam/studio-rs/releases/tag/whisper-models)) انجام می‌شود تا با اینترنت ایران راحت‌تر دانلود شوند.
- **مستندات کامل فارسی را اینجا بخوانید:** [`docs/README.fa.md`](docs/README.fa.md)

---

## License

Licensed under the [MIT License](LICENSE).
