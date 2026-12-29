# Changelog

All notable changes to `studio-rs` are documented in this file.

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
