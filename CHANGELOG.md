# Changelog

All notable changes to `studio-rs` are documented in this file.

## [0.6.0-blood.1] - 2026-12-30

### Changed
- **Full Rewrite in Blood (`v0.0.28`) + C23 Win32/COM FFI** (on branch `blood`, published as a **prerelease** while `main` and `v0.5.0` remain the stable Rust release):
  - Replaced the 7 Rust crates with 7 capability-checked Blood packages (`studio_protocol`, `studio_core`, `studio_net`, `studio_win`, `studio_ui`, `studio_node`, `operator_desk`) managed by `workspace.blood` and `package.lock`.
  - **`pkgs/studio_win`:** Pure-C23 Win32/COM FFI layer covering Media Foundation capture (`NV12`/`RGB32` + 1080p60 test pattern), dual-output WASAPI audio (User 1 direct + capture-only Studio Monitor w/ duplicate-output deduplication + one-way Talkback w/ 5 ms click-free gate & ducking + dedicated Hot Record input), dual Media Foundation `IMFSinkWriter` H.264/AAC MP4 + 16 kHz mono WAV recorders, D3D11 compositor with BT.709 limited-range NV12 HLSL shader (`255/224` chroma scale + 4-tap RGSS downscale) + GDI/Uniscribe Persian RTL overlay rasterizer + Display 2 borderless clean projector (never zoomed, `WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE`), global hotkeys (`F8`/`F9`/`F10`) + system-wide `WH_MOUSE_LL` Display 2 Cursor Shield (with 16 ms UIPI fallback), `PrintWindow` window capture, Win32 clipboard (text & DIB RGBA), proxy-aware WinHTTP downloads (`NO_PROXY` for localhost Whisper), `CREATE_NO_WINDOW` hidden process launcher, and native folder/file pickers (`SHBrowseForFolderW` / `GetOpenFileNameW`). Includes a cross-platform Linux/macOS C23 stub (`studio_win_stub.c`) so tests and builds run off-Windows.
  - **`pkgs/studio_ui` (`caps: []`):** Full native Blood `pkg/ui` interface with pure-Blood Persian/Arabic RTL contextual shaping & BiDi reordering (`rtl.blood`), 100%–500% zoom/pan monitor (`ExternalSlot { raw: 1 }`), locked-layer hit-test/edit/delete protection, per-section audio routing & duplicate warning, dual recording controls, Whisper Large controls & transcript actions, clean screenshot history (`ExternalSlot { raw: 2 }`), and Settings modal (custom storage paths + in-app updater).
  - **`pkgs/studio_core`, `pkgs/studio_protocol`, `pkgs/studio_net`:** Full `v0.5.0` binary framing protocol, BT.709 NV12 color math, audio DSP invariants, PNG/JPEG encoding (`image`), ZIP extraction (`zip`), SemVer prerelease comparison (`semver`), JSON configs, multi-client TCP server, and auto-reconnecting operator client with linear thread/handle ownership.
  - **Windows CI & Prerelease Pipeline:** `.github/workflows/build.yml` installs Blood `v0.0.28` alongside MSVC x64 and LLVM `clang`/`lld-link`, runs `blood test`, packages `studio-rs-blood-windows-x64.zip` (`studio-node.exe`, `operator-desk.exe`, `README.md`), and publishes prerelease tags with `prerelease: true` so `v0.5.0` remains **Latest**.

## [0.5.0] - 2026-12-30

### Added
- **Per-Section Audio Routing:** Independent device selectors for every audio stage across both `studio-node` and `operator-desk`:
  - **System 1 input (Capture)** + **User 1 headphones (Direct)** (`Send to User 1`, `Mute`, output device, independent `Gain`).
  - **Studio monitor (System 2)** (`Monitor on System 2`, `Mute`, output device, independent `Gain`) receiving System 1 capture **only** (never Talkback), with automatic duplicate-output deduplication and amber warning when targeting the same physical output as User 1.
  - **Talkback playback output** selector (`Same as User 1 headphones` default or dedicated output device).
  - **Hot Record audio input** selector (`Same as System 1 input` default or dedicated capture-only input stream).
- **Dual Recording Modes (Simultaneous & Independent):**
  - **Full background recording (`● Full`):** Captures the full composited scene (video + overlays + System 1 audio + live Talkback mic, mixed with gentle ducking & soft clipping) at 30 fps H.264/AAC into `./recordings/full_YYYYMMDD_HHMMSS.mp4`, with optional **Auto-start on launch** and separate amber top-bar pill.
  - **Hot recording (`● Hot` / `F10`):** Continues to record raw System 1 video + capture-only audio (zero overlays, zero Talkback) for offline Whisper Large transcription. Both modes can run at the same time.
- **Display 2 Cursor Shield (`Hide S2 cursor on Display 2`):** Replaces focus-limited `ClipCursor` with a system-wide Win32 `WH_MOUSE_LL` low-level mouse hook (plus 16 ms UIPI fallback and instant boundary warp) that keeps System 2's mouse cursor off the Display 2 monitor sent to System 1 even when switching apps. Persisted in `config.json`.
- **Settings & Custom Storage Paths:** Modal **Settings** window in both apps to configure `recordings_dir`, `screenshots_dir`, and `whisper_dir` (persisted in `config.json`, with `Browse…`, `Open`, `Save paths`, and `Reset defaults` on `studio-node`, plus remote edit from `operator-desk`).
- **In-App Self-Updater:** Automatic silent update check on launch + manual check inside **Settings** against GitHub Releases, showing the release changelog, streaming download progress for `studio-rs-windows-x64.zip`, safe `.exe` swap via `.old` backup with rollback, and 1-click **Restart now** (cleaning up `.old` backups on next launch).
- **Clean Capture-Card Screenshots (`Shot`):** Captures raw pre-overlay capture-card frames (NV12 BT.709 or RGBA8), copies directly to the Windows clipboard (and broadcasts to connected `operator-desk` clients), saves `shot_YYYYMMDD_HHMMSS.png` into the configured screenshots folder, and maintains an in-app **Screenshots** history card (latest thumbnail, `Copy`, `+ Overlay`, `Folder`, `Clear list`).
- **Automated Release Changelogs:** `.github/workflows/build.yml` extracts the matching version section from `CHANGELOG.md` into GitHub Release notes automatically.

### Fixed
- **Washed-out Studio Preview Color:** Bound an sRGB-format view (`LocalMonitorTarget::egui_view`) when registering the local monitor texture in `egui-wgpu` so `egui.wgsl` no longer double-gamma-encodes already-sRGB pixels, and added the missing `255.0 / 224.0` BT.709 limited-range chroma scale factor in `video_nv12.wgsl`.

## [0.4.0] - 2026-12-29

### Added
- **Hot Recording (Raw System 1 Feed):** Start/stop recording via top-bar **`● Rec`** button, card button, or global hotkey **`F10`**. Records raw capture video (pre-overlays, pre-zoom) and raw System 1 audio (without operator talkback mic, even when passthrough is off/muted) to `./recordings/rec_YYYYMMDD_HHMMSS.mp4` via Windows Media Foundation `IMFSinkWriter` (H.264 8 Mbps / 60 fps + AAC 48 kHz stereo) alongside 16 kHz mono WAV, with graceful WAV-only fallback.
- **Local Offline Whisper Large:** Persistent hidden `whisper-server.exe` (`b5907`, `CREATE_NO_WINDOW`) with 5 selectable GGML models (`large-v3-turbo-q5_0` default, `large-v3-q5_0`, `large-v3-turbo`, `medium-q5_0`, `small-q5_1`), CUDA acceleration with automatic `--no-gpu` CPU fallback, repo-mirrored downloads (`whisper-models` release with HuggingFace / `ggml-org/whisper.cpp` fallback), Windows system proxy support for downloads (bypassed for localhost), local `.bin` file picker on `studio-node`, UTF-8 `.txt` output, RTL-shaped transcript display in both apps with **Copy text** and **+ Text Overlay** buttons, and rolling 10-clip history.
- **Studio Preview Zoom & Pan (Display 1 Only):** Cursor-anchored `100%–500%` zoom (`Mouse Wheel` / pinch), panning (middle/right drag or background left-drag), double-click / `0` reset, and compact `− / % / +` footer controls. Rendered on GPU via `view_uv` in `Compositor::render_to_view` while Display 2 Projector and LAN preview stay strictly unzoomed at full frame.
- **Overlay Lock:** Per-layer `locked` flag (`OverlayTransform.locked`, persisted via `#[serde(default)]`) with vector padlock toggle in layer rows, `Lock overlay` checkbox in the inspector (disabling editing controls while locked), `L` keyboard shortcut, amber border + `· LOCKED` canvas badge, drag/resize skip, click deprioritization, and deletion blocking across UI, `Delete` key, and LAN `RemoveOverlay`.
- **GitHub Actions Whisper Mirror:** Added manual `.github/workflows/mirror-whisper.yml` workflow to mirror all 5 GGML models and clean repacked Windows x64 CUDA/CPU runtimes to the `whisper-models` release.
- **Documentation & Repo Polish:** Added SVG hero banner (`docs/assets/banner.svg`), redesigned `README.md`, complete Persian guide (`docs/README.fa.md`), architecture overview (`docs/ARCHITECTURE.md`), Whisper guide (`docs/WHISPER.md`), `CHANGELOG.md`, and MIT `LICENSE`.

### Changed
- Updated `.gitignore` to ignore `operator_config.json`, `/recordings/`, and `/whisper/`.
- Removed unused `image` dependency from `compositor` and inherited `license`/`authors` across all 7 workspace crates for zero-warning builds.

## [0.3.0] - 2026-12-29

### Fixed
- Fixed blurry Studio output vs. sharp Display 2 Projector via dedicated physical-pixel `LocalMonitorTarget`, physical-pixel snapping, 4-tap RGSS WGSL downscaling, and 720p Q85 LAN preview.
- Fixed Persian/Arabic RTL rendering in both `cosmic-text` compositor overlays and `egui` UI via contextual letter shaping, `unicode-bidi`, Tahoma `persian` font family, and live RTL preview.
- Fixed `soft_clip` f32 boundary unit test assertion.

### Added
- **One-way Operator Talkback** (`System 2 mic → User 1 headphones`) mixed with capture audio via lock-free ring buffers, resampling, ~5 ms click-free gating, auto-ducking, soft-clipping, Toggle & Push-to-Talk modes.
- **System-wide Win32 global hotkeys** (`F8` Talkback, `F9` Clean Feed) with customizable physical-key capture and Clean Feed overlay-outline hiding.

## [0.2.3] - 2026-12-28
- Painted `tally_badge` and `keycap` with exact sizes to prevent `right_to_left` stretching.

## [0.2.2] - 2026-12-28
- Fixed window height for 125% DPI, centered CTA labels, fixed RTL tally dot alignment, and polished footer alignment.

## [0.2.1] - 2026-12-28
- Fixed HiDPI sizing, hover contrast, VU scale, card overflow, and monitor footer layout.

## [0.2.0] - 2026-12-28
- Overhauled `studio-node` and `operator-desk` UI/UX with shared `studio-ui` dark graphite design system.

## [0.1.0] - 2026-12-28
- Initial pure native Rust implementation of `studio-rs` capture node, GPU compositor, Display 2 clean projector, and LAN operator desk.
