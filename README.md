# studio-rs

Pure Native Rust multi-system video capture, GPU overlay compositor, clean fullscreen Display 2 projector, and LAN remote operator desk for Windows.

Built specifically for low-latency **GameLink U3** (and any UVC capture card) workflows with **two standalone native executables**:

- **`studio-node.exe`** (System 2 — Capture & Compositor Node)
  - Low-latency Windows Media Foundation video capture (`NV12` GPU shader conversion, with `RGB32` fallback and built-in `1080p60` test pattern)
  - Low-latency WASAPI audio capture & passthrough (`cpal` + lock-free `ringbuf` with live VU meter)
  - GPU compositor (`wgpu`) supporting text overlays (`cosmic-text`, full Unicode + Persian/Arabic RTL), images (`Ctrl+V` clipboard paste or file picker), and live window capture overlays (`PrintWindow` with `PW_RENDERFULLCONTENT`)
  - **Display 1**: Local `egui` control UI with interactive drag/resize preview canvas
  - **Display 2**: Clean borderless fullscreen projector (zero UI chrome, hidden from taskbar/Alt+Tab, optional Always-on-Top and cursor confinement to primary display, `Mailbox`/`Immediate` low-latency present mode)
  - Clean Feed Bypass button to instantly toggle all overlays off
  - Built-in authenticated LAN server (TCP + `TCP_NODELAY`) broadcasting live JPEG preview frames and synchronized state snapshots

- **`operator-desk.exe`** (System 3 — Remote Operator Control Desk)
  - Lightweight Pure Native Rust desktop app (`eframe`/`egui`)
  - Connects to `studio-node.exe` over LAN with token authentication and auto-reconnect
  - Live preview canvas with drag-to-move and corner-handle resize for overlays
  - Global `Ctrl+V` clipboard image paste directly onto System 2's output
  - Unicode / Persian RTL text overlay editor
  - Live Window Share: stream any open window from System 3 (or capture any window on System 2) as a live overlay
  - Full remote control over video input, audio mixer/passthrough, Display 2 projector, and Clean Feed Bypass

## Topology

```text
[System 1] --(HDMI/Audio)--> [GameLink U3 USB 3.0] --> [System 2: studio-node.exe]
                                                            |-- Display 1: Control UI
                                                            |-- Display 2: Clean Projector --> [Monitor 1]
                                                            ^
                                                            | LAN (TCP Port 9420 + Token)
                                                            v
                                                       [System 3: operator-desk.exe]
```

## Quick Start

### 1. System 2 (Capture Node)
Run `studio-node.exe` (or download from GitHub Releases):
- On first launch, a `config.json` file is generated with a random auth token and port `9420`.
- The top bar displays your **LAN IP**, **Port**, and **Token** (needed by `operator-desk.exe`).
- Select your **GameLink U3** (or use **Test Pattern (1080p60)** to test without hardware).
- In **Display 2 Clean Projector**, pick your extended monitor and click **Open Clean Projector (Display 2)**.

Optional CLI flags:
```powershell
.\studio-node.exe --port 9420 --token my-secret --auto-projector
```

### 2. System 3 (Remote Operator)
Run `operator-desk.exe`:
- Enter `<System-2-IP>:9420` and the **Token** shown on `studio-node.exe`.
- Click **Connect**.
- Use **+ Text**, **+ Paste Image** (`Ctrl+V`), **+ Image File**, **Share Window (This PC)**, or **Capture Window (System 2)**.

> **Firewall note:** Allow `studio-node.exe` on Private/LAN networks in Windows Defender Firewall on TCP port `9420`.

## Building from Source

Requires Rust stable (MSVC or GNU toolchain on Windows):

```powershell
cargo test --workspace
cargo build --workspace --release
```

Output binaries:
- `target/release/studio-node.exe`
- `target/release/operator-desk.exe`

---

## راهنمای سریع (فارسی)

- **`studio-node.exe` (سیستم ۲):** برنامه اصلی دریافت تصویر و صدا از **GameLink U3**، رندر اورلی‌ها روی GPU (`wgpu`)، نمایش پنل کنترل روی **Display 1** و نمایش خروجی تمام‌صفحه کاملاً خالی (Clean Feed) روی **Display 2**.
- **`operator-desk.exe` (سیستم ۳):** برنامه دسکتاپ Pure Rust برای کنترل ریموت سیستم ۲ روی شبکه محلی (LAN) با پیش‌نمایش زنده، جابه‌جایی و تغییر اندازه اورلی‌ها، پیست فوری تصویر (`Ctrl+V`)، متن فارسی/انگلیسی و اشتراک‌گذاری زنده پنجره.
- در اولین اجرا، `studio-node.exe` یک **IP، پورت (`9420`) و Token** در نوار بالا نمایش می‌دهد که برای اتصال از سیستم ۳ استفاده می‌شود.
- برای تست بدون نیاز به کپچر کارت، گزینه **Test Pattern (1080p60)** به صورت داخلی وجود دارد.
