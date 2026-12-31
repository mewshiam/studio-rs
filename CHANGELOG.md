# Changelog

All notable changes to `studio-rs` are documented in this file.

## [0.5.2] - 2026-12-31

### Fixed
- **Settings Window Runaway Sizing & Overflow:** Replaced `.anchor(CENTER_CENTER)` + `.resizable(true)` with a movable, viewport-clamped fixed-width modal (`360–560 px`), `Margin::same(12)` header framing, and vertical `ScrollArea` so Settings no longer expands horizontally across the screen or clips off 720p / 125% DPI viewports; allocated exact non-overflowing row widths for Storage Path fields + `Browse…`/`Open` buttons and `Config & Backups` selector + `Restore`; added `Escape` to close and guarded canvas keyboard shortcuts while Settings is open.
- **Dropdown (`ComboBox`) Overflow, Wide Popups & Mid-Open Jumping:** Introduced shared width-bounded `studio_combo_box` and `combo_selectable_item` widgets across all 19 selectors (`studio-ui`, `studio-node`, `operator-desk`) so selected labels and popup lists truncate cleanly inside their bounds with full-name hover tooltips instead of pushing sibling buttons (`Refresh`, `Restore`) off-bounds or jumping off-alignment on Frame 1→2.
- **Window Picker Stability & Tool Window Filtering:** Window pickers now refresh on hover-before-open and on the closed→open edge (plus manual `Refresh`) instead of reshuffling every 1.2–1.5s while open; added `push_id(hwnd)` disambiguation for duplicate titles and filtered `WS_EX_TOOLWINDOW` floating helper windows in `capture-win`.

### Added
- **Headless `egui` UI Regression Tests:** Added automated `studio-ui` layout and interaction tests verifying Settings window width stability/viewport containment and bounded `studio_combo_box` width, popup sizing, and click-to-select behavior.

## [0.5.1] - 2026-12-31

### Added
- **Auto-Save Config & Rotating Backups (`config.json` / `operator_config.json`):** Atomic writes (`<file>.tmp.<pid>` + `sync_all` + retry rename) with a live `.bak` mirror and up to 20 rotating timestamped snapshots in `config_backups/` (auto-throttled every 10s, plus immediate manual snapshots). Automatic corruption preservation (`<file>.corrupt.<ts>`) and fallback recovery from `.bak` or newest valid snapshot on launch.
- **Config & Backups Settings UI:** Added **Config & Backups** section inside **Settings** in both `studio-node` and `operator-desk` showing auto-save status, last saved UTC timestamp, backup count, **Save & Backup Now**, **Open Backups**, and a backup selector with 1-click **Restore** (validating JSON and taking a safety snapshot first).
- **Auto-Refreshing Window Pickers:** Live window dropdowns now automatically re-enumerate open windows on click/open and periodically while open (plus manual `Refresh` and empty-state labels) across `studio-node` (`local_win_add`) and `operator-desk` (both local `s3_win_share` and System 2 `s2_win_cap` via new `ClientMessage::RefreshWindows`). No restart needed to detect newly opened windows.
- **Display 2 Auto-Open Option:** Added **Auto-open on launch** checkbox in `studio-node`'s Display 2 Projector card, persisted automatically.

### Fixed
- **Full Setting Persistence & Startup Restore:** Persisted previously unpersisted settings in `NodeConfig` (`video_device`, `projector_topmost`, `audio_muted`, `monitor_muted`, `talkback_enabled`), fixed startup `preferred_projector_monitor` restoration, and wired immediate/300ms-debounced auto-save plus exit/restart flush in both `studio-node` and `operator-desk` (including `Node` address, `Token`, hotkeys, sliders, and storage paths).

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
