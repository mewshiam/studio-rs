mod config;
mod win_projector;

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use capture_win::audio::{
    enumerate_audio_inputs, enumerate_audio_outputs, find_preferred_input, AudioEngine,
};
use capture_win::hotkey::{GlobalHotkeyManager, HotkeyAction};
use capture_win::recorder::{CompositedFrame, FullRecorder, HotRecorder};
use capture_win::screenshot::{save_clean_screenshot, scan_recent_screenshots};
use capture_win::updater::{
    cleanup_old_update_backups, relaunch_current_exe, AppUpdater, UpdateStatus, CURRENT_VERSION,
};
use capture_win::video::{enumerate_video_devices, find_preferred_device, VideoCaptureHandle};
use capture_win::whisper::{WhisperConfig, WhisperManager};
use capture_win::window_capture::{capture_window_rgba, downscale_rgba, enumerate_windows};
use clap::Parser;
use compositor::{Compositor, LocalMonitorTarget, PreviewReadback};
use config::NodeConfig;
use net_transport::server::ServerHandle;
use protocol::config_store::{format_now_utc_display, ConfigBackupInfo, SaveOutcome};
use protocol::{
    AudioDeviceInfo, CaptureDeviceInfo, ClientMessage, HotRecordState, MonitorInfo,
    NodeStateSnapshot, OverlayId, OverlayKind, OverlaySpec, OverlayTransform, ScreenshotEntry,
    ServerMessage, StoragePaths, TelemetrySnapshot, TextAlign, WindowInfo, WindowOrigin,
    TEST_PATTERN_DEVICE_ID,
};
use studio_ui::canvas::{draw_program_monitor, ActiveDrag, MonitorTelemetryBar, MonitorViewState};
use studio_ui::rtl;
use studio_ui::theme::{
    apply_studio_theme, bar_divider, left_sidebar_frame, monitor_frame, paint_bottom_hairline,
    paint_left_hairline, paint_right_hairline, right_sidebar_frame, top_bar_frame, TEXT_MUTED,
    TEXT_PRIMARY, TEXT_SECONDARY, WARN_AMBER,
};
use studio_ui::widgets::{
    bypass_button, capture_egui_hotkey, combo_selectable_item, equal_action_row,
    full_record_top_button, hot_record_top_button, hot_record_whisper_card, hotkey_row, layer_row,
    overlay_inspector, overlay_kind_tag, primary_button, screenshot_top_button, screenshots_card,
    secondary_button, secondary_button_full, section_card, settings_top_button, settings_window,
    studio_combo_box, talkback_button, tally_badge, vu_meter, ConfigBackupItem, ConfigBackupView,
    HotRecordUiAction, HotkeyRowAction, LayerRowAction, ScreenshotUiAction, SettingsPathField,
    SettingsUiAction, TallyState, UpdaterStatusView, UpdaterView,
};
use tracing::{info, warn};
use uuid::Uuid;
use win_projector::{apply_projector_styles, detect_local_ips, set_keep_awake, Display2CursorShield};
use winit::application::ApplicationHandler;
use winit::dpi::{LogicalSize, PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

const PREVIEW_W: u32 = 1280;
const PREVIEW_H: u32 = 720;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    CleanFeed,
    Talkback,
    HotRecord,
}

#[derive(Parser, Debug)]
#[command(name = "studio-node", about = "Pure Native Rust Broadcast Node & Clean Projector")]
struct Args {
    #[arg(long)]
    port: Option<u16>,
    #[arg(long)]
    token: Option<String>,
    #[arg(long)]
    auto_projector: bool,
}

#[derive(Clone)]
struct PendingRgba {
    overlay_id: OverlayId,
    width: u32,
    height: u32,
    rgba: Vec<u8>,
}

struct WindowSurface<'w> {
    window: Arc<Window>,
    surface: wgpu::Surface<'w>,
    config: wgpu::SurfaceConfiguration,
}

struct PreviewJpegJob {
    width: u32,
    height: u32,
    rgb: Vec<u8>,
}

struct StudioApp {
    node_config: NodeConfig,
    port: u16,
    token: String,
    local_ips: Vec<String>,
    auto_projector: bool,
    preferred_projector_monitor: Option<usize>,

    video_capture: VideoCaptureHandle,
    audio_engine: AudioEngine,
    hot_recorder: HotRecorder,
    full_recorder: FullRecorder,
    whisper: WhisperManager,
    hotkeys: GlobalHotkeyManager,
    recording_hotkey: Option<HotkeySlot>,
    ui_ptt_held: bool,
    hotkey_ptt_held: bool,
    remote_ptt_held: bool,
    server: ServerHandle,

    video_devices: Vec<CaptureDeviceInfo>,
    audio_inputs: Vec<AudioDeviceInfo>,
    audio_outputs: Vec<AudioDeviceInfo>,
    local_windows: Vec<WindowInfo>,
    monitors: Vec<MonitorInfo>,

    projector_monitor_index: usize,
    projector_enabled: bool,
    projector_topmost: bool,
    confine_cursor_to_primary: bool,
    clean_feed_bypass: bool,
    cursor_shield: Display2CursorShield,

    overlays: Vec<OverlaySpec>,
    selected_overlay: Option<OverlayId>,
    local_window_targets: Arc<Mutex<HashMap<OverlayId, isize>>>,
    pending_rgba_tx: std::sync::mpsc::Sender<PendingRgba>,
    pending_rgba_rx: std::sync::mpsc::Receiver<PendingRgba>,
    jpeg_job_tx: std::sync::mpsc::SyncSender<PreviewJpegJob>,
    encoded_preview_rx: std::sync::mpsc::Receiver<(u32, u32, Vec<u8>)>,

    // GPU / winit state (initialized in `resumed`)
    instance: wgpu::Instance,
    adapter: Option<wgpu::Adapter>,
    device: Option<wgpu::Device>,
    queue: Option<wgpu::Queue>,
    surface_format: wgpu::TextureFormat,
    monitor_srgb_view_supported: bool,

    control_win: Option<WindowSurface<'static>>,
    projector_win: Option<WindowSurface<'static>>,
    compositor: Option<Compositor>,
    local_monitor: Option<LocalMonitorTarget>,
    local_monitor_egui_id: Option<egui::TextureId>,
    desired_monitor_size: (u32, u32),
    preview_readback: Option<PreviewReadback>,
    full_record_readback: Option<PreviewReadback>,

    egui_ctx: egui::Context,
    egui_state: Option<egui_winit::State>,
    egui_renderer: Option<egui_wgpu::Renderer>,

    last_video_seq: u64,
    last_render_time: Instant,
    fps_timer: Instant,
    render_frames: u32,
    render_fps: f32,
    frame_latency_ms: f32,
    last_preview_push: Instant,
    last_full_record_push: Instant,
    last_state_push: Instant,
    drag_state: Option<ActiveDrag>,
    monitor_view: MonitorViewState,
    status_banner: String,
    clipboard: Option<arboard::Clipboard>,
    updater: AppUpdater,
    settings_open: bool,
    settings_paths_draft: StoragePaths,
    screenshots: Vec<ScreenshotEntry>,
    latest_screenshot_tex: Option<(egui::TextureHandle, u32, u32)>,
    config_dirty_since: Option<Instant>,
    last_config_saved_label: String,
    config_backup_status: String,
    config_backups: Vec<ConfigBackupInfo>,
    selected_backup_idx: usize,
    win_combo_was_open: bool,
    last_win_refresh: Instant,
}

impl StudioApp {
    fn new(args: Args) -> anyhow::Result<Self> {
        let (mut cfg, recovered_from) = NodeConfig::load_or_create();
        cfg.storage_paths = cfg.storage_paths.normalized();
        if let Some(p) = args.port {
            cfg.port = p;
        }
        if let Some(t) = args.token {
            cfg.token = t;
        }
        if args.auto_projector {
            cfg.auto_projector = true;
        }
        let _ = cfg.save();

        let video_devices = enumerate_video_devices();
        let saved_video = cfg.video_device.clone().filter(|id| {
            id == TEST_PATTERN_DEVICE_ID || video_devices.iter().any(|d| &d.id == id)
        });
        let initial_video = saved_video.unwrap_or_else(|| find_preferred_device(&video_devices));
        info!("Initial video device: {initial_video}");
        let video_capture = VideoCaptureHandle::start(initial_video);

        let audio_inputs = enumerate_audio_inputs();
        let audio_outputs = enumerate_audio_outputs();
        let saved_audio_in = cfg
            .audio_input
            .clone()
            .filter(|n| audio_inputs.iter().any(|d| &d.name == n));
        let initial_audio_in = saved_audio_in.or_else(|| find_preferred_input(&audio_inputs));
        let saved_audio_out = cfg
            .audio_output
            .clone()
            .filter(|n| audio_outputs.iter().any(|d| &d.name == n));
        let saved_mon_out = cfg
            .monitor_output
            .clone()
            .filter(|n| audio_outputs.iter().any(|d| &d.name == n));
        let saved_tb_in = cfg
            .talkback_input
            .clone()
            .filter(|n| audio_inputs.iter().any(|d| &d.name == n));
        let saved_tb_out = cfg
            .talkback_output
            .clone()
            .filter(|n| audio_outputs.iter().any(|d| &d.name == n));
        let saved_rec_in = cfg
            .record_audio_input
            .clone()
            .filter(|n| audio_inputs.iter().any(|d| &d.name == n));

        let mut audio_engine = AudioEngine::new();
        audio_engine.configure(
            initial_audio_in,
            saved_audio_out,
            cfg.audio_passthrough,
            cfg.audio_gain,
            cfg.audio_muted,
            saved_mon_out,
            cfg.monitor_enabled,
            cfg.monitor_gain,
            cfg.monitor_muted,
        );
        audio_engine.configure_talkback(
            saved_tb_in,
            saved_tb_out,
            cfg.talkback_enabled,
            cfg.talkback_push_to_talk,
            cfg.talkback_gain,
            cfg.talkback_ducking,
        );
        audio_engine.configure_record_input(saved_rec_in);

        let hot_recorder = HotRecorder::new();
        let full_recorder = FullRecorder::new();
        let whisper = WhisperManager::new(WhisperConfig {
            model_id: cfg.whisper_model_id.clone(),
            custom_model_path: cfg.whisper_custom_model_path.clone(),
            language: cfg.whisper_language.clone(),
            use_cuda: cfg.whisper_use_cuda,
            auto_transcribe: cfg.whisper_auto_transcribe,
            whisper_dir: cfg.storage_paths.whisper_dir.clone(),
        });
        let updater = AppUpdater::new();
        updater.check_for_updates(true);
        let screenshots =
            scan_recent_screenshots(Path::new(&cfg.storage_paths.screenshots_dir), 25);

        let hotkeys = GlobalHotkeyManager::new(
            cfg.clean_feed_hotkey.clone(),
            cfg.talkback_hotkey.clone(),
            cfg.talkback_push_to_talk,
            cfg.hot_record_hotkey.clone(),
            None,
        );

        let cursor_shield = Display2CursorShield::new();
        let local_windows = enumerate_windows();
        let local_ips = detect_local_ips();

        let mut init_hr = whisper.snapshot(false, 0.0);
        init_hr.auto_full_record = cfg.auto_full_record;

        let initial_state = NodeStateSnapshot {
            video_devices: video_devices.clone(),
            active_video_device: video_capture.active_device(),
            audio_inputs: audio_inputs.clone(),
            audio_outputs: audio_outputs.clone(),
            active_audio_input: audio_engine.active_input(),
            active_audio_output: audio_engine.active_output(),
            audio_passthrough: audio_engine.passthrough(),
            audio_gain: audio_engine.gain(),
            audio_muted: audio_engine.muted(),
            audio_peak_level: 0.0,
            monitor_output: audio_engine.monitor_output(),
            monitor_enabled: audio_engine.monitor_enabled(),
            monitor_gain: audio_engine.monitor_gain(),
            monitor_muted: audio_engine.monitor_muted(),
            talkback_input: audio_engine.talkback_input(),
            talkback_output: audio_engine.talkback_output(),
            talkback_enabled: audio_engine.talkback_enabled(),
            talkback_push_to_talk: audio_engine.talkback_push_to_talk(),
            talkback_live: audio_engine.talkback_live(),
            talkback_gain: audio_engine.talkback_gain(),
            talkback_ducking: audio_engine.talkback_ducking(),
            talkback_peak_level: 0.0,
            record_audio_input: audio_engine.record_input(),
            monitors: Vec::new(),
            projector_monitor_index: 0,
            projector_enabled: false,
            projector_topmost: true,
            confine_cursor_to_primary: cfg.hide_cursor_on_display2,
            clean_feed_bypass: false,
            local_windows: local_windows.clone(),
            overlays: Vec::new(),
            telemetry: TelemetrySnapshot::default(),
            hot_record: init_hr,
            storage_paths: cfg.storage_paths.clone(),
            screenshots: screenshots.clone(),
        };

        let server = ServerHandle::start(cfg.port, cfg.token.clone(), initial_state)?;

        let (pending_rgba_tx, pending_rgba_rx) = std::sync::mpsc::channel::<PendingRgba>();
        let local_window_targets = Arc::new(Mutex::new(HashMap::<OverlayId, isize>::new()));
        {
            let targets = Arc::clone(&local_window_targets);
            let tx = pending_rgba_tx.clone();
            std::thread::Builder::new()
                .name("local-window-cap".into())
                .spawn(move || loop {
                    let snapshot: Vec<(OverlayId, isize)> = {
                        let g = targets.lock().unwrap();
                        g.iter().map(|(&id, &h)| (id, h)).collect()
                    };
                    if snapshot.is_empty() {
                        std::thread::sleep(Duration::from_millis(100));
                        continue;
                    }
                    let start = Instant::now();
                    for (id, hwnd) in snapshot {
                        if let Some((w, h, rgba)) = capture_window_rgba(hwnd) {
                            let (dw, dh, out) = downscale_rgba(&rgba, w, h, 1280, 720);
                            let _ = tx.send(PendingRgba {
                                overlay_id: id,
                                width: dw,
                                height: dh,
                                rgba: out,
                            });
                        }
                    }
                    let spent = start.elapsed();
                    if spent < Duration::from_millis(50) {
                        std::thread::sleep(Duration::from_millis(50) - spent);
                    }
                })?;
        }

        // Background JPEG encoder for LAN preview stream (720p Q85)
        let (jpeg_job_tx, jpeg_job_rx) = std::sync::mpsc::sync_channel::<PreviewJpegJob>(1);
        let (encoded_preview_tx, encoded_preview_rx) = std::sync::mpsc::channel::<(u32, u32, Vec<u8>)>();
        std::thread::Builder::new()
            .name("preview-jpeg-enc".into())
            .spawn(move || {
                while let Ok(job) = jpeg_job_rx.recv() {
                    let mut buf = Vec::with_capacity(96 * 1024);
                    let enc = jpeg_encoder::Encoder::new(&mut buf, 85);
                    if enc
                        .encode(
                            &job.rgb,
                            job.width as u16,
                            job.height as u16,
                            jpeg_encoder::ColorType::Rgb,
                        )
                        .is_ok()
                    {
                        let _ = encoded_preview_tx.send((job.width, job.height, buf));
                    }
                }
            })?;

        let instance = wgpu::Instance::new(&wgpu::InstanceDescriptor {
            backends: wgpu::Backends::DX12 | wgpu::Backends::VULKAN | wgpu::Backends::GL,
            ..Default::default()
        });

        let egui_ctx = egui::Context::default();
        apply_studio_theme(&egui_ctx);

        let port = cfg.port;
        let token = cfg.token.clone();
        let auto_projector = cfg.auto_projector;
        let preferred_projector_monitor = cfg.preferred_projector_monitor;
        let projector_topmost = cfg.projector_topmost;
        let hide_cursor_on_display2 = cfg.hide_cursor_on_display2;
        let settings_paths_draft = cfg.storage_paths.clone();
        let config_backups = NodeConfig::list_backups();
        let (status_banner, last_config_saved_label, config_backup_status) = match recovered_from {
            Some(src) => {
                let msg = format!("Recovered config.json from backup ({src})");
                (msg.clone(), format!("Recovered ({src})"), msg)
            }
            None => (
                "Ready".to_string(),
                "Loaded".to_string(),
                String::new(),
            ),
        };

        Ok(Self {
            node_config: cfg,
            port,
            token,
            local_ips,
            auto_projector,
            preferred_projector_monitor,
            video_capture,
            audio_engine,
            hot_recorder,
            full_recorder,
            whisper,
            hotkeys,
            recording_hotkey: None,
            ui_ptt_held: false,
            hotkey_ptt_held: false,
            remote_ptt_held: false,
            server,
            video_devices,
            audio_inputs,
            audio_outputs,
            local_windows,
            monitors: Vec::new(),
            projector_monitor_index: 0,
            projector_enabled: false,
            projector_topmost,
            confine_cursor_to_primary: hide_cursor_on_display2,
            clean_feed_bypass: false,
            cursor_shield,
            overlays: Vec::new(),
            selected_overlay: None,
            local_window_targets,
            pending_rgba_tx,
            pending_rgba_rx,
            jpeg_job_tx,
            encoded_preview_rx,
            instance,
            adapter: None,
            device: None,
            queue: None,
            surface_format: wgpu::TextureFormat::Bgra8Unorm,
            monitor_srgb_view_supported: false,
            control_win: None,
            projector_win: None,
            compositor: None,
            local_monitor: None,
            local_monitor_egui_id: None,
            desired_monitor_size: (PREVIEW_W, PREVIEW_H),
            preview_readback: None,
            full_record_readback: None,
            egui_ctx,
            egui_state: None,
            egui_renderer: None,
            last_video_seq: 0,
            last_render_time: Instant::now(),
            fps_timer: Instant::now(),
            render_frames: 0,
            render_fps: 0.0,
            frame_latency_ms: 0.0,
            last_preview_push: Instant::now(),
            last_full_record_push: Instant::now(),
            last_state_push: Instant::now(),
            drag_state: None,
            monitor_view: MonitorViewState::default(),
            status_banner,
            clipboard: arboard::Clipboard::new().ok(),
            updater,
            settings_open: false,
            settings_paths_draft,
            screenshots,
            latest_screenshot_tex: None,
            config_dirty_since: None,
            last_config_saved_label,
            config_backup_status,
            config_backups,
            selected_backup_idx: 0,
            win_combo_was_open: false,
            last_win_refresh: Instant::now(),
        })
    }

    fn refresh_monitors(&mut self, event_loop: &ActiveEventLoop) {
        let mut list = Vec::new();
        for (idx, m) in event_loop.available_monitors().enumerate() {
            let pos = m.position();
            let size = m.size();
            let is_primary = pos.x == 0 && pos.y == 0;
            let name = m
                .name()
                .unwrap_or_else(|| format!("Display {}", idx + 1));
            list.push(MonitorInfo {
                index: idx,
                name: format!(
                    "{} ({}x{}){}",
                    name,
                    size.width,
                    size.height,
                    if is_primary { " [Primary]" } else { "" }
                ),
                x: pos.x,
                y: pos.y,
                width: size.width,
                height: size.height,
                is_primary,
            });
        }
        let default_ext = list
            .iter()
            .find(|m| !m.is_primary)
            .map(|m| m.index)
            .unwrap_or(0);
        if let Some(pref) = self
            .preferred_projector_monitor
            .filter(|&i| i < list.len())
        {
            self.projector_monitor_index = pref;
        } else if self.projector_monitor_index >= list.len() || self.projector_monitor_index == 0 {
            self.projector_monitor_index = default_ext;
        }
        self.monitors = list;
        self.sync_cursor_shield();
    }

    fn refresh_devices(&mut self, event_loop: &ActiveEventLoop) {
        self.video_devices = enumerate_video_devices();
        self.audio_inputs = enumerate_audio_inputs();
        self.audio_outputs = enumerate_audio_outputs();
        self.local_windows = enumerate_windows();
        self.refresh_monitors(event_loop);
        self.push_state_now();
    }

    fn build_hot_record_state(&self) -> HotRecordState {
        let mut hr = self.whisper.snapshot(
            self.hot_recorder.is_recording(),
            self.hot_recorder.elapsed_secs(),
        );
        hr.full_recording = self.full_recorder.is_recording();
        hr.full_recording_elapsed_secs = self.full_recorder.elapsed_secs();
        hr.auto_full_record = self.node_config.auto_full_record;
        hr.full_recording_status = self.full_recorder.status_text();
        hr.full_recording_last_path = self.full_recorder.last_path();
        hr
    }

    fn build_snapshot(&self) -> NodeStateSnapshot {
        let cap = self.video_capture.telemetry();
        NodeStateSnapshot {
            video_devices: self.video_devices.clone(),
            active_video_device: self.video_capture.active_device(),
            audio_inputs: self.audio_inputs.clone(),
            audio_outputs: self.audio_outputs.clone(),
            active_audio_input: self.audio_engine.active_input(),
            active_audio_output: self.audio_engine.active_output(),
            audio_passthrough: self.audio_engine.passthrough(),
            audio_gain: self.audio_engine.gain(),
            audio_muted: self.audio_engine.muted(),
            audio_peak_level: self.audio_engine.peak_level(),
            monitor_output: self.audio_engine.monitor_output(),
            monitor_enabled: self.audio_engine.monitor_enabled(),
            monitor_gain: self.audio_engine.monitor_gain(),
            monitor_muted: self.audio_engine.monitor_muted(),
            talkback_input: self.audio_engine.talkback_input(),
            talkback_output: self.audio_engine.talkback_output(),
            talkback_enabled: self.audio_engine.talkback_enabled(),
            talkback_push_to_talk: self.audio_engine.talkback_push_to_talk(),
            talkback_live: self.audio_engine.talkback_live(),
            talkback_gain: self.audio_engine.talkback_gain(),
            talkback_ducking: self.audio_engine.talkback_ducking(),
            talkback_peak_level: self.audio_engine.talkback_peak_level(),
            record_audio_input: self.audio_engine.record_input(),
            monitors: self.monitors.clone(),
            projector_monitor_index: self.projector_monitor_index,
            projector_enabled: self.projector_enabled,
            projector_topmost: self.projector_topmost,
            confine_cursor_to_primary: self.confine_cursor_to_primary,
            clean_feed_bypass: self.clean_feed_bypass,
            local_windows: self.local_windows.clone(),
            overlays: self.overlays.clone(),
            telemetry: TelemetrySnapshot {
                capture_fps: cap.fps,
                render_fps: self.render_fps,
                capture_width: cap.width,
                capture_height: cap.height,
                pixel_format: cap.pixel_format,
                frame_latency_ms: self.frame_latency_ms,
                signal_locked: cap.signal_locked,
                connected_operators: self.server.connected_operators(),
            },
            hot_record: self.build_hot_record_state(),
            storage_paths: self.node_config.storage_paths.clone(),
            screenshots: self.screenshots.clone(),
        }
    }

    fn save_config(&mut self) {
        self.save_config_now(false);
    }

    fn mark_config_dirty_debounced(&mut self) {
        self.config_dirty_since = Some(Instant::now());
    }

    fn save_config_now(&mut self, force_backup: bool) {
        let res = if force_backup {
            self.node_config.save_with_backup()
        } else {
            self.node_config.save()
        };
        self.config_dirty_since = None;
        match res {
            Ok(SaveOutcome::Unchanged) => {
                if force_backup {
                    self.config_backup_status = "Config unchanged".to_string();
                }
            }
            Ok(SaveOutcome::Saved { backup_created }) => {
                self.last_config_saved_label = format_now_utc_display();
                self.config_backups = NodeConfig::list_backups();
                if let Some(bp) = backup_created {
                    let fname = bp
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("backup.json");
                    if force_backup {
                        self.config_backup_status = format!("Saved backup: {fname}");
                        self.status_banner = format!("Saved config & backup: {fname}");
                    } else {
                        self.config_backup_status.clear();
                    }
                } else if force_backup {
                    self.config_backup_status = "Saved config.json".to_string();
                }
            }
            Err(e) => {
                self.config_backup_status = format!("Save failed: {e}");
                self.status_banner = format!("Config save failed: {e}");
            }
        }
    }

    fn apply_restored_config(&mut self, mut cfg: NodeConfig, event_loop: &ActiveEventLoop) {
        cfg.storage_paths = cfg.storage_paths.normalized();
        let shot_dir_changed =
            cfg.storage_paths.screenshots_dir != self.node_config.storage_paths.screenshots_dir;
        self.node_config = cfg;
        self.config_dirty_since = None;

        if let Some(vid) = self.node_config.video_device.clone() {
            let valid = vid == TEST_PATTERN_DEVICE_ID
                || self.video_devices.iter().any(|d| d.id == vid);
            if valid {
                self.video_capture.select_device(vid);
            }
        }

        let audio_in = self
            .node_config
            .audio_input
            .clone()
            .filter(|n| self.audio_inputs.iter().any(|d| &d.name == n));
        let audio_out = self
            .node_config
            .audio_output
            .clone()
            .filter(|n| self.audio_outputs.iter().any(|d| &d.name == n));
        let mon_out = self
            .node_config
            .monitor_output
            .clone()
            .filter(|n| self.audio_outputs.iter().any(|d| &d.name == n));
        let tb_in = self
            .node_config
            .talkback_input
            .clone()
            .filter(|n| self.audio_inputs.iter().any(|d| &d.name == n));
        let tb_out = self
            .node_config
            .talkback_output
            .clone()
            .filter(|n| self.audio_outputs.iter().any(|d| &d.name == n));
        let rec_in = self
            .node_config
            .record_audio_input
            .clone()
            .filter(|n| self.audio_inputs.iter().any(|d| &d.name == n));

        self.audio_engine.configure(
            audio_in,
            audio_out,
            self.node_config.audio_passthrough,
            self.node_config.audio_gain,
            self.node_config.audio_muted,
            mon_out,
            self.node_config.monitor_enabled,
            self.node_config.monitor_gain,
            self.node_config.monitor_muted,
        );
        self.audio_engine.configure_talkback(
            tb_in,
            tb_out,
            self.node_config.talkback_enabled,
            self.node_config.talkback_push_to_talk,
            self.node_config.talkback_gain,
            self.node_config.talkback_ducking,
        );
        self.audio_engine.configure_record_input(rec_in);

        self.auto_projector = self.node_config.auto_projector;
        self.preferred_projector_monitor = self.node_config.preferred_projector_monitor;
        if let Some(pref) = self
            .preferred_projector_monitor
            .filter(|&i| i < self.monitors.len())
        {
            self.projector_monitor_index = pref;
        }
        self.projector_topmost = self.node_config.projector_topmost;
        self.confine_cursor_to_primary = self.node_config.hide_cursor_on_display2;
        self.settings_paths_draft = self.node_config.storage_paths.clone();

        self.whisper.configure(WhisperConfig {
            model_id: self.node_config.whisper_model_id.clone(),
            custom_model_path: self.node_config.whisper_custom_model_path.clone(),
            language: self.node_config.whisper_language.clone(),
            use_cuda: self.node_config.whisper_use_cuda,
            auto_transcribe: self.node_config.whisper_auto_transcribe,
            whisper_dir: self.node_config.storage_paths.whisper_dir.clone(),
        });

        if shot_dir_changed {
            self.screenshots =
                scan_recent_screenshots(Path::new(&self.node_config.storage_paths.screenshots_dir), 25);
            self.latest_screenshot_tex = None;
        }

        self.sync_hotkeys();
        self.sync_cursor_shield();
        self.sync_projector_window(event_loop);
        self.config_backups = NodeConfig::list_backups();
        self.selected_backup_idx = 0;
        self.last_config_saved_label = format!("Restored {}", format_now_utc_display());
        self.config_backup_status = "Config restored from backup".to_string();
        self.status_banner = "Config restored from backup".to_string();
        self.push_state_now();
    }

    fn sync_hotkeys(&self) {
        self.hotkeys.update(
            self.node_config.clean_feed_hotkey.clone(),
            self.node_config.talkback_hotkey.clone(),
            self.audio_engine.talkback_push_to_talk(),
            self.node_config.hot_record_hotkey.clone(),
            self.recording_hotkey.is_some(),
        );
    }

    fn sync_cursor_shield(&self) {
        let excluded = self.monitors.get(self.projector_monitor_index).map(|m| {
            (m.x, m.y, m.x + m.width as i32, m.y + m.height as i32)
        });
        let allowed: Vec<(i32, i32, i32, i32)> = self
            .monitors
            .iter()
            .filter(|m| m.index != self.projector_monitor_index)
            .map(|m| (m.x, m.y, m.x + m.width as i32, m.y + m.height as i32))
            .collect();
        self.cursor_shield
            .update(self.confine_cursor_to_primary, excluded, allowed);
        if let Some(ref pwin) = self.projector_win {
            pwin.window
                .set_cursor_visible(!self.confine_cursor_to_primary);
        }
    }

    fn toggle_hot_record(&mut self) {
        if self.hot_recorder.is_recording() {
            self.hot_recorder
                .stop_async(&self.video_capture, &self.audio_engine);
            self.status_banner = "Stopping hot recording & finalizing…".to_string();
        } else {
            let rec_dir = self.node_config.storage_paths.recordings_dir.clone();
            match self
                .hot_recorder
                .start(&self.video_capture, &self.audio_engine, Path::new(&rec_dir))
            {
                Ok(path) => {
                    self.status_banner = format!("Hot recording raw feed → {}", path.display());
                }
                Err(e) => {
                    self.status_banner = format!("Hot record start failed: {e}");
                }
            }
        }
    }

    fn toggle_full_record(&mut self) {
        if self.full_recorder.is_recording() {
            self.full_recorder.stop_async(&self.audio_engine);
            self.full_record_readback = None;
            self.status_banner = "Stopping full background recording…".to_string();
        } else {
            let rec_dir = self.node_config.storage_paths.recordings_dir.clone();
            match self
                .full_recorder
                .start(&self.audio_engine, Path::new(&rec_dir))
            {
                Ok(path) => {
                    self.last_full_record_push = Instant::now() - Duration::from_millis(50);
                    self.status_banner =
                        format!("Full background recording → {}", path.display());
                }
                Err(e) => {
                    self.status_banner = format!("Full record start failed: {e}");
                }
            }
        }
    }

    fn apply_whisper_config(
        &mut self,
        model_id: String,
        custom_model_path: Option<String>,
        language: String,
        use_cuda: bool,
        auto_transcribe: bool,
    ) {
        self.node_config.whisper_model_id = model_id.clone();
        self.node_config.whisper_custom_model_path = custom_model_path.clone();
        self.node_config.whisper_language = language.clone();
        self.node_config.whisper_use_cuda = use_cuda;
        self.node_config.whisper_auto_transcribe = auto_transcribe;
        self.save_config();
        self.whisper.configure(WhisperConfig {
            model_id,
            custom_model_path,
            language,
            use_cuda,
            auto_transcribe,
            whisper_dir: self.node_config.storage_paths.whisper_dir.clone(),
        });
    }

    fn apply_storage_paths(&mut self, paths: StoragePaths) {
        let normalized = paths.normalized();
        let shot_dir_changed =
            normalized.screenshots_dir != self.node_config.storage_paths.screenshots_dir;
        self.node_config.storage_paths = normalized.clone();
        self.settings_paths_draft = normalized.clone();
        self.save_config();

        let cur = self.whisper.config();
        self.whisper.configure(WhisperConfig {
            whisper_dir: normalized.whisper_dir.clone(),
            ..cur
        });

        if shot_dir_changed {
            self.screenshots =
                scan_recent_screenshots(Path::new(&normalized.screenshots_dir), 25);
            self.latest_screenshot_tex = None;
        }
        self.status_banner = "Saved storage paths".to_string();
    }

    fn update_latest_screenshot_thumb(&mut self, width: u32, height: u32, rgba: &[u8]) {
        let (tw, th, thumb) = downscale_rgba(rgba, width, height, 480, 270);
        let img = egui::ColorImage::from_rgba_unmultiplied([tw as usize, th as usize], &thumb);
        let handle = self.egui_ctx.load_texture(
            "latest-screenshot-thumb",
            img,
            egui::TextureOptions::LINEAR,
        );
        self.latest_screenshot_tex = Some((handle, tw, th));
    }

    fn take_clean_screenshot(&mut self) {
        let Some(frame) = self.video_capture.snapshot_latest_frame() else {
            self.status_banner = "No video frame available yet for screenshot".to_string();
            return;
        };
        let shot_dir = self.node_config.storage_paths.screenshots_dir.clone();
        match save_clean_screenshot(&frame, Path::new(&shot_dir)) {
            Ok((entry, rgba, png_bytes)) => {
                if let Some(cb) = self.clipboard.as_mut() {
                    let _ = cb.set_image(arboard::ImageData {
                        width: entry.width as usize,
                        height: entry.height as usize,
                        bytes: Cow::Borrowed(&rgba),
                    });
                }
                self.update_latest_screenshot_thumb(entry.width, entry.height, &rgba);
                self.screenshots.insert(0, entry.clone());
                self.screenshots.truncate(25);
                self.server.broadcast_event(ServerMessage::ScreenshotData {
                    entry: entry.clone(),
                    png_bytes,
                    copy_to_clipboard: true,
                });
                self.status_banner = format!("Saved clean screenshot → {}", entry.filename);
                self.push_state_now();
            }
            Err(e) => {
                self.status_banner = format!("Screenshot failed: {e}");
            }
        }
    }

    fn copy_screenshot_by_id(&mut self, id: Uuid) {
        let Some(entry) = self.screenshots.iter().find(|s| s.id == id).cloned() else {
            self.status_banner = "Screenshot entry not found".to_string();
            return;
        };
        match image::open(&entry.file_path) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let raw = rgba.into_raw();
                if let Some(cb) = self.clipboard.as_mut() {
                    if let Err(e) = cb.set_image(arboard::ImageData {
                        width: w as usize,
                        height: h as usize,
                        bytes: Cow::Borrowed(&raw),
                    }) {
                        self.status_banner = format!("Clipboard copy failed: {e}");
                        return;
                    }
                }
                self.update_latest_screenshot_thumb(w, h, &raw);
                self.status_banner = format!("Copied {} to clipboard", entry.filename);
            }
            Err(e) => {
                self.status_banner = format!("Failed to read screenshot: {e}");
            }
        }
    }

    fn add_screenshot_overlay_by_id(&mut self, id: Uuid) {
        let Some(entry) = self.screenshots.iter().find(|s| s.id == id).cloned() else {
            self.status_banner = "Screenshot entry not found".to_string();
            return;
        };
        match image::open(&entry.file_path) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let ov_id = Uuid::new_v4();
                let aspect = (h as f32 / w.max(1) as f32).clamp(0.15, 2.0);
                let box_w = 0.34f32;
                let box_h = (box_w * aspect * (16.0 / 9.0)).clamp(0.08, 0.7);
                self.overlays.push(OverlaySpec {
                    id: ov_id,
                    name: entry.filename.clone(),
                    kind: OverlayKind::Image {
                        name: entry.filename.clone(),
                        width: w,
                        height: h,
                    },
                    transform: OverlayTransform {
                        x: 0.12,
                        y: 0.12,
                        width: box_w,
                        height: box_h,
                        z_index: (self.overlays.len() as i32 + 1) * 10,
                        ..Default::default()
                    },
                });
                self.selected_overlay = Some(ov_id);
                let _ = self.pending_rgba_tx.send(PendingRgba {
                    overlay_id: ov_id,
                    width: w,
                    height: h,
                    rgba: rgba.into_raw(),
                });
                self.status_banner = format!("Added {} as overlay", entry.filename);
                self.push_state_now();
            }
            Err(e) => {
                self.status_banner = format!("Failed to read screenshot: {e}");
            }
        }
    }

    fn process_global_hotkeys(&mut self) {
        let mut dirty = false;
        while let Some(action) = self.hotkeys.try_recv() {
            match action {
                HotkeyAction::ToggleCleanFeed => {
                    self.clean_feed_bypass = !self.clean_feed_bypass;
                    dirty = true;
                }
                HotkeyAction::ToggleTalkback => {
                    if !self.audio_engine.talkback_push_to_talk()
                        && self.audio_engine.talkback_input().is_some()
                    {
                        let next = !self.audio_engine.talkback_enabled();
                        self.audio_engine.set_talkback_enabled(next);
                        self.node_config.talkback_enabled = next;
                        self.save_config();
                        dirty = true;
                    }
                }
                HotkeyAction::TalkbackPttChanged(held) => {
                    self.hotkey_ptt_held = held;
                    self.audio_engine.set_talkback_ptt(
                        self.ui_ptt_held || self.hotkey_ptt_held || self.remote_ptt_held,
                    );
                    dirty = true;
                }
                HotkeyAction::ToggleHotRecord => {
                    self.toggle_hot_record();
                    dirty = true;
                }
            }
        }
        if dirty {
            self.push_state_now();
        }
    }

    fn push_state_now(&mut self) {
        self.server.publish_state(self.build_snapshot());
        self.last_state_push = Instant::now();
    }

    fn sync_projector_window(&mut self, event_loop: &ActiveEventLoop) {
        if !self.projector_enabled {
            if self.projector_win.take().is_some() {
                set_keep_awake(false);
                info!("Clean projector closed");
            }
            self.sync_cursor_shield();
            return;
        }

        let Some(target_mon) = self.monitors.get(self.projector_monitor_index).cloned() else {
            return;
        };
        let (Some(device), Some(adapter)) = (&self.device, &self.adapter) else {
            return;
        };

        if let Some(ref pwin) = self.projector_win {
            // Reposition if monitor changed
            pwin.window
                .set_outer_position(PhysicalPosition::new(target_mon.x, target_mon.y));
            let _ = pwin
                .window
                .request_inner_size(PhysicalSize::new(target_mon.width, target_mon.height));
            pwin.window
                .set_cursor_visible(!self.confine_cursor_to_primary);
            apply_projector_styles(&pwin.window, self.projector_topmost);
        } else {
            let attrs = Window::default_attributes()
                .with_title("studio-projector")
                .with_decorations(false)
                .with_resizable(false)
                .with_position(PhysicalPosition::new(target_mon.x, target_mon.y))
                .with_inner_size(PhysicalSize::new(target_mon.width, target_mon.height));
            match event_loop.create_window(attrs) {
                Ok(w) => {
                    w.set_cursor_visible(!self.confine_cursor_to_primary);
                    apply_projector_styles(&w, self.projector_topmost);
                    let window = Arc::new(w);
                    // SAFETY: Window Arc lives inside WindowSurface and is dropped after surface.
                    let surface = match self.instance.create_surface(Arc::clone(&window)) {
                        Ok(s) => s,
                        Err(e) => {
                            warn!("Failed to create projector surface: {e}");
                            return;
                        }
                    };
                    let caps = surface.get_capabilities(adapter);
                    let present_mode = pick_low_latency_present_mode(&caps.present_modes);
                    let alpha_mode = caps
                        .alpha_modes
                        .first()
                        .copied()
                        .unwrap_or(wgpu::CompositeAlphaMode::Opaque);
                    let config = wgpu::SurfaceConfiguration {
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        format: self.surface_format,
                        width: target_mon.width.max(1),
                        height: target_mon.height.max(1),
                        present_mode,
                        alpha_mode,
                        view_formats: vec![],
                        desired_maximum_frame_latency: 1,
                    };
                    surface.configure(device, &config);
                    set_keep_awake(true);
                    info!(
                        "Clean projector opened on {} ({}x{} at {},{}) present={present_mode:?}",
                        target_mon.name, target_mon.width, target_mon.height, target_mon.x, target_mon.y
                    );
                    self.projector_win = Some(WindowSurface {
                        window,
                        surface,
                        config,
                    });
                }
                Err(e) => warn!("Failed to create projector window: {e}"),
            }
        }

        self.sync_cursor_shield();
    }

    fn process_network_commands(&mut self, event_loop: &ActiveEventLoop) {
        let mut state_dirty = false;
        let mut projector_dirty = false;
        let mut hotkey_dirty = false;

        while let Ok(msg) = self.server.incoming_rx.try_recv() {
            match msg {
                ClientMessage::Auth { .. } | ClientMessage::Ping(_) => {}
                ClientMessage::SelectVideoDevice(dev) => {
                    let id = dev.unwrap_or_else(|| TEST_PATTERN_DEVICE_ID.to_string());
                    self.video_capture.select_device(id.clone());
                    self.node_config.video_device = Some(id);
                    self.save_config();
                    state_dirty = true;
                }
                ClientMessage::SetAudioConfig {
                    input,
                    output,
                    passthrough,
                    gain,
                    muted,
                    monitor_output,
                    monitor_enabled,
                    monitor_gain,
                    monitor_muted,
                } => {
                    self.audio_engine.configure(
                        input.clone(),
                        output.clone(),
                        passthrough,
                        gain,
                        muted,
                        monitor_output.clone(),
                        monitor_enabled,
                        monitor_gain,
                        monitor_muted,
                    );
                    self.node_config.audio_input = input;
                    self.node_config.audio_output = output;
                    self.node_config.audio_passthrough = passthrough;
                    self.node_config.audio_gain = gain;
                    self.node_config.audio_muted = muted;
                    self.node_config.monitor_output = monitor_output;
                    self.node_config.monitor_enabled = monitor_enabled;
                    self.node_config.monitor_gain = monitor_gain;
                    self.node_config.monitor_muted = monitor_muted;
                    self.save_config();
                    state_dirty = true;
                }
                ClientMessage::SetTalkbackConfig {
                    input,
                    output,
                    enabled,
                    push_to_talk,
                    gain,
                    ducking,
                } => {
                    let ptt_changed = self.audio_engine.talkback_push_to_talk() != push_to_talk;
                    self.audio_engine.configure_talkback(
                        input.clone(),
                        output.clone(),
                        enabled,
                        push_to_talk,
                        gain,
                        ducking,
                    );
                    if !push_to_talk || input.is_none() {
                        self.ui_ptt_held = false;
                        self.hotkey_ptt_held = false;
                        self.remote_ptt_held = false;
                    }
                    self.node_config.talkback_input = input;
                    self.node_config.talkback_output = output;
                    self.node_config.talkback_enabled = enabled;
                    self.node_config.talkback_push_to_talk = push_to_talk;
                    self.node_config.talkback_gain = gain;
                    self.node_config.talkback_ducking = ducking;
                    self.save_config();
                    if ptt_changed {
                        hotkey_dirty = true;
                    }
                    state_dirty = true;
                }
                ClientMessage::SetRecordAudioInput(rec_in) => {
                    self.audio_engine.configure_record_input(rec_in.clone());
                    self.node_config.record_audio_input = rec_in;
                    self.save_config();
                    state_dirty = true;
                }
                ClientMessage::SetTalkbackPtt(held) => {
                    self.remote_ptt_held = held;
                    self.audio_engine.set_talkback_ptt(
                        self.ui_ptt_held || self.hotkey_ptt_held || self.remote_ptt_held,
                    );
                    state_dirty = true;
                }
                ClientMessage::SetProjector {
                    enabled,
                    monitor_index,
                    topmost,
                    confine_cursor_to_primary,
                } => {
                    self.projector_enabled = enabled;
                    self.projector_monitor_index =
                        monitor_index.min(self.monitors.len().saturating_sub(1));
                    self.preferred_projector_monitor = Some(self.projector_monitor_index);
                    self.projector_topmost = topmost;
                    self.confine_cursor_to_primary = confine_cursor_to_primary;
                    self.node_config.preferred_projector_monitor =
                        Some(self.projector_monitor_index);
                    self.node_config.projector_topmost = topmost;
                    self.node_config.hide_cursor_on_display2 = confine_cursor_to_primary;
                    self.save_config();
                    projector_dirty = true;
                    state_dirty = true;
                }
                ClientMessage::SetCleanFeedBypass(bypass) => {
                    self.clean_feed_bypass = bypass;
                    state_dirty = true;
                }
                ClientMessage::ToggleHotRecord => {
                    self.toggle_hot_record();
                    state_dirty = true;
                }
                ClientMessage::ToggleFullRecord => {
                    self.toggle_full_record();
                    state_dirty = true;
                }
                ClientMessage::SetAutoFullRecord(auto) => {
                    self.node_config.auto_full_record = auto;
                    self.save_config();
                    state_dirty = true;
                }
                ClientMessage::SetWhisperConfig {
                    model_id,
                    custom_model_path,
                    language,
                    use_cuda,
                    auto_transcribe,
                } => {
                    self.apply_whisper_config(
                        model_id,
                        custom_model_path,
                        language,
                        use_cuda,
                        auto_transcribe,
                    );
                    state_dirty = true;
                }
                ClientMessage::DownloadWhisperModel(model_id) => {
                    self.whisper.download_model(model_id);
                    state_dirty = true;
                }
                ClientMessage::DownloadWhisperRuntime { cuda } => {
                    self.whisper.download_runtime(cuda);
                    state_dirty = true;
                }
                ClientMessage::ClearTranscriptHistory => {
                    self.whisper.clear_history();
                    state_dirty = true;
                }
                ClientMessage::SetStoragePaths(paths) => {
                    self.apply_storage_paths(paths);
                    state_dirty = true;
                }
                ClientMessage::TakeScreenshot => {
                    self.take_clean_screenshot();
                }
                ClientMessage::RequestScreenshotData {
                    id,
                    copy_to_clipboard,
                } => {
                    if let Some(entry) = self.screenshots.iter().find(|s| s.id == id).cloned() {
                        if let Ok(png_bytes) = std::fs::read(&entry.file_path) {
                            self.server.broadcast_event(ServerMessage::ScreenshotData {
                                entry,
                                png_bytes,
                                copy_to_clipboard,
                            });
                        }
                    }
                }
                ClientMessage::ClearScreenshotHistory => {
                    self.screenshots.clear();
                    self.latest_screenshot_tex = None;
                    state_dirty = true;
                }
                ClientMessage::UpsertOverlay(mut spec) => {
                    spec.transform = spec.transform.clamped();
                    if let Some(existing) = self.overlays.iter_mut().find(|o| o.id == spec.id) {
                        *existing = spec;
                    } else {
                        self.overlays.push(spec);
                    }
                    state_dirty = true;
                }
                ClientMessage::RemoveOverlay(id) => {
                    let is_locked = self
                        .overlays
                        .iter()
                        .find(|o| o.id == id)
                        .is_some_and(|o| o.transform.locked);
                    if !is_locked {
                        self.overlays.retain(|o| o.id != id);
                        self.local_window_targets.lock().unwrap().remove(&id);
                        if self.selected_overlay == Some(id) {
                            self.selected_overlay = None;
                        }
                        state_dirty = true;
                    }
                }
                ClientMessage::UploadImage {
                    overlay_id,
                    png_or_jpeg,
                } => {
                    let tx = self.pending_rgba_tx.clone();
                    std::thread::spawn(move || {
                        if let Ok(img) = image::load_from_memory(&png_or_jpeg) {
                            let rgba = img.to_rgba8();
                            let (w, h) = rgba.dimensions();
                            let _ = tx.send(PendingRgba {
                                overlay_id,
                                width: w,
                                height: h,
                                rgba: rgba.into_raw(),
                            });
                        }
                    });
                }
                ClientMessage::PushLiveFrame {
                    overlay_id,
                    jpeg_bytes,
                    ..
                } => {
                    let mut dec = zune_jpeg::JpegDecoder::new(jpeg_bytes.as_slice());
                    if let Ok(rgb) = dec.decode() {
                        if let Some(info) = dec.info() {
                            let w = info.width as u32;
                            let h = info.height as u32;
                            let rgba = rgb_to_rgba(&rgb);
                            let _ = self.pending_rgba_tx.send(PendingRgba {
                                overlay_id,
                                width: w,
                                height: h,
                                rgba,
                            });
                        }
                    }
                }
                ClientMessage::StartLocalWindowCapture { overlay_id, hwnd } => {
                    self.local_window_targets
                        .lock()
                        .unwrap()
                        .insert(overlay_id, hwnd);
                }
                ClientMessage::RefreshDevices => {
                    self.refresh_devices(event_loop);
                }
                ClientMessage::RefreshWindows => {
                    self.local_windows = enumerate_windows();
                    self.last_win_refresh = Instant::now();
                    state_dirty = true;
                }
            }
        }

        if hotkey_dirty {
            self.sync_hotkeys();
        }
        if projector_dirty {
            self.sync_projector_window(event_loop);
        }
        if state_dirty {
            self.push_state_now();
        }
    }

    fn add_text_overlay(&mut self) {
        let id = Uuid::new_v4();
        let spec = OverlaySpec {
            id,
            name: format!("Text {}", self.overlays.len() + 1),
            kind: OverlayKind::Text {
                content: "Live Overlay".to_string(),
                font_size: 36.0,
                text_color: [255, 255, 255, 255],
                bg_color: [14, 18, 28, 210],
                padding: 16.0,
                align: TextAlign::Auto,
            },
            transform: OverlayTransform {
                x: 0.08,
                y: 0.08,
                width: 0.34,
                height: 0.14,
                z_index: (self.overlays.len() as i32 + 1) * 10,
                ..Default::default()
            },
        };
        self.overlays.push(spec);
        self.selected_overlay = Some(id);
        self.push_state_now();
    }

    fn add_transcript_overlay(&mut self, text: String) {
        let id = Uuid::new_v4();
        let spec = OverlaySpec {
            id,
            name: format!("Transcript {}", self.overlays.len() + 1),
            kind: OverlayKind::Text {
                content: text,
                font_size: 32.0,
                text_color: [255, 255, 255, 255],
                bg_color: [11, 11, 12, 215],
                padding: 14.0,
                align: TextAlign::Auto,
            },
            transform: OverlayTransform {
                x: 0.10,
                y: 0.76,
                width: 0.80,
                height: 0.16,
                z_index: (self.overlays.len() as i32 + 1) * 10,
                ..Default::default()
            },
        };
        self.overlays.push(spec);
        self.selected_overlay = Some(id);
        self.push_state_now();
    }

    fn paste_clipboard_image(&mut self) {
        let Some(cb) = self.clipboard.as_mut() else {
            self.status_banner = "Clipboard unavailable".to_string();
            return;
        };
        match cb.get_image() {
            Ok(img) => {
                let id = Uuid::new_v4();
                let w = img.width as u32;
                let h = img.height as u32;
                let aspect = (h as f32 / w.max(1) as f32).clamp(0.15, 2.0);
                let box_w = 0.36f32;
                let box_h = (box_w * aspect * (16.0 / 9.0)).clamp(0.08, 0.7);
                let spec = OverlaySpec {
                    id,
                    name: format!("Clipboard ({w}x{h})"),
                    kind: OverlayKind::Image {
                        name: "Clipboard".into(),
                        width: w,
                        height: h,
                    },
                    transform: OverlayTransform {
                        x: 0.32,
                        y: 0.25,
                        width: box_w,
                        height: box_h,
                        z_index: (self.overlays.len() as i32 + 1) * 10,
                        ..Default::default()
                    },
                };
                self.overlays.push(spec);
                self.selected_overlay = Some(id);
                let _ = self.pending_rgba_tx.send(PendingRgba {
                    overlay_id: id,
                    width: w,
                    height: h,
                    rgba: img.bytes.into_owned(),
                });
                self.status_banner = format!("Pasted image ({w}x{h})");
                self.push_state_now();
            }
            Err(_) => {
                self.status_banner = "No image in clipboard".to_string();
            }
        }
    }

    fn load_image_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
            .pick_file()
        else {
            return;
        };
        match image::open(&path) {
            Ok(img) => {
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let id = Uuid::new_v4();
                let name = path
                    .file_name()
                    .and_then(|s| s.to_str())
                    .unwrap_or("Image")
                    .to_string();
                let aspect = (h as f32 / w.max(1) as f32).clamp(0.15, 2.0);
                let box_w = 0.32f32;
                let box_h = (box_w * aspect * (16.0 / 9.0)).clamp(0.08, 0.7);
                self.overlays.push(OverlaySpec {
                    id,
                    name: name.clone(),
                    kind: OverlayKind::Image {
                        name,
                        width: w,
                        height: h,
                    },
                    transform: OverlayTransform {
                        x: 0.1,
                        y: 0.15,
                        width: box_w,
                        height: box_h,
                        z_index: (self.overlays.len() as i32 + 1) * 10,
                        ..Default::default()
                    },
                });
                self.selected_overlay = Some(id);
                let _ = self.pending_rgba_tx.send(PendingRgba {
                    overlay_id: id,
                    width: w,
                    height: h,
                    rgba: rgba.into_raw(),
                });
                self.status_banner = format!("Loaded image ({w}x{h})");
                self.push_state_now();
            }
            Err(e) => {
                self.status_banner = format!("Failed to load image: {e}");
            }
        }
    }

    fn render_tick(&mut self, event_loop: &ActiveEventLoop) {
        // Resize dedicated physical-pixel local monitor target before borrowing compositor
        let target_size = (
            self.desired_monitor_size.0.clamp(320, 3840),
            self.desired_monitor_size.1.clamp(180, 2160),
        );
        if let (Some(device), Some(egui_renderer), Some(mon_id)) = (
            self.device.as_ref(),
            self.egui_renderer.as_mut(),
            self.local_monitor_egui_id,
        ) {
            let needs_resize = self
                .local_monitor
                .as_ref()
                .is_none_or(|m| m.width != target_size.0 || m.height != target_size.1);
            if needs_resize {
                let target = LocalMonitorTarget::new(
                    device,
                    self.surface_format,
                    target_size.0,
                    target_size.1,
                    self.monitor_srgb_view_supported,
                );
                egui_renderer.update_egui_texture_from_wgpu_texture(
                    device,
                    &target.egui_view,
                    wgpu::FilterMode::Nearest,
                    mon_id,
                );
                self.local_monitor = Some(target);
            }
        }

        let (Some(device), Some(queue), Some(compositor)) =
            (self.device.as_ref(), self.queue.as_ref(), self.compositor.as_mut())
        else {
            return;
        };

        // 1. Upload newest video capture frame
        if let Some(frame) = self.video_capture.take_latest_frame(self.last_video_seq) {
            self.last_video_seq = frame.sequence;
            self.frame_latency_ms = frame.captured_at.elapsed().as_secs_f32() * 1000.0;
            compositor.upload_video_frame(device, queue, &frame);
        }

        // 2. Upload pending overlay RGBA images / live window frames
        while let Ok(item) = self.pending_rgba_rx.try_recv() {
            compositor.upload_overlay_rgba(
                device,
                queue,
                item.overlay_id,
                item.width,
                item.height,
                &item.rgba,
            );
        }

        // 3. Re-rasterize changed text overlays and prune deleted textures
        compositor.sync_overlays(device, queue, &self.overlays);

        // 4. Render crisp physical-pixel local monitor target (Display 1 — applies Studio zoom/pan ONLY)
        if let Some(monitor) = self.local_monitor.as_ref() {
            let mut mon_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("local-monitor-encoder"),
            });
            compositor.render_to_view(
                queue,
                &mut mon_encoder,
                &monitor.view,
                (monitor.width, monitor.height),
                &self.overlays,
                !self.clean_feed_bypass,
                false,
                self.monitor_view.uv_rect(),
            );
            queue.submit(Some(mon_encoder.finish()));
        }

        // 5. Render Clean Fullscreen Projector (Display 2) — ZERO UI, ZERO zoom, lowest latency
        if let Some(pwin) = self.projector_win.as_ref() {
            match pwin.surface.get_current_texture() {
                Ok(output) => {
                    let view = output
                        .texture
                        .create_view(&wgpu::TextureViewDescriptor::default());
                    let mut enc = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("projector-encoder"),
                    });
                    compositor.render_to_view(
                        queue,
                        &mut enc,
                        &view,
                        (pwin.config.width, pwin.config.height),
                        &self.overlays,
                        !self.clean_feed_bypass,
                        true,
                        [0.0, 0.0, 1.0, 1.0],
                    );
                    queue.submit(Some(enc.finish()));
                    output.present();
                }
                Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                    pwin.surface.configure(device, &pwin.config);
                }
                Err(e) => warn!("Projector surface error: {e}"),
            }
        }

        // 6. Render offscreen 720p preview readback ONLY when a remote operator is connected
        if let Some(preview) = self.preview_readback.as_mut() {
            if self.server.connected_operators() > 0
                && self.last_preview_push.elapsed() >= Duration::from_millis(40)
            {
                let mut preview_encoder =
                    device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                        label: Some("preview-encoder"),
                    });
                compositor.render_to_view(
                    queue,
                    &mut preview_encoder,
                    &preview.view,
                    (preview.width, preview.height),
                    &self.overlays,
                    !self.clean_feed_bypass,
                    false,
                    [0.0, 0.0, 1.0, 1.0],
                );
                preview.enqueue_copy(&mut preview_encoder);
                queue.submit(Some(preview_encoder.finish()));
                self.last_preview_push = Instant::now();
            }

            // Non-blocking readback of previous preview frame -> JPEG encoder thread
            if let Some(rgb) = preview.try_take_rgb(device) {
                let _ = self.jpeg_job_tx.try_send(PreviewJpegJob {
                    width: preview.width,
                    height: preview.height,
                    rgb,
                });
            }
        }
        while let Ok((w, h, jpeg)) = self.encoded_preview_rx.try_recv() {
            self.server.publish_preview(w, h, now_ms(), jpeg);
        }

        // 6b. Full Background Recording GPU readback (~30 fps, composited video + overlays, never zoomed)
        if self.full_recorder.is_recording() {
            let cap = self.video_capture.telemetry();
            let rec_w = if cap.width >= 640 {
                (cap.width & !1).clamp(640, 1920)
            } else {
                1920
            };
            let rec_h = if cap.height >= 360 {
                (cap.height & !1).clamp(360, 1080)
            } else {
                1080
            };
            let need_new_rb = self
                .full_record_readback
                .as_ref()
                .is_none_or(|rb| rb.width != rec_w || rb.height != rec_h);
            if need_new_rb {
                self.full_record_readback =
                    Some(PreviewReadback::new(device, self.surface_format, rec_w, rec_h));
            }
            if let Some(rb) = self.full_record_readback.as_mut() {
                if self.last_full_record_push.elapsed() >= Duration::from_millis(33) {
                    let mut full_enc =
                        device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("full-record-encoder"),
                        });
                    compositor.render_to_view(
                        queue,
                        &mut full_enc,
                        &rb.view,
                        (rb.width, rb.height),
                        &self.overlays,
                        !self.clean_feed_bypass,
                        false,
                        [0.0, 0.0, 1.0, 1.0],
                    );
                    rb.enqueue_copy(&mut full_enc);
                    queue.submit(Some(full_enc.finish()));
                    self.last_full_record_push = Instant::now();
                }
                if let Some((w, h, is_bgra, pixels)) = rb.try_take_pixels(device) {
                    self.full_recorder.push_frame(CompositedFrame {
                        width: w,
                        height: h,
                        is_bgra,
                        pixels,
                        captured_at: Instant::now(),
                    });
                }
            }
        } else if self.full_record_readback.is_some() {
            self.full_record_readback = None;
        }

        // 7. Render Display 1 Control UI (egui)
        self.render_control_window(event_loop);

        // 7. FPS & periodic telemetry state broadcast
        self.render_frames += 1;
        let elapsed = self.fps_timer.elapsed();
        if elapsed >= Duration::from_millis(500) {
            self.render_fps = self.render_frames as f32 / elapsed.as_secs_f32();
            self.render_frames = 0;
            self.fps_timer = Instant::now();
        }
        if self.last_state_push.elapsed() >= Duration::from_millis(300) {
            self.push_state_now();
        }
        self.last_render_time = Instant::now();
    }

    fn render_control_window(&mut self, event_loop: &ActiveEventLoop) {
        let (Some(device), Some(queue)) = (self.device.clone(), self.queue.clone()) else {
            return;
        };
        let Some(cwin) = self.control_win.take() else {
            return;
        };
        if cwin.config.width == 0 || cwin.config.height == 0 {
            self.control_win = Some(cwin);
            return;
        }
        let (Some(mut egui_state), Some(mut egui_renderer)) =
            (self.egui_state.take(), self.egui_renderer.take())
        else {
            self.control_win = Some(cwin);
            return;
        };

        let output = match cwin.surface.get_current_texture() {
            Ok(o) => o,
            Err(wgpu::SurfaceError::Lost | wgpu::SurfaceError::Outdated) => {
                cwin.surface.configure(&device, &cwin.config);
                self.control_win = Some(cwin);
                self.egui_state = Some(egui_state);
                self.egui_renderer = Some(egui_renderer);
                return;
            }
            Err(_) => {
                self.control_win = Some(cwin);
                self.egui_state = Some(egui_state);
                self.egui_renderer = Some(egui_renderer);
                return;
            }
        };

        let raw_input = egui_state.take_egui_input(&cwin.window);
        let mut need_projector_sync = false;
        let mut need_cursor_shield_sync = false;
        let mut need_state_push = false;
        let mut need_hotkey_sync = false;
        let mut need_config_save = false;
        let mut need_config_save_debounced = false;
        let mut need_refresh = false;
        let mut need_refresh_windows = false;
        let mut need_add_text = false;
        let mut need_paste_img = false;
        let mut need_load_img = false;
        let mut need_toggle_record = false;
        let mut need_toggle_full_record = false;
        let mut need_browse_whisper_model = false;
        let mut pending_whisper_cfg: Option<(String, Option<String>, String, bool, bool)> = None;
        let mut pending_transcript_overlay: Option<String> = None;
        let mut pending_record_audio_in: Option<Option<String>> = None;
        let mut pending_auto_full_record: Option<bool> = None;
        let mut need_take_screenshot = false;
        let mut need_open_screenshots_folder = false;
        let mut pending_copy_screenshot: Option<Uuid> = None;
        let mut pending_overlay_screenshot: Option<Uuid> = None;
        let mut need_clear_screenshots = false;
        let mut pending_settings_action: Option<SettingsUiAction> = None;

        let cf_hk_label = self
            .node_config
            .clean_feed_hotkey
            .as_ref()
            .map(|b| b.display_label())
            .unwrap_or_default();
        let tb_hk_label = self
            .node_config
            .talkback_hotkey
            .as_ref()
            .map(|b| b.display_label())
            .unwrap_or_default();
        let hr_hk_label = self
            .node_config
            .hot_record_hotkey
            .as_ref()
            .map(|b| b.display_label())
            .unwrap_or_default();

        let hr_state = self.build_hot_record_state();
        let rec_in_cur = self.audio_engine.record_input();
        let upd_status = self.updater.status();
        let has_update_badge = matches!(
            upd_status,
            UpdateStatus::UpdateAvailable(_) | UpdateStatus::ReadyToRestart { .. }
        );

        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            // Capture hotkey binding when recording mode is active
            if let Some(slot) = self.recording_hotkey {
                if let Some(captured) = capture_egui_hotkey(ctx) {
                    if let Some(binding) = captured {
                        match slot {
                            HotkeySlot::CleanFeed => {
                                self.node_config.clean_feed_hotkey = Some(binding);
                            }
                            HotkeySlot::Talkback => {
                                self.node_config.talkback_hotkey = Some(binding);
                            }
                            HotkeySlot::HotRecord => {
                                self.node_config.hot_record_hotkey = Some(binding);
                            }
                        }
                        need_config_save = true;
                    }
                    self.recording_hotkey = None;
                    need_hotkey_sync = true;
                }
            } else if !ctx.wants_keyboard_input() && !self.settings_open {
                // Global in-app keyboard shortcuts (when not typing or recording a hotkey)
                if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V)) {
                    need_paste_img = true;
                }
                if ctx.input(|i| i.key_pressed(egui::Key::B)) {
                    self.clean_feed_bypass = !self.clean_feed_bypass;
                    need_state_push = true;
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Num0)) {
                    self.monitor_view.reset();
                }
                if ctx.input(|i| i.key_pressed(egui::Key::H)) {
                    if let Some(sel_id) = self.selected_overlay {
                        if let Some(ov) = self.overlays.iter_mut().find(|o| o.id == sel_id) {
                            ov.transform.visible = !ov.transform.visible;
                            need_state_push = true;
                        }
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::L)) {
                    if let Some(sel_id) = self.selected_overlay {
                        if let Some(ov) = self.overlays.iter_mut().find(|o| o.id == sel_id) {
                            ov.transform.locked = !ov.transform.locked;
                            need_state_push = true;
                        }
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
                    if let Some(sel_id) = self.selected_overlay {
                        let is_locked = self
                            .overlays
                            .iter()
                            .find(|o| o.id == sel_id)
                            .is_some_and(|o| o.transform.locked);
                        if is_locked {
                            self.status_banner =
                                "Overlay is locked — unlock it (L) before deleting".into();
                        } else {
                            self.selected_overlay = None;
                            self.overlays.retain(|o| o.id != sel_id);
                            self.local_window_targets.lock().unwrap().remove(&sel_id);
                            need_state_push = true;
                        }
                    }
                }
            }

            let cap_tel = self.video_capture.telemetry();

            // Top Chrome Bar (48px, Graphite #141415)
            let top_resp = egui::TopBottomPanel::top("top_bar")
                .exact_height(48.0)
                .frame(top_bar_frame())
                .show(ctx, |ui| {
                    ui.horizontal_centered(|ui| {
                        ui.spacing_mut().item_spacing.x = 10.0;
                        ui.label(
                            egui::RichText::new("Studio Node")
                                .color(TEXT_PRIMARY)
                                .size(15.0)
                                .strong(),
                        );

                        let (tally_state, tally_text) = if self.clean_feed_bypass {
                            (TallyState::Alert, "Clean feed active")
                        } else if cap_tel.signal_locked {
                            (TallyState::Live, "Signal locked")
                        } else {
                            (TallyState::Standby, "Waiting for signal")
                        };
                        tally_badge(ui, tally_state, tally_text);

                        ui.with_layout(
                            egui::Layout::right_to_left(egui::Align::Center),
                            |ui| {
                                ui.spacing_mut().item_spacing.x = 8.0;
                                if settings_top_button(ui, has_update_badge).clicked() {
                                    self.settings_open = !self.settings_open;
                                    if self.settings_open {
                                        self.settings_paths_draft =
                                            self.node_config.storage_paths.clone();
                                        self.config_backups = NodeConfig::list_backups();
                                        self.config_backup_status.clear();
                                    }
                                }
                                if bypass_button(ui, self.clean_feed_bypass, &cf_hk_label).clicked()
                                {
                                    self.clean_feed_bypass = !self.clean_feed_bypass;
                                    need_state_push = true;
                                }
                                if hot_record_top_button(
                                    ui,
                                    self.hot_recorder.is_recording(),
                                    self.hot_recorder.elapsed_secs(),
                                    &hr_hk_label,
                                )
                                .clicked()
                                {
                                    need_toggle_record = true;
                                }
                                if full_record_top_button(
                                    ui,
                                    self.full_recorder.is_recording(),
                                    self.full_recorder.elapsed_secs(),
                                )
                                .clicked()
                                {
                                    need_toggle_full_record = true;
                                }
                                if screenshot_top_button(ui).clicked() {
                                    need_take_screenshot = true;
                                }

                                bar_divider(ui);

                                let ops = self.server.connected_operators();
                                let op_state = if ops > 0 {
                                    TallyState::Live
                                } else {
                                    TallyState::Offline
                                };
                                let op_label = if ops == 1 {
                                    "1 op".to_string()
                                } else {
                                    format!("{ops} ops")
                                };
                                tally_badge(ui, op_state, &op_label);

                                if secondary_button(ui, "Copy token")
                                    .on_hover_text(format!("Token: {}", self.token))
                                    .clicked()
                                {
                                    ctx.copy_text(self.token.clone());
                                    self.status_banner = "Copied auth token to clipboard".into();
                                }

                                let ip = self
                                    .local_ips
                                    .first()
                                    .map(|s| s.as_str())
                                    .unwrap_or("127.0.0.1");
                                let endpoint = format!("{ip}:{}", self.port);
                                if secondary_button(ui, &endpoint)
                                    .on_hover_text("Click to copy LAN server address")
                                    .clicked()
                                {
                                    ctx.copy_text(endpoint.clone());
                                    self.status_banner = format!("Copied {endpoint}");
                                }
                            },
                        );
                    });
                });
            paint_bottom_hairline(ctx, top_resp.response.rect);

            // Left Sidebar: Overlays & Inspector (284px)
            let left_resp = egui::SidePanel::left("overlays_panel")
                .exact_width(284.0)
                .resizable(false)
                .frame(left_sidebar_frame())
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        let overlay_count = self.overlays.len();
                        section_card(
                            ui,
                            "Overlays",
                            |ui| {
                                ui.label(
                                    egui::RichText::new(format!("{overlay_count}"))
                                        .font(egui::FontId::monospace(11.5))
                                        .color(TEXT_MUTED),
                                );
                            },
                            |ui| {
                                match equal_action_row(ui, &["+ Text", "+ Paste", "+ File"]) {
                                    Some(0) => need_add_text = true,
                                    Some(1) => need_paste_img = true,
                                    Some(2) => need_load_img = true,
                                    _ => {}
                                }

                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    let row_w = ui.available_width();
                                    let btn_w = 72.0_f32;
                                    let gap = 6.0_f32;
                                    ui.spacing_mut().item_spacing.x = gap;
                                    let combo_w = (row_w - btn_w - gap).max(100.0);
                                    let cb = studio_combo_box(
                                        ui,
                                        "local_win_add",
                                        "Add local window...",
                                        combo_w,
                                        |ui| {
                                            if self.local_windows.is_empty() {
                                                ui.label(
                                                    egui::RichText::new("No open windows found")
                                                        .color(TEXT_MUTED)
                                                        .size(11.5),
                                                );
                                            }
                                            for win in &self.local_windows {
                                                let label = truncate_label(&win.title, 34);
                                                ui.push_id(win.hwnd, |ui| {
                                                    if combo_selectable_item(
                                                        ui,
                                                        false,
                                                        rtl::ui_rich_text(
                                                            &label,
                                                            12.0,
                                                            TEXT_PRIMARY,
                                                        ),
                                                        Some(win.title.as_str()),
                                                    )
                                                    .clicked()
                                                    {
                                                        let id = Uuid::new_v4();
                                                        let spec = OverlaySpec {
                                                            id,
                                                            name: truncate_label(&win.title, 26),
                                                            kind: OverlayKind::LiveWindow {
                                                                source_label: win.title.clone(),
                                                                origin: WindowOrigin::LocalNode,
                                                            },
                                                            transform: OverlayTransform {
                                                                x: 0.12,
                                                                y: 0.12,
                                                                width: 0.42,
                                                                height: 0.42,
                                                                z_index: (self.overlays.len() as i32
                                                                    + 1)
                                                                    * 10,
                                                                ..Default::default()
                                                            },
                                                        };
                                                        self.overlays.push(spec);
                                                        self.local_window_targets
                                                            .lock()
                                                            .unwrap()
                                                            .insert(id, win.hwnd);
                                                        self.selected_overlay = Some(id);
                                                        need_state_push = true;
                                                    }
                                                });
                                            }
                                        },
                                    );
                                    let is_open = cb.inner.is_some();
                                    if (!is_open
                                        && cb.response.hovered()
                                        && self.last_win_refresh.elapsed()
                                            >= Duration::from_millis(1000))
                                        || (is_open
                                            && !self.win_combo_was_open
                                            && self.last_win_refresh.elapsed()
                                                >= Duration::from_millis(400))
                                    {
                                        need_refresh_windows = true;
                                    }
                                    self.win_combo_was_open = is_open;
                                    if ui
                                        .add_sized(
                                            egui::vec2(btn_w, 26.0),
                                            egui::Button::new(
                                                egui::RichText::new("Refresh")
                                                    .color(TEXT_PRIMARY)
                                                    .size(12.0),
                                            )
                                            .fill(studio_ui::theme::BG_RAISED)
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                studio_ui::theme::HAIRLINE_STRONG,
                                            ))
                                            .corner_radius(egui::CornerRadius::same(
                                                studio_ui::theme::RADIUS_CONTROL,
                                            )),
                                        )
                                        .on_hover_text("Refresh open windows")
                                        .clicked()
                                    {
                                        need_refresh_windows = true;
                                    }
                                });

                                ui.add_space(6.0);
                                if self.overlays.is_empty() {
                                    ui.label(
                                        egui::RichText::new(
                                            "No active layers. Add text, paste an image, or pick a window.",
                                        )
                                        .color(TEXT_MUTED)
                                        .size(12.0),
                                    );
                                } else {
                                    let mut remove_id = None;
                                    ui.spacing_mut().item_spacing.y = 4.0;
                                    for ov in &mut self.overlays {
                                        let selected = self.selected_overlay == Some(ov.id);
                                        match layer_row(
                                            ui,
                                            ov.id,
                                            &ov.name,
                                            overlay_kind_tag(&ov.kind),
                                            ov.transform.visible,
                                            ov.transform.locked,
                                            selected,
                                        ) {
                                            LayerRowAction::Select => {
                                                self.selected_overlay = Some(ov.id);
                                            }
                                            LayerRowAction::ToggleVisible => {
                                                ov.transform.visible = !ov.transform.visible;
                                                need_state_push = true;
                                            }
                                            LayerRowAction::ToggleLock => {
                                                ov.transform.locked = !ov.transform.locked;
                                                need_state_push = true;
                                            }
                                            LayerRowAction::Delete => {
                                                if !ov.transform.locked {
                                                    remove_id = Some(ov.id);
                                                }
                                            }
                                            LayerRowAction::None => {}
                                        }
                                    }
                                    if let Some(id) = remove_id {
                                        self.overlays.retain(|o| o.id != id);
                                        self.local_window_targets.lock().unwrap().remove(&id);
                                        if self.selected_overlay == Some(id) {
                                            self.selected_overlay = None;
                                        }
                                        need_state_push = true;
                                    }
                                }
                            },
                        );

                        if let Some(sel_id) = self.selected_overlay {
                            if let Some(ov) = self.overlays.iter_mut().find(|o| o.id == sel_id) {
                                ui.add_space(10.0);
                                let z = ov.transform.z_index;
                                section_card(
                                    ui,
                                    "Inspector",
                                    |ui| {
                                        ui.label(
                                            egui::RichText::new(format!("Z {z}"))
                                                .font(egui::FontId::monospace(11.0))
                                                .color(TEXT_MUTED),
                                        );
                                    },
                                    |ui| {
                                        if overlay_inspector(ui, ov) {
                                            need_state_push = true;
                                        }
                                    },
                                );
                            }
                        }
                    });
                });

            paint_right_hairline(ctx, left_resp.response.rect);

            // Right Sidebar: Video Input, Audio Mixer, Display 2 Projector (284px)
            let right_resp = egui::SidePanel::right("io_panel")
                .exact_width(284.0)
                .resizable(false)
                .frame(right_sidebar_frame())
                .show(ctx, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        section_card(
                            ui,
                            "Video input",
                            |ui| {
                                if secondary_button(ui, "Refresh").clicked() {
                                    need_refresh = true;
                                }
                            },
                            |ui| {
                                let active_vid = self.video_capture.active_device();
                                let active_vid_name = self
                                    .video_devices
                                    .iter()
                                    .find(|d| d.id == active_vid)
                                    .map(|d| d.name.as_str())
                                    .unwrap_or("Select device...");
                                studio_combo_box(
                                    ui,
                                    "video_dev",
                                    active_vid_name,
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        for d in &self.video_devices {
                                            if combo_selectable_item(
                                                ui,
                                                d.id == active_vid,
                                                &d.name,
                                                Some(d.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                self.video_capture.select_device(d.id.clone());
                                                self.node_config.video_device = Some(d.id.clone());
                                                need_config_save = true;
                                                need_state_push = true;
                                            }
                                        }
                                    },
                                );
                            },
                        );

                        ui.add_space(10.0);

                        let mut in_sel = self.audio_engine.active_input();
                        let mut out_sel = self.audio_engine.active_output();
                        let mut passthrough = self.audio_engine.passthrough();
                        let mut gain = self.audio_engine.gain();
                        let mut muted = self.audio_engine.muted();
                        let mut mon_out = self.audio_engine.monitor_output();
                        let mut mon_enabled = self.audio_engine.monitor_enabled();
                        let mut mon_gain = self.audio_engine.monitor_gain();
                        let mut mon_muted = self.audio_engine.monitor_muted();
                        let mut audio_changed = false;
                        let mut audio_slider_changed = false;
                        let peak = self.audio_engine.peak_level().clamp(0.0, 1.0);

                        section_card(
                            ui,
                            "Audio mixer",
                            |_ui| {},
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(
                                    egui::RichText::new("System 1 input (Capture)")
                                        .color(TEXT_MUTED)
                                        .size(11.5),
                                );
                                studio_combo_box(
                                    ui,
                                    "audio_in",
                                    in_sel.as_deref().unwrap_or("None").to_owned(),
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        if combo_selectable_item(ui, in_sel.is_none(), "None", None)
                                            .clicked()
                                        {
                                            in_sel = None;
                                            audio_changed = true;
                                        }
                                        for d in &self.audio_inputs {
                                            if combo_selectable_item(
                                                ui,
                                                in_sel.as_deref() == Some(&d.name),
                                                &d.name,
                                                Some(d.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                in_sel = Some(d.name.clone());
                                                audio_changed = true;
                                            }
                                        }
                                    },
                                );
                                ui.add_space(2.0);
                                vu_meter(ui, peak);

                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(2.0);

                                // User 1 Headphones (Direct passthrough + optional talkback mix)
                                ui.label(
                                    egui::RichText::new("User 1 headphones (Direct)")
                                        .color(TEXT_SECONDARY)
                                        .size(11.5)
                                        .strong(),
                                );
                                ui.horizontal(|ui| {
                                    if ui.checkbox(&mut passthrough, "Send to User 1").changed() {
                                        audio_changed = true;
                                    }
                                    if ui.checkbox(&mut muted, "Mute").changed() {
                                        audio_changed = true;
                                    }
                                });
                                studio_combo_box(
                                    ui,
                                    "audio_out",
                                    out_sel.as_deref().unwrap_or("System default").to_owned(),
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        if combo_selectable_item(
                                            ui,
                                            out_sel.is_none(),
                                            "System default",
                                            None,
                                        )
                                        .clicked()
                                        {
                                            out_sel = None;
                                            audio_changed = true;
                                        }
                                        for d in &self.audio_outputs {
                                            if combo_selectable_item(
                                                ui,
                                                out_sel.as_deref() == Some(&d.name),
                                                &d.name,
                                                Some(d.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                out_sel = Some(d.name.clone());
                                                audio_changed = true;
                                            }
                                        }
                                    },
                                );
                                if ui
                                    .add(
                                        egui::Slider::new(&mut gain, 0.0..=2.0)
                                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                            .text("Gain"),
                                    )
                                    .changed()
                                {
                                    audio_slider_changed = true;
                                }

                                ui.add_space(4.0);
                                ui.separator();
                                ui.add_space(2.0);

                                // Studio Monitor (System 2) — System 1 capture ONLY (never talkback)
                                ui.label(
                                    egui::RichText::new("Studio monitor (System 2)")
                                        .color(TEXT_SECONDARY)
                                        .size(11.5)
                                        .strong(),
                                );
                                ui.horizontal(|ui| {
                                    if ui
                                        .checkbox(&mut mon_enabled, "Monitor on System 2")
                                        .changed()
                                    {
                                        audio_changed = true;
                                    }
                                    if ui.checkbox(&mut mon_muted, "Mute").changed() {
                                        audio_changed = true;
                                    }
                                });
                                studio_combo_box(
                                    ui,
                                    "mon_audio_out",
                                    mon_out.as_deref().unwrap_or("System default").to_owned(),
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        if combo_selectable_item(
                                            ui,
                                            mon_out.is_none(),
                                            "System default",
                                            None,
                                        )
                                        .clicked()
                                        {
                                            mon_out = None;
                                            audio_changed = true;
                                        }
                                        for d in &self.audio_outputs {
                                            if combo_selectable_item(
                                                ui,
                                                mon_out.as_deref() == Some(&d.name),
                                                &d.name,
                                                Some(d.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                mon_out = Some(d.name.clone());
                                                audio_changed = true;
                                            }
                                        }
                                    },
                                );
                                if ui
                                    .add(
                                        egui::Slider::new(&mut mon_gain, 0.0..=2.0)
                                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                            .text("Gain"),
                                    )
                                    .changed()
                                {
                                    audio_slider_changed = true;
                                }
                                if passthrough
                                    && mon_enabled
                                    && outputs_resolve_same(
                                        out_sel.as_deref(),
                                        mon_out.as_deref(),
                                        &self.audio_outputs,
                                    )
                                {
                                    ui.label(
                                        egui::RichText::new(
                                            "Same output as User 1 — duplicate stream skipped to prevent echo",
                                        )
                                        .color(WARN_AMBER)
                                        .size(10.5),
                                    );
                                }
                            },
                        );

                        if audio_changed || audio_slider_changed {
                            self.audio_engine.configure(
                                in_sel.clone(),
                                out_sel.clone(),
                                passthrough,
                                gain,
                                muted,
                                mon_out.clone(),
                                mon_enabled,
                                mon_gain,
                                mon_muted,
                            );
                            self.node_config.audio_input = in_sel;
                            self.node_config.audio_output = out_sel;
                            self.node_config.audio_passthrough = passthrough;
                            self.node_config.audio_gain = gain;
                            self.node_config.audio_muted = muted;
                            self.node_config.monitor_output = mon_out;
                            self.node_config.monitor_enabled = mon_enabled;
                            self.node_config.monitor_gain = mon_gain;
                            self.node_config.monitor_muted = mon_muted;
                            if audio_changed {
                                need_config_save = true;
                            } else {
                                need_config_save_debounced = true;
                            }
                            need_state_push = true;
                        }

                        ui.add_space(10.0);

                        // Talkback (One-way: System 2 mic -> User 1 headphones)
                        let mut tb_in = self.audio_engine.talkback_input();
                        let mut tb_out = self.audio_engine.talkback_output();
                        let mut tb_enabled = self.audio_engine.talkback_enabled();
                        let mut tb_ptt = self.audio_engine.talkback_push_to_talk();
                        let tb_live = self.audio_engine.talkback_live();
                        let mut tb_gain = self.audio_engine.talkback_gain();
                        let mut tb_duck = self.audio_engine.talkback_ducking();
                        let tb_peak = self.audio_engine.talkback_peak_level().clamp(0.0, 1.0);
                        let mut tb_changed = false;
                        let mut tb_slider_changed = false;
                        let mut tb_ptt_mode_changed = false;
                        let mut new_ui_ptt = self.ui_ptt_held;

                        let tb_badge = if tb_live {
                            (TallyState::Live, "Live")
                        } else if tb_in.is_some() && !tb_ptt && tb_enabled {
                            (TallyState::Standby, "Armed")
                        } else {
                            (TallyState::Offline, "Off")
                        };
                        section_card(
                            ui,
                            "Talkback (Mic → User 1)",
                            |ui| {
                                tally_badge(ui, tb_badge.0, tb_badge.1);
                            },
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                ui.label(
                                    egui::RichText::new("Microphone (Input)")
                                        .color(TEXT_MUTED)
                                        .size(11.5),
                                );
                                studio_combo_box(
                                    ui,
                                    "tb_mic_in",
                                    tb_in.as_deref().unwrap_or("None").to_owned(),
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        if combo_selectable_item(ui, tb_in.is_none(), "None", None)
                                            .clicked()
                                        {
                                            tb_in = None;
                                            tb_enabled = false;
                                            tb_changed = true;
                                        }
                                        for d in &self.audio_inputs {
                                            if combo_selectable_item(
                                                ui,
                                                tb_in.as_deref() == Some(&d.name),
                                                &d.name,
                                                Some(d.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                tb_in = Some(d.name.clone());
                                                tb_changed = true;
                                            }
                                        }
                                    },
                                );

                                ui.label(
                                    egui::RichText::new("Playback (Output)")
                                        .color(TEXT_MUTED)
                                        .size(11.5),
                                );
                                studio_combo_box(
                                    ui,
                                    "tb_out",
                                    tb_out
                                        .as_deref()
                                        .unwrap_or("Same as User 1 headphones")
                                        .to_owned(),
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        if combo_selectable_item(
                                            ui,
                                            tb_out.is_none(),
                                            "Same as User 1 headphones",
                                            None,
                                        )
                                        .clicked()
                                        {
                                            tb_out = None;
                                            tb_changed = true;
                                        }
                                        for d in &self.audio_outputs {
                                            if combo_selectable_item(
                                                ui,
                                                tb_out.as_deref() == Some(&d.name),
                                                &d.name,
                                                Some(d.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                tb_out = Some(d.name.clone());
                                                tb_changed = true;
                                            }
                                        }
                                    },
                                );

                                if ui.checkbox(&mut tb_ptt, "Push-to-talk (hold)").changed() {
                                    tb_changed = true;
                                    tb_ptt_mode_changed = true;
                                }

                                ui.add_space(2.0);
                                let full_w = ui.available_width();
                                let (clicked_toggle, held_ptt) = talkback_button(
                                    ui,
                                    tb_live,
                                    tb_ptt,
                                    tb_enabled,
                                    &tb_hk_label,
                                    full_w,
                                );
                                if clicked_toggle {
                                    tb_enabled = !tb_enabled;
                                    tb_changed = true;
                                }
                                new_ui_ptt = held_ptt;

                                if ui
                                    .add(
                                        egui::Slider::new(&mut tb_gain, 0.0..=2.0)
                                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                            .text("Gain"),
                                    )
                                    .changed()
                                {
                                    tb_slider_changed = true;
                                }
                                if ui
                                    .add(
                                        egui::Slider::new(&mut tb_duck, 0.0..=1.0)
                                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                            .text("Ducking"),
                                    )
                                    .changed()
                                {
                                    tb_slider_changed = true;
                                }
                                ui.add_space(2.0);
                                vu_meter(ui, tb_peak);
                                if tb_in.is_some() {
                                    ui.label(
                                        egui::RichText::new("One-way: no return audio to mic")
                                            .color(TEXT_MUTED)
                                            .size(10.5),
                                    );
                                }
                            },
                        );

                        if tb_changed || tb_slider_changed {
                            self.audio_engine.configure_talkback(
                                tb_in.clone(),
                                tb_out.clone(),
                                tb_enabled,
                                tb_ptt,
                                tb_gain,
                                tb_duck,
                            );
                            if !tb_ptt || tb_in.is_none() {
                                new_ui_ptt = false;
                                self.hotkey_ptt_held = false;
                                self.remote_ptt_held = false;
                            }
                            self.node_config.talkback_input = tb_in;
                            self.node_config.talkback_output = tb_out;
                            self.node_config.talkback_enabled = tb_enabled;
                            self.node_config.talkback_push_to_talk = tb_ptt;
                            self.node_config.talkback_gain = tb_gain;
                            self.node_config.talkback_ducking = tb_duck;
                            if tb_changed {
                                need_config_save = true;
                            } else {
                                need_config_save_debounced = true;
                            }
                            if tb_ptt_mode_changed {
                                need_hotkey_sync = true;
                            }
                            need_state_push = true;
                        }
                        if new_ui_ptt != self.ui_ptt_held {
                            self.ui_ptt_held = new_ui_ptt;
                            self.audio_engine.set_talkback_ptt(
                                self.ui_ptt_held || self.hotkey_ptt_held || self.remote_ptt_held,
                            );
                            need_state_push = true;
                        }

                        ui.add_space(10.0);

                        let proj_was_on = self.projector_enabled;
                        section_card(
                            ui,
                            "Display 2 projector",
                            |ui| {
                                let st = if proj_was_on {
                                    (TallyState::Live, "Open")
                                } else {
                                    (TallyState::Offline, "Closed")
                                };
                                tally_badge(ui, st.0, st.1);
                            },
                            |ui| {
                                let mon_label = self
                                    .monitors
                                    .get(self.projector_monitor_index)
                                    .map(|m| m.name.as_str())
                                    .unwrap_or("No monitor");
                                studio_combo_box(
                                    ui,
                                    "projector_mon",
                                    mon_label,
                                    (ui.available_width() - 2.0).max(120.0),
                                    |ui| {
                                        for m in &self.monitors {
                                            if combo_selectable_item(
                                                ui,
                                                self.projector_monitor_index == m.index,
                                                &m.name,
                                                Some(m.name.as_str()),
                                            )
                                            .clicked()
                                            {
                                                self.projector_monitor_index = m.index;
                                                self.preferred_projector_monitor = Some(m.index);
                                                self.node_config.preferred_projector_monitor =
                                                    Some(m.index);
                                                need_config_save = true;
                                                need_projector_sync = true;
                                                need_cursor_shield_sync = true;
                                                need_state_push = true;
                                            }
                                        }
                                    },
                                );
                                if ui
                                    .checkbox(&mut self.projector_topmost, "Always on top")
                                    .changed()
                                {
                                    self.node_config.projector_topmost = self.projector_topmost;
                                    need_config_save = true;
                                    need_projector_sync = true;
                                    need_state_push = true;
                                }
                                if ui
                                    .checkbox(&mut self.auto_projector, "Auto-open on launch")
                                    .changed()
                                {
                                    self.node_config.auto_projector = self.auto_projector;
                                    need_config_save = true;
                                    need_state_push = true;
                                }
                                if ui
                                    .checkbox(
                                        &mut self.confine_cursor_to_primary,
                                        "Hide S2 cursor on Display 2",
                                    )
                                    .on_hover_text(
                                        "Keeps System 2's mouse cursor off the monitor sent to System 1 (works globally)",
                                    )
                                    .changed()
                                {
                                    self.node_config.hide_cursor_on_display2 =
                                        self.confine_cursor_to_primary;
                                    need_config_save = true;
                                    need_cursor_shield_sync = true;
                                    if self.projector_enabled {
                                        need_projector_sync = true;
                                    }
                                    need_state_push = true;
                                }
                                if self.confine_cursor_to_primary && self.monitors.len() < 2 {
                                    ui.label(
                                        egui::RichText::new(
                                            "Connect a 2nd monitor on System 2 to shield cursor",
                                        )
                                        .color(TEXT_MUTED)
                                        .size(10.5),
                                    );
                                }
                                ui.add_space(6.0);
                                let full_w = ui.available_width();
                                let btn_label = if self.projector_enabled {
                                    "Close projector"
                                } else {
                                    "Open clean projector"
                                };
                                if self.projector_enabled {
                                    if secondary_button_full(ui, btn_label, full_w).clicked() {
                                        self.projector_enabled = false;
                                        need_projector_sync = true;
                                        need_state_push = true;
                                    }
                                } else if primary_button(ui, btn_label, Some(full_w)).clicked() {
                                    self.projector_enabled = true;
                                    need_projector_sync = true;
                                    need_state_push = true;
                                }
                            },
                        );

                        ui.add_space(10.0);

                        // Recording (Full Background + Hot Raw) & Offline Whisper Large
                        match hot_record_whisper_card(
                            ui,
                            &hr_state,
                            &self.audio_inputs,
                            rec_in_cur.as_deref(),
                            &hr_hk_label,
                            true,
                        ) {
                            HotRecordUiAction::None => {}
                            HotRecordUiAction::ToggleRecord => {
                                need_toggle_record = true;
                            }
                            HotRecordUiAction::ToggleFullRecord => {
                                need_toggle_full_record = true;
                            }
                            HotRecordUiAction::SetAutoFullRecord(auto) => {
                                pending_auto_full_record = Some(auto);
                            }
                            HotRecordUiAction::SetRecordAudioInput(val) => {
                                pending_record_audio_in = Some(val);
                            }
                            HotRecordUiAction::UpdateConfig {
                                model_id,
                                custom_model_path,
                                language,
                                use_cuda,
                                auto_transcribe,
                            } => {
                                pending_whisper_cfg = Some((
                                    model_id,
                                    custom_model_path,
                                    language,
                                    use_cuda,
                                    auto_transcribe,
                                ));
                            }
                            HotRecordUiAction::DownloadModel(id) => {
                                self.whisper.download_model(id);
                                need_state_push = true;
                            }
                            HotRecordUiAction::DownloadRuntime { cuda } => {
                                self.whisper.download_runtime(cuda);
                                need_state_push = true;
                            }
                            HotRecordUiAction::BrowseLocalModel => {
                                need_browse_whisper_model = true;
                            }
                            HotRecordUiAction::CopyText(text) => {
                                ctx.copy_text(text);
                                self.status_banner = "Copied transcript to clipboard".into();
                            }
                            HotRecordUiAction::AddTextOverlay(text) => {
                                pending_transcript_overlay = Some(text);
                            }
                            HotRecordUiAction::ClearHistory => {
                                self.whisper.clear_history();
                                need_state_push = true;
                            }
                        }

                        ui.add_space(10.0);

                        // Clean capture-card Screenshots (no overlays)
                        let shot_thumb = self
                            .latest_screenshot_tex
                            .as_ref()
                            .map(|(t, w, h)| (t.id(), *w, *h));
                        match screenshots_card(ui, &self.screenshots, shot_thumb, true) {
                            ScreenshotUiAction::None => {}
                            ScreenshotUiAction::TakeScreenshot => {
                                need_take_screenshot = true;
                            }
                            ScreenshotUiAction::CopyScreenshot(id) => {
                                pending_copy_screenshot = Some(id);
                            }
                            ScreenshotUiAction::AddAsOverlay(id) => {
                                pending_overlay_screenshot = Some(id);
                            }
                            ScreenshotUiAction::OpenFolder => {
                                need_open_screenshots_folder = true;
                            }
                            ScreenshotUiAction::ClearHistory => {
                                need_clear_screenshots = true;
                            }
                        }

                        ui.add_space(10.0);

                        // Global System-Wide Hotkeys
                        let hk_status = self.hotkeys.status();
                        section_card(
                            ui,
                            "Global hotkeys",
                            |ui| {
                                ui.label(
                                    egui::RichText::new("Win32")
                                        .font(egui::FontId::monospace(10.5))
                                        .color(TEXT_MUTED),
                                );
                            },
                            |ui| {
                                ui.spacing_mut().item_spacing.y = 6.0;
                                match hotkey_row(
                                    ui,
                                    "Clean feed",
                                    self.node_config.clean_feed_hotkey.as_ref(),
                                    self.recording_hotkey == Some(HotkeySlot::CleanFeed),
                                    hk_status.clean_feed_active,
                                    hk_status.clean_feed_error.as_deref(),
                                ) {
                                    HotkeyRowAction::StartRecord => {
                                        self.recording_hotkey = Some(HotkeySlot::CleanFeed);
                                        need_hotkey_sync = true;
                                    }
                                    HotkeyRowAction::Clear => {
                                        self.node_config.clean_feed_hotkey = None;
                                        need_config_save = true;
                                        need_hotkey_sync = true;
                                    }
                                    HotkeyRowAction::None => {}
                                }
                                match hotkey_row(
                                    ui,
                                    "Talkback",
                                    self.node_config.talkback_hotkey.as_ref(),
                                    self.recording_hotkey == Some(HotkeySlot::Talkback),
                                    hk_status.talkback_active,
                                    hk_status.talkback_error.as_deref(),
                                ) {
                                    HotkeyRowAction::StartRecord => {
                                        self.recording_hotkey = Some(HotkeySlot::Talkback);
                                        need_hotkey_sync = true;
                                    }
                                    HotkeyRowAction::Clear => {
                                        self.node_config.talkback_hotkey = None;
                                        need_config_save = true;
                                        need_hotkey_sync = true;
                                    }
                                    HotkeyRowAction::None => {}
                                }
                                match hotkey_row(
                                    ui,
                                    "Hot record",
                                    self.node_config.hot_record_hotkey.as_ref(),
                                    self.recording_hotkey == Some(HotkeySlot::HotRecord),
                                    hk_status.hot_record_active,
                                    hk_status.hot_record_error.as_deref(),
                                ) {
                                    HotkeyRowAction::StartRecord => {
                                        self.recording_hotkey = Some(HotkeySlot::HotRecord);
                                        need_hotkey_sync = true;
                                    }
                                    HotkeyRowAction::Clear => {
                                        self.node_config.hot_record_hotkey = None;
                                        need_config_save = true;
                                        need_hotkey_sync = true;
                                    }
                                    HotkeyRowAction::None => {}
                                }
                            },
                        );

                        ui.add_space(10.0);
                        ui.label(
                            egui::RichText::new(&self.status_banner)
                                .color(TEXT_SECONDARY)
                                .size(11.5),
                        );
                    });
                });

            paint_left_hairline(ctx, right_resp.response.rect);

            // Central Calibrated Program Monitor (#0B0B0C)
            egui::CentralPanel::default()
                .frame(monitor_frame())
                .show(ctx, |ui| {
                    let cap_ar = if cap_tel.width > 0 && cap_tel.height > 0 {
                        cap_tel.width as f32 / cap_tel.height as f32
                    } else {
                        16.0 / 9.0
                    };
                    let telemetry = MonitorTelemetryBar {
                        format_label: &cap_tel.pixel_format,
                        resolution_label: format!("{}×{}", cap_tel.width, cap_tel.height),
                        fps_label: format!("{:.0}/{:.0} fps", cap_tel.fps, self.render_fps),
                        latency_label: format!("{:.1} ms", self.frame_latency_ms),
                        clean_feed_bypass: self.clean_feed_bypass,
                        clean_feed_hotkey_label: &cf_hk_label,
                    };
                    let outcome = draw_program_monitor(
                        ui,
                        self.local_monitor_egui_id,
                        cap_ar,
                        &mut self.overlays,
                        &mut self.selected_overlay,
                        &mut self.drag_state,
                        &mut self.monitor_view,
                        true,
                        &telemetry,
                        "Initializing program monitor",
                        "Starting GPU compositor",
                    );
                    if outcome.monitor_pixel_size.0 >= 320
                        && outcome.monitor_pixel_size.1 >= 180
                    {
                        self.desired_monitor_size = outcome.monitor_pixel_size;
                    }
                    if outcome.updated_overlay.is_some() || outcome.drag_finished_id.is_some() {
                        need_state_push = true;
                    }
                });

            if self.settings_open {
                let status_view = match &upd_status {
                    UpdateStatus::Idle => UpdaterStatusView::Idle,
                    UpdateStatus::Checking => UpdaterStatusView::Checking,
                    UpdateStatus::UpToDate { checked_version } => UpdaterStatusView::UpToDate {
                        checked_version: checked_version.as_str(),
                    },
                    UpdateStatus::UpdateAvailable(info) => UpdaterStatusView::UpdateAvailable {
                        version: info.version.as_str(),
                        release_notes: info.release_notes.as_str(),
                        asset_size_bytes: info.asset_size_bytes,
                    },
                    UpdateStatus::Downloading { version, progress } => {
                        UpdaterStatusView::Downloading {
                            version: version.as_str(),
                            progress: *progress,
                        }
                    }
                    UpdateStatus::Installing { version } => UpdaterStatusView::Installing {
                        version: version.as_str(),
                    },
                    UpdateStatus::ReadyToRestart { version } => UpdaterStatusView::ReadyToRestart {
                        version: version.as_str(),
                    },
                    UpdateStatus::Error(msg) => UpdaterStatusView::Error(msg.as_str()),
                };
                let backup_items: Vec<ConfigBackupItem<'_>> = self
                    .config_backups
                    .iter()
                    .map(|b| ConfigBackupItem {
                        path: b.path.to_str().unwrap_or_default(),
                        label: b.label.as_str(),
                        size_bytes: b.size_bytes,
                    })
                    .collect();
                let act = settings_window(
                    ctx,
                    &mut self.settings_open,
                    &mut self.settings_paths_draft,
                    true,
                    true,
                    ConfigBackupView {
                        config_filename: "config.json",
                        last_saved_label: self.last_config_saved_label.as_str(),
                        status_note: self.config_backup_status.as_str(),
                        backups: &backup_items,
                        selected_idx: &mut self.selected_backup_idx,
                    },
                    UpdaterView {
                        current_version: CURRENT_VERSION,
                        status: status_view,
                    },
                );
                if act != SettingsUiAction::None {
                    pending_settings_action = Some(act);
                }
            }
        });

        // Paint egui into Display 1 surface
        egui_state.handle_platform_output(&cwin.window, full_output.platform_output);
        let paint_jobs = self
            .egui_ctx
            .tessellate(full_output.shapes, full_output.pixels_per_point);
        let screen_descriptor = egui_wgpu::ScreenDescriptor {
            size_in_pixels: [cwin.config.width, cwin.config.height],
            pixels_per_point: full_output.pixels_per_point,
        };
        for (id, delta) in &full_output.textures_delta.set {
            egui_renderer.update_texture(&device, &queue, *id, delta);
        }

        let view = output
            .texture
            .create_view(&wgpu::TextureViewDescriptor::default());
        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("control-egui-encoder"),
        });
        egui_renderer.update_buffers(&device, &queue, &mut encoder, &paint_jobs, &screen_descriptor);
        {
            let pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                label: Some("egui-pass"),
                color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                    view: &view,
                    resolve_target: None,
                    ops: wgpu::Operations {
                        load: wgpu::LoadOp::Clear(wgpu::Color {
                            r: 0.06,
                            g: 0.07,
                            b: 0.09,
                            a: 1.0,
                        }),
                        store: wgpu::StoreOp::Store,
                    },
                })],
                depth_stencil_attachment: None,
                occlusion_query_set: None,
                timestamp_writes: None,
            });
            let mut pass = pass.forget_lifetime();
            egui_renderer.render(&mut pass, &paint_jobs, &screen_descriptor);
        }
        queue.submit(Some(encoder.finish()));
        output.present();

        for id in &full_output.textures_delta.free {
            egui_renderer.free_texture(id);
        }

        self.control_win = Some(cwin);
        self.egui_state = Some(egui_state);
        self.egui_renderer = Some(egui_renderer);

        if need_config_save {
            self.save_config();
        }
        if need_hotkey_sync {
            self.sync_hotkeys();
        }
        if need_cursor_shield_sync {
            self.sync_cursor_shield();
        }
        if need_toggle_record {
            self.toggle_hot_record();
            need_state_push = true;
        }
        if need_toggle_full_record {
            self.toggle_full_record();
            need_state_push = true;
        }
        if let Some(auto) = pending_auto_full_record {
            self.node_config.auto_full_record = auto;
            self.save_config();
            need_state_push = true;
        }
        if let Some(rec_in) = pending_record_audio_in {
            self.audio_engine.configure_record_input(rec_in.clone());
            self.node_config.record_audio_input = rec_in;
            self.save_config();
            need_state_push = true;
        }
        if let Some((model_id, custom_model_path, language, use_cuda, auto_transcribe)) =
            pending_whisper_cfg
        {
            self.apply_whisper_config(
                model_id,
                custom_model_path,
                language,
                use_cuda,
                auto_transcribe,
            );
            need_state_push = true;
        }
        if need_add_text {
            self.add_text_overlay();
        }
        if let Some(text) = pending_transcript_overlay {
            self.add_transcript_overlay(text);
        }
        if need_browse_whisper_model {
            if let Some(path) = rfd::FileDialog::new()
                .add_filter("GGML Whisper Model", &["bin"])
                .pick_file()
            {
                let p = path.to_string_lossy().to_string();
                let cur = self.whisper.config();
                self.apply_whisper_config(
                    cur.model_id,
                    Some(p.clone()),
                    cur.language,
                    cur.use_cuda,
                    cur.auto_transcribe,
                );
                self.status_banner = format!("Selected local Whisper model: {p}");
                need_state_push = true;
            }
        }
        if need_take_screenshot {
            self.take_clean_screenshot();
        }
        if need_open_screenshots_folder {
            open_folder(Path::new(&self.node_config.storage_paths.screenshots_dir));
        }
        if let Some(id) = pending_copy_screenshot {
            self.copy_screenshot_by_id(id);
        }
        if let Some(id) = pending_overlay_screenshot {
            self.add_screenshot_overlay_by_id(id);
        }
        if need_clear_screenshots {
            self.screenshots.clear();
            self.latest_screenshot_tex = None;
            need_state_push = true;
        }
        if let Some(act) = pending_settings_action {
            match act {
                SettingsUiAction::None => {}
                SettingsUiAction::BrowsePath(field) => {
                    if let Some(folder) = rfd::FileDialog::new().pick_folder() {
                        let p = folder.to_string_lossy().to_string();
                        match field {
                            SettingsPathField::Recordings => {
                                self.settings_paths_draft.recordings_dir = p;
                            }
                            SettingsPathField::Screenshots => {
                                self.settings_paths_draft.screenshots_dir = p;
                            }
                            SettingsPathField::Whisper => {
                                self.settings_paths_draft.whisper_dir = p;
                            }
                        }
                        let draft = self.settings_paths_draft.clone();
                        self.apply_storage_paths(draft);
                        need_state_push = true;
                    }
                }
                SettingsUiAction::OpenFolder(field) => {
                    let target = match field {
                        SettingsPathField::Recordings => &self.settings_paths_draft.recordings_dir,
                        SettingsPathField::Screenshots => &self.settings_paths_draft.screenshots_dir,
                        SettingsPathField::Whisper => &self.settings_paths_draft.whisper_dir,
                    };
                    open_folder(Path::new(target));
                }
                SettingsUiAction::AutoCommitPaths => {
                    let norm = self.settings_paths_draft.clone().normalized();
                    if norm != self.node_config.storage_paths {
                        self.apply_storage_paths(norm);
                        need_state_push = true;
                    }
                }
                SettingsUiAction::SavePaths => {
                    let draft = self.settings_paths_draft.clone();
                    self.apply_storage_paths(draft);
                    need_state_push = true;
                }
                SettingsUiAction::ResetPaths => {
                    self.apply_storage_paths(StoragePaths::default());
                    need_state_push = true;
                }
                SettingsUiAction::SaveConfigNow => {
                    let norm = self.settings_paths_draft.clone().normalized();
                    if norm != self.node_config.storage_paths {
                        self.apply_storage_paths(norm);
                    }
                    self.save_config_now(true);
                    need_state_push = true;
                }
                SettingsUiAction::RestoreBackup(path) => {
                    match NodeConfig::restore_backup(Path::new(&path)) {
                        Ok(cfg) => {
                            self.apply_restored_config(cfg, event_loop);
                        }
                        Err(e) => {
                            self.config_backup_status = format!("Restore failed: {e}");
                            self.status_banner = self.config_backup_status.clone();
                        }
                    }
                }
                SettingsUiAction::OpenBackupsFolder => {
                    open_folder(&NodeConfig::backups_dir());
                }
                SettingsUiAction::CheckUpdates => {
                    self.updater.check_for_updates(false);
                }
                SettingsUiAction::InstallUpdate => {
                    if let UpdateStatus::UpdateAvailable(info) = upd_status {
                        self.updater.download_and_install(info);
                    }
                }
                SettingsUiAction::RestartApp => {
                    if self.config_dirty_since.is_some() {
                        self.save_config_now(false);
                    }
                    if self.hot_recorder.is_recording() {
                        self.hot_recorder
                            .stop_async(&self.video_capture, &self.audio_engine);
                    }
                    if self.full_recorder.is_recording() {
                        self.full_recorder.stop_async(&self.audio_engine);
                    }
                    self.cursor_shield.update(false, None, Vec::new());
                    set_keep_awake(false);
                    match relaunch_current_exe() {
                        Ok(()) => event_loop.exit(),
                        Err(e) => {
                            self.status_banner = format!("Restart failed: {e}");
                        }
                    }
                }
            }
        }
        if need_config_save_debounced && !need_config_save {
            self.mark_config_dirty_debounced();
        }
        if need_refresh_windows {
            self.local_windows = enumerate_windows();
            self.last_win_refresh = Instant::now();
            need_state_push = true;
        }
        if need_paste_img {
            self.paste_clipboard_image();
        }
        if need_load_img {
            self.load_image_file();
        }
        if need_refresh {
            self.refresh_devices(event_loop);
        }
        if need_projector_sync {
            self.sync_projector_window(event_loop);
        }
        if need_state_push {
            self.push_state_now();
        }
    }
}

impl ApplicationHandler for StudioApp {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.control_win.is_some() {
            return;
        }
        self.refresh_monitors(event_loop);

        let attrs = Window::default_attributes()
            .with_title("Studio Node")
            .with_inner_size(LogicalSize::new(1280.0, 720.0))
            .with_min_inner_size(LogicalSize::new(960.0, 560.0));
        let window = Arc::new(event_loop.create_window(attrs).expect("create control window"));
        let surface = self
            .instance
            .create_surface(Arc::clone(&window))
            .expect("create control surface");

        let adapter = pollster::block_on(self.instance.request_adapter(&wgpu::RequestAdapterOptions {
            power_preference: wgpu::PowerPreference::HighPerformance,
            compatible_surface: Some(&surface),
            force_fallback_adapter: false,
        }))
        .expect("find GPU adapter");

        info!("Using GPU adapter: {:?}", adapter.get_info().name);

        let (device, queue) = pollster::block_on(adapter.request_device(
            &wgpu::DeviceDescriptor {
                label: Some("studio-device"),
                required_features: wgpu::Features::empty(),
                required_limits: wgpu::Limits::default(),
                memory_hints: wgpu::MemoryHints::Performance,
            },
            None,
        ))
        .expect("create GPU device");

        let caps = surface.get_capabilities(&adapter);
        let format = caps
            .formats
            .iter()
            .copied()
            .find(|f| !f.is_srgb())
            .unwrap_or(caps.formats[0]);
        let srgb_supported = adapter
            .get_texture_format_features(format.add_srgb_suffix())
            .allowed_usages
            .contains(wgpu::TextureUsages::TEXTURE_BINDING);
        let size = window.inner_size();
        let config = wgpu::SurfaceConfiguration {
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
            format,
            width: size.width.max(1),
            height: size.height.max(1),
            present_mode: wgpu::PresentMode::AutoVsync,
            alpha_mode: caps.alpha_modes[0],
            view_formats: vec![],
            desired_maximum_frame_latency: 2,
        };
        surface.configure(&device, &config);

        let compositor = Compositor::new(&device, format);
        let local_monitor =
            LocalMonitorTarget::new(&device, format, PREVIEW_W, PREVIEW_H, srgb_supported);
        let preview_readback = PreviewReadback::new(&device, format, PREVIEW_W, PREVIEW_H);
        let mut egui_renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let local_monitor_egui_id = egui_renderer.register_native_texture(
            &device,
            &local_monitor.egui_view,
            wgpu::FilterMode::Nearest,
        );

        let egui_state = egui_winit::State::new(
            self.egui_ctx.clone(),
            egui::ViewportId::ROOT,
            &*window,
            Some(window.scale_factor() as f32),
            None,
            None,
        );

        self.surface_format = format;
        self.monitor_srgb_view_supported = srgb_supported;
        self.adapter = Some(adapter);
        self.device = Some(device);
        self.queue = Some(queue);
        self.compositor = Some(compositor);
        self.local_monitor = Some(local_monitor);
        self.local_monitor_egui_id = Some(local_monitor_egui_id);
        self.preview_readback = Some(preview_readback);
        self.egui_renderer = Some(egui_renderer);
        self.egui_state = Some(egui_state);
        self.control_win = Some(WindowSurface {
            window,
            surface,
            config,
        });

        self.sync_cursor_shield();
        if self.auto_projector {
            self.projector_enabled = true;
            self.sync_projector_window(event_loop);
        }
        if self.node_config.auto_full_record {
            self.toggle_full_record();
        }
        self.push_state_now();
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        window_id: WindowId,
        event: WindowEvent,
    ) {
        let is_control = self
            .control_win
            .as_ref()
            .is_some_and(|w| w.window.id() == window_id);
        let is_projector = self
            .projector_win
            .as_ref()
            .is_some_and(|w| w.window.id() == window_id);

        if is_control {
            if let (Some(cwin), Some(egui_state)) =
                (self.control_win.as_ref(), self.egui_state.as_mut())
            {
                let _ = egui_state.on_window_event(&cwin.window, &event);
            }
            match event {
                WindowEvent::CloseRequested => {
                    if self.config_dirty_since.is_some() {
                        self.save_config_now(false);
                    }
                    if self.hot_recorder.is_recording() {
                        self.hot_recorder
                            .stop_async(&self.video_capture, &self.audio_engine);
                    }
                    if self.full_recorder.is_recording() {
                        self.full_recorder.stop_async(&self.audio_engine);
                    }
                    self.cursor_shield.update(false, None, Vec::new());
                    set_keep_awake(false);
                    event_loop.exit();
                }
                WindowEvent::Resized(new_size) => {
                    if let (Some(cwin), Some(device)) =
                        (self.control_win.as_mut(), self.device.as_ref())
                    {
                        if new_size.width > 0 && new_size.height > 0 {
                            cwin.config.width = new_size.width;
                            cwin.config.height = new_size.height;
                            cwin.surface.configure(device, &cwin.config);
                            cwin.window.request_redraw();
                        }
                    }
                }
                WindowEvent::RedrawRequested => {
                    self.render_tick(event_loop);
                }
                _ => {}
            }
        } else if is_projector {
            if let WindowEvent::Resized(new_size) = event {
                if let (Some(pwin), Some(device)) =
                    (self.projector_win.as_mut(), self.device.as_ref())
                {
                    if new_size.width > 0 && new_size.height > 0 {
                        pwin.config.width = new_size.width;
                        pwin.config.height = new_size.height;
                        pwin.surface.configure(device, &pwin.config);
                    }
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        self.process_global_hotkeys();
        self.process_network_commands(event_loop);
        if self
            .config_dirty_since
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(300))
        {
            self.save_config_now(false);
        }
        if let Some(rec) = self.hot_recorder.try_take_completed() {
            let label = rec
                .mp4_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_else(|| rec.wav_path.display().to_string());
            if let Some(ref err) = rec.mp4_error {
                self.status_banner = format!("Saved ({:.1}s) — {err}", rec.duration_secs);
            } else {
                self.status_banner = format!("Saved {label} ({:.1}s)", rec.duration_secs);
            }
            if self.node_config.whisper_auto_transcribe {
                self.whisper.enqueue_transcription(rec);
            }
            self.push_state_now();
        }
        if let Some(rec) = self.full_recorder.try_take_completed() {
            if let Some(ref p) = rec.mp4_path {
                self.status_banner =
                    format!("Saved full recording {} ({:.1}s)", p.display(), rec.duration_secs);
            } else if let Some(ref err) = rec.error {
                self.status_banner = err.clone();
            }
            self.push_state_now();
        }
        if self.remote_ptt_held && self.server.connected_operators() == 0 {
            self.remote_ptt_held = false;
            self.audio_engine
                .set_talkback_ptt(self.ui_ptt_held || self.hotkey_ptt_held);
            self.push_state_now();
        }
        self.render_tick(event_loop);
        event_loop.set_control_flow(ControlFlow::WaitUntil(
            Instant::now() + Duration::from_millis(8),
        ));
    }
}

fn pick_low_latency_present_mode(modes: &[wgpu::PresentMode]) -> wgpu::PresentMode {
    if modes.contains(&wgpu::PresentMode::Mailbox) {
        wgpu::PresentMode::Mailbox
    } else if modes.contains(&wgpu::PresentMode::Immediate) {
        wgpu::PresentMode::Immediate
    } else {
        wgpu::PresentMode::Fifo
    }
}

fn rgb_to_rgba(rgb: &[u8]) -> Vec<u8> {
    let pixels = rgb.len() / 3;
    let mut out = Vec::with_capacity(pixels * 4);
    for chunk in rgb.chunks_exact(3) {
        out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
    }
    out
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn outputs_resolve_same(a: Option<&str>, b: Option<&str>, outputs: &[AudioDeviceInfo]) -> bool {
    let default_name = outputs.iter().find(|d| d.is_default).map(|d| d.name.as_str());
    match (a.or(default_name), b.or(default_name)) {
        (Some(x), Some(y)) => x == y,
        (None, None) => true,
        _ => false,
    }
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn open_folder(path: &Path) {
    let _ = std::fs::create_dir_all(path);
    #[cfg(target_os = "windows")]
    {
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir()
                .map(|cwd| cwd.join(path))
                .unwrap_or_else(|_| path.to_path_buf())
        };
        let _ = std::process::Command::new("explorer").arg(abs).spawn();
    }
    #[cfg(not(target_os = "windows"))]
    {
        let _ = path;
    }
}

fn main() -> anyhow::Result<()> {
    cleanup_old_update_backups();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let args = Args::parse();
    let event_loop = EventLoop::new()?;
    let mut app = StudioApp::new(args)?;
    event_loop.run_app(&mut app)?;
    app.cursor_shield.update(false, None, Vec::new());
    set_keep_awake(false);
    Ok(())
}
