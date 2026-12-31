use std::borrow::Cow;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use capture_win::hotkey::{GlobalHotkeyManager, HotkeyAction};
use capture_win::updater::{
    cleanup_old_update_backups, relaunch_current_exe, AppUpdater, UpdateStatus, CURRENT_VERSION,
};
use capture_win::window_capture::{capture_window_rgba, downscale_rgba, enumerate_windows};
use eframe::egui;
use image::ImageEncoder;
use net_transport::client::{ConnectionStatus, OperatorClient};
use protocol::config_store::{
    backups_dir_for, format_now_utc_display, list_config_backups, load_json_with_recovery,
    restore_config_backup, save_json_with_backup, ConfigBackupInfo, LoadOutcome, SaveOutcome,
};
use protocol::{
    AudioDeviceInfo, ClientMessage, HotkeyBinding, NodeStateSnapshot, OverlayId, OverlayKind,
    OverlaySpec, OverlayTransform, ServerMessage, StoragePaths, TextAlign, WindowInfo,
    WindowOrigin, DEFAULT_PORT,
};
use serde::{Deserialize, Serialize};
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
    HotRecordUiAction, HotkeyRowAction, LayerRowAction, ScreenshotUiAction, SettingsUiAction,
    TallyState, UpdaterStatusView, UpdaterView,
};
use uuid::Uuid;

fn default_clean_feed_hotkey() -> Option<HotkeyBinding> {
    Some(HotkeyBinding::clean_feed_default())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HotkeySlot {
    CleanFeed,
    Talkback,
    HotRecord,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OperatorConfig {
    server_addr: String,
    token: String,
    #[serde(default = "default_clean_feed_hotkey")]
    clean_feed_hotkey: Option<HotkeyBinding>,
    #[serde(default)]
    talkback_hotkey: Option<HotkeyBinding>,
    #[serde(default)]
    hot_record_hotkey: Option<HotkeyBinding>,
}

impl Default for OperatorConfig {
    fn default() -> Self {
        Self {
            server_addr: format!("127.0.0.1:{DEFAULT_PORT}"),
            token: String::new(),
            clean_feed_hotkey: default_clean_feed_hotkey(),
            talkback_hotkey: None,
            hot_record_hotkey: None,
        }
    }
}

impl OperatorConfig {
    fn config_path() -> PathBuf {
        PathBuf::from("operator_config.json")
    }

    fn backups_dir() -> PathBuf {
        backups_dir_for(&Self::config_path())
    }

    fn load() -> (Self, Option<String>) {
        match load_json_with_recovery::<OperatorConfig>(&Self::config_path()) {
            LoadOutcome::Loaded(cfg) => (cfg, None),
            LoadOutcome::RecoveredFromBackup { value, source } => (value, Some(source)),
            LoadOutcome::NotFound => (Self::default(), None),
        }
    }

    fn save(&self) -> std::io::Result<SaveOutcome> {
        save_json_with_backup(&Self::config_path(), self, false)
    }

    fn save_with_backup(&self) -> std::io::Result<SaveOutcome> {
        save_json_with_backup(&Self::config_path(), self, true)
    }

    fn list_backups() -> Vec<ConfigBackupInfo> {
        list_config_backups(&Self::config_path())
    }

    fn restore_backup(backup_path: &Path) -> std::io::Result<Self> {
        restore_config_backup(&Self::config_path(), backup_path)
    }
}

struct SharedWindowJob {
    stop: Arc<AtomicBool>,
}

struct OperatorApp {
    server_addr: String,
    token: String,
    config: OperatorConfig,
    hotkeys: GlobalHotkeyManager,
    recording_hotkey: Option<HotkeySlot>,
    ui_ptt_held: bool,
    hotkey_ptt_held: bool,
    client: Option<Arc<OperatorClient>>,

    remote_state: NodeStateSnapshot,
    local_overlays_draft: Vec<OverlaySpec>,
    selected_overlay: Option<OverlayId>,
    last_state_sync: Instant,
    last_drag_send: Instant,
    drag_state: Option<ActiveDrag>,
    monitor_view: MonitorViewState,

    preview_tex: Option<egui::TextureHandle>,
    last_preview_seq: u64,
    preview_fps_timer: Instant,
    preview_frames: u32,
    preview_fps: f32,

    local_windows: Vec<WindowInfo>,
    shared_windows: HashMap<OverlayId, SharedWindowJob>,
    shared_frame_tx: std::sync::mpsc::SyncSender<ClientMessage>,
    shared_frame_rx: std::sync::mpsc::Receiver<ClientMessage>,

    clipboard: Option<arboard::Clipboard>,
    status_msg: String,
    updater: AppUpdater,
    settings_open: bool,
    settings_paths_draft: StoragePaths,
    latest_screenshot_tex: Option<(egui::TextureHandle, u32, u32)>,
    pending_overlay_screenshot: Option<Uuid>,
    config_dirty_since: Option<Instant>,
    last_config_saved_label: String,
    config_backup_status: String,
    config_backups: Vec<ConfigBackupInfo>,
    selected_backup_idx: usize,
    s3_win_combo_was_open: bool,
    s2_win_combo_was_open: bool,
    last_s3_win_refresh: Instant,
    last_s2_win_refresh: Instant,
}

impl OperatorApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        apply_studio_theme(&cc.egui_ctx);

        let (cfg, recovered_from) = OperatorConfig::load();
        let config_backups = OperatorConfig::list_backups();
        let (status_msg, last_config_saved_label, config_backup_status) = match recovered_from {
            Some(src) => {
                let msg = format!("Recovered operator_config.json from backup ({src})");
                (msg.clone(), format!("Recovered ({src})"), msg)
            }
            None => (
                "Enter System 2 IP:Port and Token to connect".into(),
                "Loaded".into(),
                String::new(),
            ),
        };
        let wake_ctx = cc.egui_ctx.clone();
        let hotkeys = GlobalHotkeyManager::new(
            cfg.clean_feed_hotkey.clone(),
            cfg.talkback_hotkey.clone(),
            false,
            cfg.hot_record_hotkey.clone(),
            Some(Arc::new(move || wake_ctx.request_repaint())),
        );
        let (shared_frame_tx, shared_frame_rx) = std::sync::mpsc::sync_channel(8);
        let updater = AppUpdater::new();
        updater.check_for_updates(true);

        Self {
            server_addr: cfg.server_addr.clone(),
            token: cfg.token.clone(),
            config: cfg,
            hotkeys,
            recording_hotkey: None,
            ui_ptt_held: false,
            hotkey_ptt_held: false,
            client: None,
            remote_state: NodeStateSnapshot::default(),
            local_overlays_draft: Vec::new(),
            selected_overlay: None,
            last_state_sync: Instant::now(),
            last_drag_send: Instant::now(),
            drag_state: None,
            monitor_view: MonitorViewState::default(),
            preview_tex: None,
            last_preview_seq: 0,
            preview_fps_timer: Instant::now(),
            preview_frames: 0,
            preview_fps: 0.0,
            local_windows: enumerate_windows(),
            shared_windows: HashMap::new(),
            shared_frame_tx,
            shared_frame_rx,
            clipboard: arboard::Clipboard::new().ok(),
            status_msg,
            updater,
            settings_open: false,
            settings_paths_draft: StoragePaths::default(),
            latest_screenshot_tex: None,
            pending_overlay_screenshot: None,
            config_dirty_since: None,
            last_config_saved_label,
            config_backup_status,
            config_backups,
            selected_backup_idx: 0,
            s3_win_combo_was_open: false,
            s2_win_combo_was_open: false,
            last_s3_win_refresh: Instant::now(),
            last_s2_win_refresh: Instant::now(),
        }
    }

    fn sync_hotkeys(&self) {
        self.hotkeys.update(
            self.config.clean_feed_hotkey.clone(),
            self.config.talkback_hotkey.clone(),
            self.remote_state.talkback_push_to_talk,
            self.config.hot_record_hotkey.clone(),
            self.recording_hotkey.is_some(),
        );
    }

    fn save_config(&mut self) {
        self.save_config_now(false);
    }

    fn mark_config_dirty_debounced(&mut self) {
        self.config_dirty_since = Some(Instant::now());
    }

    fn save_config_now(&mut self, force_backup: bool) {
        self.config.server_addr = self.server_addr.trim().to_string();
        self.config.token = self.token.trim().to_string();
        let res = if force_backup {
            self.config.save_with_backup()
        } else {
            self.config.save()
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
                self.config_backups = OperatorConfig::list_backups();
                if let Some(bp) = backup_created {
                    let fname = bp
                        .file_name()
                        .and_then(|s| s.to_str())
                        .unwrap_or("backup.json");
                    if force_backup {
                        self.config_backup_status = format!("Saved backup: {fname}");
                        self.status_msg = format!("Saved config & backup: {fname}");
                    } else {
                        self.config_backup_status.clear();
                    }
                } else if force_backup {
                    self.config_backup_status = "Saved operator_config.json".to_string();
                }
            }
            Err(e) => {
                self.config_backup_status = format!("Save failed: {e}");
                self.status_msg = format!("Config save failed: {e}");
            }
        }
    }

    fn apply_restored_config(&mut self, cfg: OperatorConfig) {
        self.server_addr = cfg.server_addr.clone();
        self.token = cfg.token.clone();
        self.config = cfg;
        self.config_dirty_since = None;
        self.sync_hotkeys();
        self.config_backups = OperatorConfig::list_backups();
        self.selected_backup_idx = 0;
        self.last_config_saved_label = format!("Restored {}", format_now_utc_display());
        self.config_backup_status = "Config restored from backup".to_string();
        self.status_msg = "Config restored from backup".to_string();
    }

    fn connect(&mut self) {
        self.disconnect();
        let addr = self.server_addr.trim().to_string();
        let tok = self.token.trim().to_string();
        self.save_config();

        match OperatorClient::connect(addr.clone(), tok, "Operator Desk".into()) {
            Ok(c) => {
                self.client = Some(Arc::new(c));
                self.status_msg = format!("Connecting to {addr}...");
            }
            Err(e) => {
                self.status_msg = format!("Connection error: {e}");
            }
        }
    }

    fn disconnect(&mut self) {
        for (_, job) in self.shared_windows.drain() {
            job.stop.store(true, Ordering::Relaxed);
        }
        if let Some(c) = self.client.take() {
            if let Ok(owned) = Arc::try_unwrap(c) {
                owned.disconnect();
            }
        }
        self.ui_ptt_held = false;
        self.hotkey_ptt_held = false;
        self.preview_tex = None;
        self.last_preview_seq = 0;
        self.status_msg = "Disconnected".into();
    }

    fn send(&self, msg: ClientMessage) {
        if let Some(ref c) = self.client {
            c.send(msg);
        }
    }

    fn add_text_overlay(&mut self) {
        let id = Uuid::new_v4();
        let spec = OverlaySpec {
            id,
            name: format!("Text {}", self.local_overlays_draft.len() + 1),
            kind: OverlayKind::Text {
                content: "Operator Note".to_string(),
                font_size: 36.0,
                text_color: [255, 255, 255, 255],
                bg_color: [14, 18, 28, 215],
                padding: 16.0,
                align: TextAlign::Auto,
            },
            transform: OverlayTransform {
                x: 0.08,
                y: 0.08,
                width: 0.34,
                height: 0.14,
                z_index: (self.local_overlays_draft.len() as i32 + 1) * 10,
                ..Default::default()
            },
        };
        self.send(ClientMessage::UpsertOverlay(spec.clone()));
        self.local_overlays_draft.push(spec);
        self.selected_overlay = Some(id);
    }

    fn add_transcript_overlay(&mut self, text: String) {
        let id = Uuid::new_v4();
        let spec = OverlaySpec {
            id,
            name: format!("Transcript {}", self.local_overlays_draft.len() + 1),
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
                z_index: (self.local_overlays_draft.len() as i32 + 1) * 10,
                ..Default::default()
            },
        };
        self.send(ClientMessage::UpsertOverlay(spec.clone()));
        self.local_overlays_draft.push(spec);
        self.selected_overlay = Some(id);
    }

    fn paste_clipboard_image(&mut self) {
        let Some(cb) = self.clipboard.as_mut() else {
            self.status_msg = "Clipboard unavailable".into();
            return;
        };
        let Ok(img) = cb.get_image() else {
            self.status_msg = "No image in clipboard".into();
            return;
        };
        let w = img.width as u32;
        let h = img.height as u32;
        let bytes = img.bytes.into_owned();
        let mut png = Vec::new();
        let enc = image::codecs::png::PngEncoder::new(&mut png);
        if let Err(e) = enc.write_image(&bytes, w, h, image::ExtendedColorType::Rgba8) {
            self.status_msg = format!("PNG encode failed: {e}");
            return;
        }
        self.upload_and_add_image(format!("Clipboard ({w}x{h})"), w, h, png);
    }

    fn load_image_file(&mut self) {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("Images", &["png", "jpg", "jpeg", "webp"])
            .pick_file()
        else {
            return;
        };
        let Ok(raw) = std::fs::read(&path) else {
            self.status_msg = "Failed to read file".into();
            return;
        };
        let Ok(img) = image::load_from_memory(&raw) else {
            self.status_msg = "Unsupported image format".into();
            return;
        };
        let name = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("Image")
            .to_string();
        self.upload_and_add_image(name, img.width(), img.height(), raw);
    }

    fn upload_and_add_image(&mut self, name: String, w: u32, h: u32, encoded_bytes: Vec<u8>) {
        let id = Uuid::new_v4();
        let aspect = (h as f32 / w.max(1) as f32).clamp(0.15, 2.0);
        let box_w = 0.34f32;
        let box_h = (box_w * aspect * (16.0 / 9.0)).clamp(0.08, 0.7);
        let spec = OverlaySpec {
            id,
            name: name.clone(),
            kind: OverlayKind::Image {
                name,
                width: w,
                height: h,
            },
            transform: OverlayTransform {
                x: 0.32,
                y: 0.25,
                width: box_w,
                height: box_h,
                z_index: (self.local_overlays_draft.len() as i32 + 1) * 10,
                ..Default::default()
            },
        };
        self.send(ClientMessage::UpsertOverlay(spec.clone()));
        self.send(ClientMessage::UploadImage {
            overlay_id: id,
            png_or_jpeg: encoded_bytes,
        });
        self.local_overlays_draft.push(spec);
        self.selected_overlay = Some(id);
        self.status_msg = format!("Sent image ({w}x{h})");
    }

    fn start_remote_window_share(&mut self, win: &WindowInfo) {
        let id = Uuid::new_v4();
        let spec = OverlaySpec {
            id,
            name: format!("[S3] {}", truncate_label(&win.title, 24)),
            kind: OverlayKind::LiveWindow {
                source_label: win.title.clone(),
                origin: WindowOrigin::RemoteOperator,
            },
            transform: OverlayTransform {
                x: 0.14,
                y: 0.14,
                width: 0.42,
                height: 0.42,
                z_index: (self.local_overlays_draft.len() as i32 + 1) * 10,
                ..Default::default()
            },
        };
        self.send(ClientMessage::UpsertOverlay(spec.clone()));
        self.local_overlays_draft.push(spec);
        self.selected_overlay = Some(id);

        let stop = Arc::new(AtomicBool::new(false));
        let stop_c = Arc::clone(&stop);
        let hwnd = win.hwnd;
        let tx = self.shared_frame_tx.clone();
        std::thread::Builder::new()
            .name("s3-window-share".into())
            .spawn(move || {
                while !stop_c.load(Ordering::Relaxed) {
                    let t0 = Instant::now();
                    if let Some((w, h, rgba)) = capture_window_rgba(hwnd) {
                        let (dw, dh, scaled) = downscale_rgba(&rgba, w, h, 1280, 720);
                        let mut rgb = Vec::with_capacity((dw * dh * 3) as usize);
                        for px in scaled.chunks_exact(4) {
                            rgb.push(px[0]);
                            rgb.push(px[1]);
                            rgb.push(px[2]);
                        }
                        let mut jpeg = Vec::with_capacity(64 * 1024);
                        let enc = jpeg_encoder::Encoder::new(&mut jpeg, 82);
                        if enc
                            .encode(&rgb, dw as u16, dh as u16, jpeg_encoder::ColorType::Rgb)
                            .is_ok()
                        {
                            let _ = tx.try_send(ClientMessage::PushLiveFrame {
                                overlay_id: id,
                                width: dw,
                                height: dh,
                                jpeg_bytes: jpeg,
                            });
                        }
                    }
                    let spent = t0.elapsed();
                    let target = Duration::from_millis(66); // ~15fps smooth live share
                    if spent < target {
                        std::thread::sleep(target - spent);
                    }
                }
            })
            .ok();

        self.shared_windows.insert(id, SharedWindowJob { stop });
        self.status_msg = format!("Sharing '{}'", truncate_label(&win.title, 28));
    }

    fn poll_network(&mut self, ctx: &egui::Context) {
        // Forward encoded shared-window frames to client
        while let Ok(msg) = self.shared_frame_rx.try_recv() {
            self.send(msg);
        }

        let Some(client) = self.client.clone() else {
            return;
        };

        if let Some(snap) = client.latest_state() {
            let ptt_mode_changed =
                snap.talkback_push_to_talk != self.remote_state.talkback_push_to_talk;
            // Avoid overwriting active drag/typing state every tick
            if self.drag_state.is_none() && self.last_state_sync.elapsed() > Duration::from_millis(250)
            {
                if !ctx.wants_keyboard_input() {
                    self.local_overlays_draft = snap.overlays.clone();
                }
                self.last_state_sync = Instant::now();
            }
            self.remote_state = snap;
            if ptt_mode_changed {
                self.sync_hotkeys();
            }
        }

        if let Some(pkt) = client.take_preview_if_newer(self.last_preview_seq) {
            self.last_preview_seq = pkt.seq;
            let mut dec = zune_jpeg::JpegDecoder::new(pkt.jpeg_bytes.as_slice());
            if let Ok(rgb) = dec.decode() {
                if let Some(info) = dec.info() {
                    let color_img = egui::ColorImage::from_rgb(
                        [info.width as usize, info.height as usize],
                        &rgb,
                    );
                    if let Some(tex) = self.preview_tex.as_mut() {
                        tex.set(color_img, egui::TextureOptions::LINEAR);
                    } else {
                        self.preview_tex = Some(ctx.load_texture(
                            "remote-preview",
                            color_img,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    self.preview_frames += 1;
                    let el = self.preview_fps_timer.elapsed();
                    if el >= Duration::from_millis(500) {
                        self.preview_fps = self.preview_frames as f32 / el.as_secs_f32();
                        self.preview_frames = 0;
                        self.preview_fps_timer = Instant::now();
                    }
                }
            }
        }

        while let Some(ev) = client.try_recv_event() {
            match ev {
                ServerMessage::ScreenshotData {
                    entry,
                    png_bytes,
                    copy_to_clipboard,
                } => {
                    if let Ok(img) = image::load_from_memory(&png_bytes) {
                        let rgba = img.to_rgba8();
                        let (w, h) = rgba.dimensions();
                        let raw = rgba.into_raw();
                        let (tw, th, thumb) = downscale_rgba(&raw, w, h, 480, 270);
                        let color_img = egui::ColorImage::from_rgba_unmultiplied(
                            [tw as usize, th as usize],
                            &thumb,
                        );
                        let handle = ctx.load_texture(
                            "op-latest-screenshot-thumb",
                            color_img,
                            egui::TextureOptions::LINEAR,
                        );
                        self.latest_screenshot_tex = Some((handle, tw, th));

                        if copy_to_clipboard {
                            if let Some(cb) = self.clipboard.as_mut() {
                                let _ = cb.set_image(arboard::ImageData {
                                    width: w as usize,
                                    height: h as usize,
                                    bytes: Cow::Borrowed(&raw),
                                });
                            }
                            self.status_msg =
                                format!("Copied screenshot {} to clipboard", entry.filename);
                        }

                        if self.pending_overlay_screenshot == Some(entry.id) {
                            self.pending_overlay_screenshot = None;
                            self.upload_and_add_image(entry.filename, w, h, png_bytes);
                        }
                    }
                }
                _ => {}
            }
        }
    }
}

impl eframe::App for OperatorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_network(ctx);
        if self
            .config_dirty_since
            .is_some_and(|t| t.elapsed() >= Duration::from_millis(300))
        {
            self.save_config_now(false);
        }
        ctx.request_repaint_after(Duration::from_millis(16));

        let conn_status = self
            .client
            .as_ref()
            .map(|c| c.status())
            .unwrap_or(ConnectionStatus::Disconnected);
        let connected = matches!(conn_status, ConnectionStatus::Connected);
        let rtt = self.client.as_ref().map(|c| c.rtt_ms()).unwrap_or(0.0);

        // Process system-wide global hotkeys (works even when unfocused or minimized)
        while let Some(action) = self.hotkeys.try_recv() {
            match action {
                HotkeyAction::ToggleCleanFeed => {
                    if connected {
                        self.send(ClientMessage::SetCleanFeedBypass(
                            !self.remote_state.clean_feed_bypass,
                        ));
                    }
                }
                HotkeyAction::ToggleTalkback => {
                    if connected
                        && !self.remote_state.talkback_push_to_talk
                        && self.remote_state.talkback_input.is_some()
                    {
                        self.send(ClientMessage::SetTalkbackConfig {
                            input: self.remote_state.talkback_input.clone(),
                            output: self.remote_state.talkback_output.clone(),
                            enabled: !self.remote_state.talkback_enabled,
                            push_to_talk: false,
                            gain: self.remote_state.talkback_gain,
                            ducking: self.remote_state.talkback_ducking,
                        });
                    }
                }
                HotkeyAction::TalkbackPttChanged(held) => {
                    self.hotkey_ptt_held = held;
                    if connected {
                        self.send(ClientMessage::SetTalkbackPtt(
                            self.ui_ptt_held || self.hotkey_ptt_held,
                        ));
                    }
                }
                HotkeyAction::ToggleHotRecord => {
                    if connected {
                        self.send(ClientMessage::ToggleHotRecord);
                    }
                }
            }
        }

        let cf_hk_label = self
            .config
            .clean_feed_hotkey
            .as_ref()
            .map(|b| b.display_label())
            .unwrap_or_default();
        let tb_hk_label = self
            .config
            .talkback_hotkey
            .as_ref()
            .map(|b| b.display_label())
            .unwrap_or_default();
        let hr_hk_label = self
            .config
            .hot_record_hotkey
            .as_ref()
            .map(|b| b.display_label())
            .unwrap_or_default();

        if let Some(slot) = self.recording_hotkey {
            if let Some(captured) = capture_egui_hotkey(ctx) {
                if let Some(binding) = captured {
                    match slot {
                        HotkeySlot::CleanFeed => self.config.clean_feed_hotkey = Some(binding),
                        HotkeySlot::Talkback => self.config.talkback_hotkey = Some(binding),
                        HotkeySlot::HotRecord => self.config.hot_record_hotkey = Some(binding),
                    }
                    self.save_config();
                }
                self.recording_hotkey = None;
                self.sync_hotkeys();
            }
        } else if !ctx.wants_keyboard_input() && !self.settings_open {
            if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V)) {
                self.paste_clipboard_image();
            }
            if connected && ctx.input(|i| i.key_pressed(egui::Key::B)) {
                self.send(ClientMessage::SetCleanFeedBypass(
                    !self.remote_state.clean_feed_bypass,
                ));
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Num0)) {
                self.monitor_view.reset();
            }
            if ctx.input(|i| i.key_pressed(egui::Key::H)) {
                if let Some(sel_id) = self.selected_overlay {
                    let updated = self
                        .local_overlays_draft
                        .iter_mut()
                        .find(|o| o.id == sel_id)
                        .map(|ov| {
                            ov.transform.visible = !ov.transform.visible;
                            ov.clone()
                        });
                    if let Some(spec) = updated {
                        self.send(ClientMessage::UpsertOverlay(spec));
                    }
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::L)) {
                if let Some(sel_id) = self.selected_overlay {
                    let updated = self
                        .local_overlays_draft
                        .iter_mut()
                        .find(|o| o.id == sel_id)
                        .map(|ov| {
                            ov.transform.locked = !ov.transform.locked;
                            ov.clone()
                        });
                    if let Some(spec) = updated {
                        self.send(ClientMessage::UpsertOverlay(spec));
                    }
                }
            }
            if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
                if let Some(sel_id) = self.selected_overlay {
                    let is_locked = self
                        .local_overlays_draft
                        .iter()
                        .find(|o| o.id == sel_id)
                        .is_some_and(|o| o.transform.locked);
                    if is_locked {
                        self.status_msg = "Overlay is locked — unlock it (L) before deleting".into();
                    } else {
                        self.selected_overlay = None;
                        self.local_overlays_draft.retain(|o| o.id != sel_id);
                        if let Some(job) = self.shared_windows.remove(&sel_id) {
                            job.stop.store(true, Ordering::Relaxed);
                        }
                        self.send(ClientMessage::RemoveOverlay(sel_id));
                    }
                }
            }
        }

        // Top Chrome Bar (48px, Graphite #141415)
        let top_resp = egui::TopBottomPanel::top("op_top_bar")
            .exact_height(48.0)
            .frame(top_bar_frame())
            .show(ctx, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 8.0;
                    ui.label(
                        egui::RichText::new("Operator Desk")
                            .color(TEXT_PRIMARY)
                            .size(15.0)
                            .strong(),
                    );

                    bar_divider(ui);

                    ui.label(egui::RichText::new("Node").color(TEXT_MUTED).size(12.0));
                    let addr_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.server_addr).desired_width(124.0),
                    );
                    if addr_resp.changed() {
                        self.mark_config_dirty_debounced();
                    }
                    if addr_resp.lost_focus() && self.config_dirty_since.is_some() {
                        self.save_config_now(false);
                    }
                    ui.label(egui::RichText::new("Token").color(TEXT_MUTED).size(12.0));
                    let tok_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.token)
                            .password(true)
                            .desired_width(96.0),
                    );
                    if tok_resp.changed() {
                        self.mark_config_dirty_debounced();
                    }
                    if tok_resp.lost_focus() && self.config_dirty_since.is_some() {
                        self.save_config_now(false);
                    }

                    if self.client.is_some() {
                        if secondary_button(ui, "Disconnect").clicked() {
                            self.disconnect();
                        }
                    } else if primary_button(ui, "Connect", None).clicked() {
                        self.connect();
                    }

                    let upd_status = self.updater.status();
                    let has_update_badge = matches!(
                        upd_status,
                        UpdateStatus::UpdateAvailable(_) | UpdateStatus::ReadyToRestart { .. }
                    );

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 8.0;
                        if settings_top_button(ui, has_update_badge).clicked() {
                            self.settings_open = !self.settings_open;
                            if self.settings_open {
                                self.settings_paths_draft = self.remote_state.storage_paths.clone();
                                self.config_backups = OperatorConfig::list_backups();
                                self.config_backup_status.clear();
                            }
                        }
                        if connected {
                            let bypass = self.remote_state.clean_feed_bypass;
                            if bypass_button(ui, bypass, &cf_hk_label).clicked() {
                                self.send(ClientMessage::SetCleanFeedBypass(!bypass));
                            }
                            if hot_record_top_button(
                                ui,
                                self.remote_state.hot_record.recording,
                                self.remote_state.hot_record.recording_elapsed_secs,
                                &hr_hk_label,
                            )
                            .clicked()
                            {
                                self.send(ClientMessage::ToggleHotRecord);
                            }
                            if full_record_top_button(
                                ui,
                                self.remote_state.hot_record.full_recording,
                                self.remote_state.hot_record.full_recording_elapsed_secs,
                            )
                            .clicked()
                            {
                                self.send(ClientMessage::ToggleFullRecord);
                            }
                            if screenshot_top_button(ui).clicked() {
                                self.send(ClientMessage::TakeScreenshot);
                            }
                        }

                        let (state, text) = match &conn_status {
                            ConnectionStatus::Connected => (
                                TallyState::Live,
                                format!("{rtt:.0} ms · {:.0} fps", self.preview_fps),
                            ),
                            ConnectionStatus::Connecting => {
                                (TallyState::Standby, "Connecting".into())
                            }
                            ConnectionStatus::AuthFailed(e) => {
                                (TallyState::Alert, format!("Auth: {e}"))
                            }
                            ConnectionStatus::Disconnected => {
                                (TallyState::Offline, "Offline".into())
                            }
                        };
                        tally_badge(ui, state, &text);
                    });
                });
            });
        paint_bottom_hairline(ctx, top_resp.response.rect);

        // Left Sidebar: Overlays, Live Window Share & Inspector
        let left_resp = egui::SidePanel::left("op_overlays")
            .exact_width(288.0)
            .resizable(false)
            .frame(left_sidebar_frame())
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    let mut remove_id = None;
                    let mut upsert_list = Vec::new();

                    let overlay_count = self.local_overlays_draft.len();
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
                                Some(0) => self.add_text_overlay(),
                                Some(1) => self.paste_clipboard_image(),
                                Some(2) => self.load_image_file(),
                                _ => {}
                            }

                            ui.add_space(6.0);
                            if self.local_overlays_draft.is_empty() {
                                ui.label(
                                    egui::RichText::new(
                                        "No active layers. Add text, paste an image, or share a window.",
                                    )
                                    .color(TEXT_MUTED)
                                    .size(12.0),
                                );
                            } else {
                                ui.spacing_mut().item_spacing.y = 4.0;
                                for ov in &mut self.local_overlays_draft {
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
                                            upsert_list.push(ov.clone());
                                        }
                                        LayerRowAction::ToggleLock => {
                                            ov.transform.locked = !ov.transform.locked;
                                            upsert_list.push(ov.clone());
                                        }
                                        LayerRowAction::Delete => {
                                            if !ov.transform.locked {
                                                remove_id = Some(ov.id);
                                            }
                                        }
                                        LayerRowAction::None => {}
                                    }
                                }
                            }
                        },
                    );

                    ui.add_space(10.0);

                    let mut header_refresh = false;
                    let mut refresh_local_win = false;
                    let mut refresh_s2_win = false;
                    section_card(
                        ui,
                        "Live windows",
                        |ui| {
                            if secondary_button(ui, "Refresh").clicked() {
                                header_refresh = true;
                            }
                        },
                        |ui| {
                            ui.spacing_mut().item_spacing.y = 4.0;
                            ui.label(
                                egui::RichText::new("Share from this PC")
                                    .color(TEXT_MUTED)
                                    .size(11.5),
                            );
                            let cb_s3 = studio_combo_box(
                                ui,
                                "s3_win_share",
                                "Pick local window...",
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    let wins = self.local_windows.clone();
                                    if wins.is_empty() {
                                        ui.label(
                                            egui::RichText::new("No open windows found")
                                                .color(TEXT_MUTED)
                                                .size(11.5),
                                        );
                                    }
                                    for w in &wins {
                                        let label = truncate_label(&w.title, 34);
                                        ui.push_id(w.hwnd, |ui| {
                                            if combo_selectable_item(
                                                ui,
                                                false,
                                                rtl::ui_rich_text(&label, 12.0, TEXT_PRIMARY),
                                                Some(w.title.as_str()),
                                            )
                                            .clicked()
                                            {
                                                self.start_remote_window_share(w);
                                            }
                                        });
                                    }
                                },
                            );
                            let s3_open = cb_s3.inner.is_some();
                            if (!s3_open
                                && cb_s3.response.hovered()
                                && self.last_s3_win_refresh.elapsed()
                                    >= Duration::from_millis(1000))
                                || (s3_open
                                    && !self.s3_win_combo_was_open
                                    && self.last_s3_win_refresh.elapsed()
                                        >= Duration::from_millis(400))
                            {
                                refresh_local_win = true;
                            }
                            self.s3_win_combo_was_open = s3_open;

                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new("Capture on System 2")
                                    .color(TEXT_MUTED)
                                    .size(11.5),
                            );
                            let cb_s2 = studio_combo_box(
                                ui,
                                "s2_win_cap",
                                "Pick System 2 window...",
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    let wins = self.remote_state.local_windows.clone();
                                    if wins.is_empty() {
                                        let msg = if connected {
                                            "No System 2 windows found"
                                        } else {
                                            "Connect to Studio Node first"
                                        };
                                        ui.label(
                                            egui::RichText::new(msg)
                                                .color(TEXT_MUTED)
                                                .size(11.5),
                                        );
                                    }
                                    for w in &wins {
                                        let label = truncate_label(&w.title, 34);
                                        ui.push_id(w.hwnd, |ui| {
                                            if combo_selectable_item(
                                                ui,
                                                false,
                                                rtl::ui_rich_text(&label, 12.0, TEXT_PRIMARY),
                                                Some(w.title.as_str()),
                                            )
                                            .clicked()
                                            {
                                                let id = Uuid::new_v4();
                                                let spec = OverlaySpec {
                                                    id,
                                                    name: format!(
                                                        "[S2] {}",
                                                        truncate_label(&w.title, 22)
                                                    ),
                                                    kind: OverlayKind::LiveWindow {
                                                        source_label: w.title.clone(),
                                                        origin: WindowOrigin::LocalNode,
                                                    },
                                                    transform: OverlayTransform {
                                                        x: 0.14,
                                                        y: 0.14,
                                                        width: 0.42,
                                                        height: 0.42,
                                                        z_index: (self.local_overlays_draft.len()
                                                            as i32
                                                            + 1)
                                                            * 10,
                                                        ..Default::default()
                                                    },
                                                };
                                                self.send(ClientMessage::UpsertOverlay(
                                                    spec.clone(),
                                                ));
                                                self.send(ClientMessage::StartLocalWindowCapture {
                                                    overlay_id: id,
                                                    hwnd: w.hwnd,
                                                });
                                                self.local_overlays_draft.push(spec);
                                                self.selected_overlay = Some(id);
                                            }
                                        });
                                    }
                                },
                            );
                            let s2_open = cb_s2.inner.is_some();
                            if connected
                                && ((!s2_open
                                    && cb_s2.response.hovered()
                                    && self.last_s2_win_refresh.elapsed()
                                        >= Duration::from_millis(1500))
                                    || (s2_open
                                        && !self.s2_win_combo_was_open
                                        && self.last_s2_win_refresh.elapsed()
                                            >= Duration::from_millis(600)))
                            {
                                refresh_s2_win = true;
                            }
                            self.s2_win_combo_was_open = s2_open;
                        },
                    );
                    if header_refresh || refresh_local_win {
                        self.local_windows = enumerate_windows();
                        self.last_s3_win_refresh = Instant::now();
                    }
                    if connected && (header_refresh || refresh_s2_win) {
                        self.send(ClientMessage::RefreshWindows);
                        self.last_s2_win_refresh = Instant::now();
                    }

                    if let Some(id) = remove_id {
                        self.local_overlays_draft.retain(|o| o.id != id);
                        if let Some(job) = self.shared_windows.remove(&id) {
                            job.stop.store(true, Ordering::Relaxed);
                        }
                        self.send(ClientMessage::RemoveOverlay(id));
                        if self.selected_overlay == Some(id) {
                            self.selected_overlay = None;
                        }
                    }

                    if let Some(sel_id) = self.selected_overlay {
                        if let Some(ov) =
                            self.local_overlays_draft.iter_mut().find(|o| o.id == sel_id)
                        {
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
                                        upsert_list.push(ov.clone());
                                    }
                                },
                            );
                        }
                    }

                    for spec in upsert_list {
                        self.send(ClientMessage::UpsertOverlay(spec));
                    }
                });
            });

        paint_right_hairline(ctx, left_resp.response.rect);

        // Right Sidebar: Remote Node Hardware Controls
        let right_resp = egui::SidePanel::right("op_remote_io")
            .exact_width(276.0)
            .resizable(false)
            .frame(right_sidebar_frame())
            .show(ctx, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.add_enabled_ui(connected, |ui| {
                        section_card(
                        ui,
                        "Video input",
                        |ui| {
                            if secondary_button(ui, "Refresh").clicked() {
                                self.send(ClientMessage::RefreshDevices);
                            }
                        },
                        |ui| {
                            let cur_vid = &self.remote_state.active_video_device;
                            let cur_vid_name = self
                                .remote_state
                                .video_devices
                                .iter()
                                .find(|d| &d.id == cur_vid)
                                .map(|d| d.name.as_str())
                                .unwrap_or("No signal");
                            studio_combo_box(
                                ui,
                                "r_vid",
                                cur_vid_name,
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    for d in &self.remote_state.video_devices {
                                        if combo_selectable_item(
                                            ui,
                                            &d.id == cur_vid,
                                            &d.name,
                                            Some(d.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            self.send(ClientMessage::SelectVideoDevice(Some(
                                                d.id.clone(),
                                            )));
                                        }
                                    }
                                },
                            );
                        },
                    );

                    ui.add_space(10.0);

                    let mut a_in = self.remote_state.active_audio_input.clone();
                    let mut a_out = self.remote_state.active_audio_output.clone();
                    let mut passthrough = self.remote_state.audio_passthrough;
                    let mut gain = if connected {
                        self.remote_state.audio_gain
                    } else {
                        1.0
                    };
                    let mut muted = self.remote_state.audio_muted;
                    let mut mon_out = self.remote_state.monitor_output.clone();
                    let mut mon_enabled = self.remote_state.monitor_enabled;
                    let mut mon_gain = if connected {
                        self.remote_state.monitor_gain
                    } else {
                        1.0
                    };
                    let mut mon_muted = self.remote_state.monitor_muted;
                    let mut audio_dirty = false;
                    let peak = self.remote_state.audio_peak_level.clamp(0.0, 1.0);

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
                                "r_audio_in",
                                a_in.as_deref().unwrap_or("None").to_owned(),
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    if combo_selectable_item(ui, a_in.is_none(), "None", None)
                                        .clicked()
                                    {
                                        a_in = None;
                                        audio_dirty = true;
                                    }
                                    for d in &self.remote_state.audio_inputs {
                                        if combo_selectable_item(
                                            ui,
                                            a_in.as_deref() == Some(&d.name),
                                            &d.name,
                                            Some(d.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            a_in = Some(d.name.clone());
                                            audio_dirty = true;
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
                                    audio_dirty = true;
                                }
                                if ui.checkbox(&mut muted, "Mute").changed() {
                                    audio_dirty = true;
                                }
                            });
                            studio_combo_box(
                                ui,
                                "r_audio_out",
                                a_out.as_deref().unwrap_or("System default").to_owned(),
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    if combo_selectable_item(
                                        ui,
                                        a_out.is_none(),
                                        "System default",
                                        None,
                                    )
                                    .clicked()
                                    {
                                        a_out = None;
                                        audio_dirty = true;
                                    }
                                    for d in &self.remote_state.audio_outputs {
                                        if combo_selectable_item(
                                            ui,
                                            a_out.as_deref() == Some(&d.name),
                                            &d.name,
                                            Some(d.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            a_out = Some(d.name.clone());
                                            audio_dirty = true;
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
                                audio_dirty = true;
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
                                    audio_dirty = true;
                                }
                                if ui.checkbox(&mut mon_muted, "Mute").changed() {
                                    audio_dirty = true;
                                }
                            });
                            studio_combo_box(
                                ui,
                                "r_mon_audio_out",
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
                                        audio_dirty = true;
                                    }
                                    for d in &self.remote_state.audio_outputs {
                                        if combo_selectable_item(
                                            ui,
                                            mon_out.as_deref() == Some(&d.name),
                                            &d.name,
                                            Some(d.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            mon_out = Some(d.name.clone());
                                            audio_dirty = true;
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
                                audio_dirty = true;
                            }
                            if passthrough
                                && mon_enabled
                                && outputs_resolve_same(
                                    a_out.as_deref(),
                                    mon_out.as_deref(),
                                    &self.remote_state.audio_outputs,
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

                    if audio_dirty {
                        self.send(ClientMessage::SetAudioConfig {
                            input: a_in,
                            output: a_out,
                            passthrough,
                            gain,
                            muted,
                            monitor_output: mon_out,
                            monitor_enabled: mon_enabled,
                            monitor_gain: mon_gain,
                            monitor_muted: mon_muted,
                        });
                    }

                    ui.add_space(10.0);

                    let mut tb_in = self.remote_state.talkback_input.clone();
                    let mut tb_out = self.remote_state.talkback_output.clone();
                    let mut tb_enabled = self.remote_state.talkback_enabled;
                    let mut tb_ptt = self.remote_state.talkback_push_to_talk;
                    let tb_live = self.remote_state.talkback_live;
                    let mut tb_gain = if connected {
                        self.remote_state.talkback_gain
                    } else {
                        1.0
                    };
                    let mut tb_duck = if connected {
                        self.remote_state.talkback_ducking
                    } else {
                        0.5
                    };
                    let tb_peak = self.remote_state.talkback_peak_level.clamp(0.0, 1.0);
                    let mut tb_dirty = false;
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
                                "r_tb_mic_in",
                                tb_in.as_deref().unwrap_or("None").to_owned(),
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    if combo_selectable_item(ui, tb_in.is_none(), "None", None)
                                        .clicked()
                                    {
                                        tb_in = None;
                                        tb_enabled = false;
                                        tb_dirty = true;
                                    }
                                    for d in &self.remote_state.audio_inputs {
                                        if combo_selectable_item(
                                            ui,
                                            tb_in.as_deref() == Some(&d.name),
                                            &d.name,
                                            Some(d.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            tb_in = Some(d.name.clone());
                                            tb_dirty = true;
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
                                "r_tb_out",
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
                                        tb_dirty = true;
                                    }
                                    for d in &self.remote_state.audio_outputs {
                                        if combo_selectable_item(
                                            ui,
                                            tb_out.as_deref() == Some(&d.name),
                                            &d.name,
                                            Some(d.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            tb_out = Some(d.name.clone());
                                            tb_dirty = true;
                                        }
                                    }
                                },
                            );

                            if ui.checkbox(&mut tb_ptt, "Push-to-talk (hold)").changed() {
                                tb_dirty = true;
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
                                tb_dirty = true;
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
                                tb_dirty = true;
                            }
                            if ui
                                .add(
                                    egui::Slider::new(&mut tb_duck, 0.0..=1.0)
                                        .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                        .text("Ducking"),
                                )
                                .changed()
                            {
                                tb_dirty = true;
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

                    if tb_dirty {
                        if !tb_ptt || tb_in.is_none() {
                            new_ui_ptt = false;
                            self.hotkey_ptt_held = false;
                        }
                        self.send(ClientMessage::SetTalkbackConfig {
                            input: tb_in,
                            output: tb_out,
                            enabled: tb_enabled,
                            push_to_talk: tb_ptt,
                            gain: tb_gain,
                            ducking: tb_duck,
                        });
                    }
                    if new_ui_ptt != self.ui_ptt_held {
                        self.ui_ptt_held = new_ui_ptt;
                        if connected {
                            self.send(ClientMessage::SetTalkbackPtt(
                                self.ui_ptt_held || self.hotkey_ptt_held,
                            ));
                        }
                    }

                    ui.add_space(10.0);

                    let mut proj_idx = self.remote_state.projector_monitor_index;
                    let mut proj_on = self.remote_state.projector_enabled;
                    let mut proj_top = self.remote_state.projector_topmost;
                    let mut clip = self.remote_state.confine_cursor_to_primary;
                    let mut proj_dirty = false;

                    let proj_was_on = proj_on;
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
                            let mon_name = self
                                .remote_state
                                .monitors
                                .get(proj_idx)
                                .map(|m| m.name.as_str())
                                .unwrap_or("No monitor");
                            studio_combo_box(
                                ui,
                                "r_mon",
                                mon_name,
                                (ui.available_width() - 2.0).max(120.0),
                                |ui| {
                                    for m in &self.remote_state.monitors {
                                        if combo_selectable_item(
                                            ui,
                                            proj_idx == m.index,
                                            &m.name,
                                            Some(m.name.as_str()),
                                        )
                                        .clicked()
                                        {
                                            proj_idx = m.index;
                                            proj_dirty = true;
                                        }
                                    }
                                },
                            );
                            if ui.checkbox(&mut proj_top, "Always on top").changed() {
                                proj_dirty = true;
                            }
                            if ui
                                .checkbox(&mut clip, "Hide S2 cursor on Display 2")
                                .on_hover_text(
                                    "Keeps System 2's mouse cursor off the monitor sent to System 1 (works globally)",
                                )
                                .changed()
                            {
                                proj_dirty = true;
                            }
                            if clip && self.remote_state.monitors.len() < 2 {
                                ui.label(
                                    egui::RichText::new("Connect a 2nd monitor on System 2 to shield cursor")
                                        .color(TEXT_MUTED)
                                        .size(10.5),
                                );
                            }
                            ui.add_space(6.0);
                            let full_w = ui.available_width();
                            if proj_on {
                                if secondary_button_full(ui, "Close projector", full_w).clicked() {
                                    proj_on = false;
                                    proj_dirty = true;
                                }
                            } else if primary_button(ui, "Open clean projector", Some(full_w))
                                .clicked()
                            {
                                proj_on = true;
                                proj_dirty = true;
                            }
                        },
                    );

                    if proj_dirty {
                        self.send(ClientMessage::SetProjector {
                            enabled: proj_on,
                            monitor_index: proj_idx,
                            topmost: proj_top,
                            confine_cursor_to_primary: clip,
                        });
                    }
                    ui.add_space(10.0);

                    let hr_action = hot_record_whisper_card(
                        ui,
                        &self.remote_state.hot_record,
                        &self.remote_state.audio_inputs,
                        self.remote_state.record_audio_input.as_deref(),
                        &hr_hk_label,
                        false,
                    );
                    match hr_action {
                        HotRecordUiAction::None | HotRecordUiAction::BrowseLocalModel => {}
                        HotRecordUiAction::ToggleRecord => {
                            self.send(ClientMessage::ToggleHotRecord);
                        }
                        HotRecordUiAction::ToggleFullRecord => {
                            self.send(ClientMessage::ToggleFullRecord);
                        }
                        HotRecordUiAction::SetAutoFullRecord(auto) => {
                            self.send(ClientMessage::SetAutoFullRecord(auto));
                        }
                        HotRecordUiAction::SetRecordAudioInput(rec_in) => {
                            self.send(ClientMessage::SetRecordAudioInput(rec_in));
                        }
                        HotRecordUiAction::UpdateConfig {
                            model_id,
                            custom_model_path,
                            language,
                            use_cuda,
                            auto_transcribe,
                        } => {
                            self.send(ClientMessage::SetWhisperConfig {
                                model_id,
                                custom_model_path,
                                language,
                                use_cuda,
                                auto_transcribe,
                            });
                        }
                        HotRecordUiAction::DownloadModel(id) => {
                            self.send(ClientMessage::DownloadWhisperModel(id));
                        }
                        HotRecordUiAction::DownloadRuntime { cuda } => {
                            self.send(ClientMessage::DownloadWhisperRuntime { cuda });
                        }
                        HotRecordUiAction::CopyText(text) => {
                            ctx.copy_text(text);
                            self.status_msg = "Copied transcript to clipboard".into();
                        }
                        HotRecordUiAction::AddTextOverlay(text) => {
                            self.add_transcript_overlay(text);
                        }
                        HotRecordUiAction::ClearHistory => {
                            self.send(ClientMessage::ClearTranscriptHistory);
                        }
                    }

                    ui.add_space(10.0);

                    let shot_thumb = self
                        .latest_screenshot_tex
                        .as_ref()
                        .map(|(t, w, h)| (t.id(), *w, *h));
                    match screenshots_card(
                        ui,
                        &self.remote_state.screenshots,
                        shot_thumb,
                        false,
                    ) {
                        ScreenshotUiAction::None | ScreenshotUiAction::OpenFolder => {}
                        ScreenshotUiAction::TakeScreenshot => {
                            self.send(ClientMessage::TakeScreenshot);
                        }
                        ScreenshotUiAction::CopyScreenshot(id) => {
                            self.send(ClientMessage::RequestScreenshotData {
                                id,
                                copy_to_clipboard: true,
                            });
                        }
                        ScreenshotUiAction::AddAsOverlay(id) => {
                            self.pending_overlay_screenshot = Some(id);
                            self.send(ClientMessage::RequestScreenshotData {
                                id,
                                copy_to_clipboard: false,
                            });
                        }
                        ScreenshotUiAction::ClearHistory => {
                            self.send(ClientMessage::ClearScreenshotHistory);
                            self.latest_screenshot_tex = None;
                        }
                    }
                    }); // end add_enabled_ui(connected)

                    ui.add_space(10.0);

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
                                self.config.clean_feed_hotkey.as_ref(),
                                self.recording_hotkey == Some(HotkeySlot::CleanFeed),
                                hk_status.clean_feed_active,
                                hk_status.clean_feed_error.as_deref(),
                            ) {
                                HotkeyRowAction::StartRecord => {
                                    self.recording_hotkey = Some(HotkeySlot::CleanFeed);
                                    self.sync_hotkeys();
                                }
                                HotkeyRowAction::Clear => {
                                    self.config.clean_feed_hotkey = None;
                                    self.save_config();
                                    self.sync_hotkeys();
                                }
                                HotkeyRowAction::None => {}
                            }
                            match hotkey_row(
                                ui,
                                "Talkback",
                                self.config.talkback_hotkey.as_ref(),
                                self.recording_hotkey == Some(HotkeySlot::Talkback),
                                hk_status.talkback_active,
                                hk_status.talkback_error.as_deref(),
                            ) {
                                HotkeyRowAction::StartRecord => {
                                    self.recording_hotkey = Some(HotkeySlot::Talkback);
                                    self.sync_hotkeys();
                                }
                                HotkeyRowAction::Clear => {
                                    self.config.talkback_hotkey = None;
                                    self.save_config();
                                    self.sync_hotkeys();
                                }
                                HotkeyRowAction::None => {}
                            }
                            match hotkey_row(
                                ui,
                                "Hot record",
                                self.config.hot_record_hotkey.as_ref(),
                                self.recording_hotkey == Some(HotkeySlot::HotRecord),
                                hk_status.hot_record_active,
                                hk_status.hot_record_error.as_deref(),
                            ) {
                                HotkeyRowAction::StartRecord => {
                                    self.recording_hotkey = Some(HotkeySlot::HotRecord);
                                    self.sync_hotkeys();
                                }
                                HotkeyRowAction::Clear => {
                                    self.config.hot_record_hotkey = None;
                                    self.save_config();
                                    self.sync_hotkeys();
                                }
                                HotkeyRowAction::None => {}
                            }
                        },
                    );

                    ui.add_space(10.0);
                    ui.label(
                        egui::RichText::new(&self.status_msg)
                            .color(TEXT_SECONDARY)
                            .size(11.5),
                    );
                });
            });

        paint_left_hairline(ctx, right_resp.response.rect);

        // Center Calibrated Program Monitor (#0B0B0C)
        egui::CentralPanel::default()
            .frame(monitor_frame())
            .show(ctx, |ui| {
                let tel = &self.remote_state.telemetry;
                let cap_ar = if tel.capture_width > 0 && tel.capture_height > 0 {
                    tel.capture_width as f32 / tel.capture_height as f32
                } else {
                    16.0 / 9.0
                };
                let telemetry = MonitorTelemetryBar {
                    format_label: if tel.pixel_format.is_empty() {
                        "—"
                    } else {
                        &tel.pixel_format
                    },
                    resolution_label: if tel.capture_width > 0 {
                        format!("{}×{}", tel.capture_width, tel.capture_height)
                    } else {
                        "—".into()
                    },
                    fps_label: format!("{:.0}/{:.0} fps", tel.capture_fps, self.preview_fps),
                    latency_label: format!("{rtt:.0} ms RTT"),
                    clean_feed_bypass: self.remote_state.clean_feed_bypass,
                    clean_feed_hotkey_label: &cf_hk_label,
                };
                let outcome = draw_program_monitor(
                    ui,
                    self.preview_tex.as_ref().map(|t| t.id()),
                    cap_ar,
                    &mut self.local_overlays_draft,
                    &mut self.selected_overlay,
                    &mut self.drag_state,
                    &mut self.monitor_view,
                    false,
                    &telemetry,
                    if connected {
                        "Waiting for video frame"
                    } else {
                        "Not connected to Studio Node"
                    },
                    if connected {
                        "Verify capture source on System 2"
                    } else {
                        "Enter System 2 IP:Port and Token in the top bar"
                    },
                );

                if let Some(drag_id) = outcome.updated_overlay {
                    if self.last_drag_send.elapsed() >= Duration::from_millis(33) {
                        if let Some(ov) = self
                            .local_overlays_draft
                            .iter()
                            .find(|o| o.id == drag_id)
                            .cloned()
                        {
                            self.send(ClientMessage::UpsertOverlay(ov));
                            self.last_drag_send = Instant::now();
                        }
                    }
                }
                if let Some(done_id) = outcome.drag_finished_id {
                    if let Some(ov) = self
                        .local_overlays_draft
                        .iter()
                        .find(|o| o.id == done_id)
                        .cloned()
                    {
                        self.send(ClientMessage::UpsertOverlay(ov));
                    }
                }
            });

        if self.settings_open {
            let upd_status = self.updater.status();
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
                UpdateStatus::Downloading { version, progress } => UpdaterStatusView::Downloading {
                    version: version.as_str(),
                    progress: *progress,
                },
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
                connected,
                false,
                ConfigBackupView {
                    config_filename: "operator_config.json",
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
            match act {
                SettingsUiAction::None
                | SettingsUiAction::BrowsePath(_)
                | SettingsUiAction::OpenFolder(_) => {}
                SettingsUiAction::AutoCommitPaths => {
                    if connected {
                        let normalized = self.settings_paths_draft.clone().normalized();
                        if normalized != self.remote_state.storage_paths {
                            self.settings_paths_draft = normalized.clone();
                            self.send(ClientMessage::SetStoragePaths(normalized));
                            self.status_msg = "Auto-saved storage paths to Studio Node".into();
                        }
                    }
                }
                SettingsUiAction::SavePaths => {
                    let normalized = self.settings_paths_draft.clone().normalized();
                    self.settings_paths_draft = normalized.clone();
                    self.send(ClientMessage::SetStoragePaths(normalized));
                    self.status_msg = "Sent storage paths to Studio Node".into();
                }
                SettingsUiAction::ResetPaths => {
                    let defaults = StoragePaths::default();
                    self.settings_paths_draft = defaults.clone();
                    self.send(ClientMessage::SetStoragePaths(defaults));
                    self.status_msg = "Reset storage paths to defaults".into();
                }
                SettingsUiAction::SaveConfigNow => {
                    self.save_config_now(true);
                    if connected {
                        let normalized = self.settings_paths_draft.clone().normalized();
                        if normalized != self.remote_state.storage_paths {
                            self.settings_paths_draft = normalized.clone();
                            self.send(ClientMessage::SetStoragePaths(normalized));
                        }
                    }
                }
                SettingsUiAction::RestoreBackup(path) => {
                    match OperatorConfig::restore_backup(Path::new(&path)) {
                        Ok(cfg) => self.apply_restored_config(cfg),
                        Err(e) => {
                            self.config_backup_status = format!("Restore failed: {e}");
                            self.status_msg = self.config_backup_status.clone();
                        }
                    }
                }
                SettingsUiAction::OpenBackupsFolder => {
                    open_folder(&OperatorConfig::backups_dir());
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
                    self.disconnect();
                    match relaunch_current_exe() {
                        Ok(()) => {
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                        }
                        Err(e) => {
                            self.status_msg = format!("Restart failed: {e}");
                        }
                    }
                }
            }
        }
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if self.config_dirty_since.is_some() {
            self.save_config_now(false);
        }
    }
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

fn main() -> eframe::Result<()> {
    cleanup_old_update_backups();
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Operator Desk")
            .with_inner_size([1280.0, 720.0])
            .with_min_inner_size([960.0, 560.0]),
        ..Default::default()
    };

    eframe::run_native(
        "operator-desk",
        native_options,
        Box::new(|cc| Ok(Box::new(OperatorApp::new(cc)))),
    )
}
