# Architecture Overview

`studio-rs` is a pure native Rust Cargo workspace targeting Windows x64 (`x86_64-pc-windows-msvc`). It splits responsibilities cleanly across 7 crates so shared protocol, UI, and pure-Rust tests compile and run anywhere while Win32 capture/encoding stays isolated in `capture-win` and `studio-node`.

## Workspace Crate Map

| Crate | Type | Responsibility |
| --- | --- | --- |
| `crates/protocol` | Library | Wire types (`ClientMessage`, `ServerMessage`, `NodeStateSnapshot`, `HotRecordState`, `OverlaySpec`, `OverlayTransform`, `HotkeyBinding`), `bincode` framing over TCP (`MAX_FRAME_SIZE = 32 MB`), and default hotkey/VK mappings. |
| `crates/capture-win` | Library | Windows Media Foundation video capture (`video.rs`), WASAPI audio capture/mixer/one-way talkback (`audio.rs`), Win32 global hotkeys (`hotkey.rs`), `PrintWindow` live window capture (`window_capture.rs`), raw Hot Recording via `IMFSinkWriter` + 16 kHz WAV (`recorder.rs`), and persistent `whisper-server.exe` manager (`whisper.rs`). |
| `crates/compositor` | Library | `wgpu` GPU compositor with BT.709 limited-range `NV12` → RGB WGSL shader, RGBA overlay shader, 4-tap RGSS downscale supersampling, `cosmic-text` RTL-aware rasterizer, `LocalMonitorTarget` (Display 1), and double-buffered `PreviewReadback` staging buffers (LAN preview). |
| `crates/net-transport` | Library | Async `tokio` TCP server (`server.rs`) and reconnecting operator client (`client.rs`) with `TCP_NODELAY`, token authentication, ping/RTT tracking, state broadcast, and latest-frame preview delivery. |
| `crates/studio-ui` | Library | Shared dark graphite `egui` design system (`theme.rs`), calibrated monitor canvas with `MonitorViewState` zoom/pan and lock enforcement (`canvas.rs`), Persian contextual shaping + `unicode-bidi` reorderer (`rtl.rs`), and shared widgets (`widgets.rs`: tally pills, VU meter, layer rows with vector padlock, inspector, talkback, hotkey recorder, Hot Record & Whisper card). |
| `crates/studio-node` | Binary | System 2 host app combining `winit` dual-window management (Display 1 control UI + Display 2 clean borderless projector), `VideoCaptureHandle`, `AudioEngine`, `HotRecorder`, `WhisperManager`, `Compositor`, and `ServerHandle`. |
| `crates/operator-desk` | Binary | System 3 lightweight `eframe`/`egui` remote desk connecting via `OperatorClient`, supporting drag/resize/lock overlays, clipboard paste, remote window JPEG streaming, talkback, Display 2 control, Hot Recording triggers, and Whisper transcript viewing. |

---

## GPU Rendering & Display Isolation

```text
VideoFrame (NV12 or RGBA8)
  └─> Compositor::upload_video_frame()
        ├─> Target 1: LocalMonitorTarget (Display 1 physical pixels, view_uv = monitor_view.uv_rect())
        │     └─> egui displays 1:1 with wgpu::FilterMode::Nearest
        ├─> Target 2: projector_win surface (Display 2 User 1 monitor, view_uv = [0, 0, 1, 1], projector_only_filter = true)
        └─> Target 3: PreviewReadback 1280×720 (only when operators > 0, view_uv = [0, 0, 1, 1]) -> background JPEG Q85 thread
```

- **Why sharpness is preserved:**
  - `draw_program_monitor` snaps the monitor quad to exact physical pixels (`pixels_per_point`).
  - `video_nv12.wgsl` and `quad_rgba.wgsl` apply a 4-tap rotated-grid supersample (`RGSS`) when downscaling (`source > projected_dest * 1.05`).
  - When the operator zooms in on Display 1 (`view_uv` shrinks), `proj_video` and `proj_ov` expand, automatically disabling downscale supersampling and rendering native source pixels.
- **Why Display 2 is never affected:**
  - `projector_win` always receives `view_uv = [0.0, 0.0, 1.0, 1.0]` and `include_overlays = !clean_feed_bypass`.

---

## Audio Engine & Raw Recording Tap Isolation

`AudioEngine` opens up to three streams via `cpal`:

1. **`main capture` input stream** (capture card audio):
   - Always opened whenever `active_input` is selected — even if `passthrough == false` or `muted == true`.
   - Enqueues into `main_rb` (resampled to `out_rate`) **only** when `passthrough && output_active`.
   - Taps raw audio into `recorder_tx` (`try_lock` / `try_send`, zero blocking on WASAPI callback) when `recorder_active == true`.
2. **`talkback mic` input stream** (operator microphone on System 2):
   - Always metered for live VU display.
   - Enqueues into `tb_rb` when `output_active`.
   - Passed `recorder_sink = None` — operator voice **never** enters Hot Recordings.
3. **Single shared output stream** (User 1 headphones):
   - Drains both ring buffers every callback to prevent stale latency buildup.
   - Applies click-free ~5 ms gate ramps (`main_gate_env`, `tb_gate_env`), ~15 ms attack / ~150 ms release auto-ducking (`duck_env`), and smooth `tanh`-knee `soft_clip`.

---

## Hot Recording Pipeline (`capture-win/src/recorder.rs`)

- Calling `HotRecorder::start` creates `./recordings/rec_YYYYMMDD_HHMMSS.{mp4,wav}`, spawns a dedicated `hot-recorder` worker thread, and attaches bounded non-blocking `SyncSender` channels to `VideoCaptureHandle` and `AudioEngine`.
- Video frames enter as raw `NV12` (or `RGBA8` converted via BT.709 `rgba8_to_nv12` for the test pattern), rounded down to even dimensions.
- On Windows, `MfMp4Writer` lazily initializes Windows Media Foundation `IMFSinkWriter` (`MF_READWRITE_ENABLE_HARDWARE_TRANSFORMS = 1`):
  - Video: `NV12` → `H.264` (`8 Mbps`, `60 fps`, progressive, PAR `1:1`) with monotonic 100 ns timestamps.
  - Audio: `PCM` (`48 kHz`, stereo, 16-bit) → `AAC` (`24 KB/s` = `192 kbps`).
- Simultaneously, `WavWriter` resamples incoming capture chunks to `16 kHz` mono 16-bit PCM WAV for Whisper, patching the 44-byte RIFF/WAVE header on `finalize()`.
- Stopping via `stop_async()` detaches capture sinks immediately and finalizes files off the render thread so Display 2 never stalls. `Drop` joins synchronously so app shutdown never leaves a corrupt MP4.
- If `IMFSinkWriter` initialization fails (e.g., Windows `N` editions without Media Feature Pack), the session gracefully records WAV-only and reports the reason.

---

## Whisper Sidecar Lifecycle (`capture-win/src/whisper.rs`)

- Two dedicated background threads:
  - `whisper-download`: downloads models/runtimes using `ureq 3` with explicit `TlsProvider::NativeTls` + `RootCerts::PlatformVerifier` + `win-system-proxy` and a 4 GiB body limit, streaming into `.part` files before atomic rename and flattening `.exe` / `.dll` files from zip archives.
  - `whisper-worker`: owns a persistent hidden `whisper-server.exe` child (`CREATE_NO_WINDOW`) bound to an ephemeral `127.0.0.1:<port>`.
- Local HTTP inference uses a separate `ureq::Agent` with `.proxy(None)` and `.http_status_as_error(false)` so VPN/system proxies never intercept localhost traffic.
- If CUDA fails to spawn, exits early, times out, or fails inference (e.g., OOM / missing driver), the worker kills the process and automatically retries with `--no-gpu` (preferring `./whisper/cpu/whisper-server.exe`, or falling back to the CPU DLLs bundled inside `./whisper/cuda/`).
- Transcripts are written as UTF-8 `.txt` files next to `.mp4`, broadcast in `NodeStateSnapshot.hot_record`, and kept in a rolling 10-entry history.

---

## LAN Protocol & Config Persistence

- Length-prefixed `bincode` frames over TCP (`DEFAULT_PORT = 9420`).
- `OverlayTransform.locked` and `NodeStateSnapshot.hot_record` use `#[serde(default)]` for backwards-compatible deserialization.
- `studio-node` persists settings in `config.json`; `operator-desk` persists connection/hotkey settings in `operator_config.json`.
- All new config fields carry `#[serde(default)]` so upgrading from earlier versions preserves existing settings.
