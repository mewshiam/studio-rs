use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

use capture_win::window_capture::{capture_window_rgba, downscale_rgba, enumerate_windows};
use eframe::egui;
use image::ImageEncoder;
use net_transport::client::{ConnectionStatus, OperatorClient};
use protocol::{
    ClientMessage, NodeStateSnapshot, OverlayId, OverlayKind, OverlaySpec, OverlayTransform,
    WindowInfo, WindowOrigin, DEFAULT_PORT,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
struct OperatorConfig {
    server_addr: String,
    token: String,
}

impl Default for OperatorConfig {
    fn default() -> Self {
        Self {
            server_addr: format!("127.0.0.1:{DEFAULT_PORT}"),
            token: String::new(),
        }
    }
}

impl OperatorConfig {
    fn load() -> Self {
        std::fs::read_to_string("operator_config.json")
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default()
    }

    fn save(&self) {
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write("operator_config.json", s);
        }
    }
}

#[derive(Clone, Copy)]
enum DragMode {
    Move,
    ResizeBottomRight,
}

struct ActiveDrag {
    id: OverlayId,
    mode: DragMode,
    start_mouse: egui::Pos2,
    start_transform: OverlayTransform,
}

struct SharedWindowJob {
    stop: Arc<AtomicBool>,
}

struct OperatorApp {
    server_addr: String,
    token: String,
    client: Option<Arc<OperatorClient>>,

    remote_state: NodeStateSnapshot,
    local_overlays_draft: Vec<OverlaySpec>,
    selected_overlay: Option<OverlayId>,
    last_state_sync: Instant,
    last_drag_send: Instant,
    drag_state: Option<ActiveDrag>,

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
}

impl OperatorApp {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let mut visuals = egui::Visuals::dark();
        visuals.window_fill = egui::Color32::from_rgb(18, 22, 30);
        visuals.panel_fill = egui::Color32::from_rgb(20, 24, 33);
        cc.egui_ctx.set_visuals(visuals);

        let cfg = OperatorConfig::load();
        let (shared_frame_tx, shared_frame_rx) = std::sync::mpsc::sync_channel(8);

        Self {
            server_addr: cfg.server_addr,
            token: cfg.token,
            client: None,
            remote_state: NodeStateSnapshot::default(),
            local_overlays_draft: Vec::new(),
            selected_overlay: None,
            last_state_sync: Instant::now(),
            last_drag_send: Instant::now(),
            drag_state: None,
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
            status_msg: "Enter System 2 IP:Port and Token to connect".into(),
        }
    }

    fn connect(&mut self) {
        self.disconnect();
        let addr = self.server_addr.trim().to_string();
        let tok = self.token.trim().to_string();
        OperatorConfig {
            server_addr: addr.clone(),
            token: tok.clone(),
        }
        .save();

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
            // Avoid overwriting active drag/typing state every tick
            if self.drag_state.is_none() && self.last_state_sync.elapsed() > Duration::from_millis(250)
            {
                if !ctx.wants_keyboard_input() {
                    self.local_overlays_draft = snap.overlays.clone();
                }
                self.last_state_sync = Instant::now();
            }
            self.remote_state = snap;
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
    }
}

impl eframe::App for OperatorApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.poll_network(ctx);
        ctx.request_repaint_after(Duration::from_millis(16));

        if !ctx.wants_keyboard_input()
            && ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V))
        {
            self.paste_clipboard_image();
        }

        let conn_status = self
            .client
            .as_ref()
            .map(|c| c.status())
            .unwrap_or(ConnectionStatus::Disconnected);
        let rtt = self.client.as_ref().map(|c| c.rtt_ms()).unwrap_or(0.0);

        // Top connection bar
        egui::TopBottomPanel::top("op_top_bar").show(ctx, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.heading("OPERATOR DESK");
                ui.separator();

                ui.label("Node:");
                ui.add(egui::TextEdit::singleline(&mut self.server_addr).desired_width(140.0));
                ui.label("Token:");
                ui.add(
                    egui::TextEdit::singleline(&mut self.token)
                        .password(true)
                        .desired_width(110.0),
                );

                let connected = matches!(conn_status, ConnectionStatus::Connected);
                if self.client.is_some() {
                    if ui.button("Disconnect").clicked() {
                        self.disconnect();
                    }
                } else if ui.button("Connect").clicked() {
                    self.connect();
                }

                let (badge_color, badge_text) = match &conn_status {
                    ConnectionStatus::Connected => (
                        egui::Color32::from_rgb(48, 209, 118),
                        format!("● Connected ({rtt:.0}ms | {:.0}fps)", self.preview_fps),
                    ),
                    ConnectionStatus::Connecting => {
                        (egui::Color32::from_rgb(240, 180, 50), "● Connecting...".into())
                    }
                    ConnectionStatus::AuthFailed(e) => {
                        (egui::Color32::from_rgb(235, 70, 70), format!("● Auth failed: {e}"))
                    }
                    ConnectionStatus::Disconnected => {
                        (egui::Color32::from_rgb(150, 155, 170), "● Offline".into())
                    }
                };
                ui.colored_label(badge_color, badge_text);

                if connected {
                    ui.separator();
                    let bypass = self.remote_state.clean_feed_bypass;
                    let btn = egui::Button::new(if bypass {
                        "CLEAN FEED: ON"
                    } else {
                        "Clean Feed Bypass"
                    })
                    .fill(if bypass {
                        egui::Color32::from_rgb(190, 55, 55)
                    } else {
                        egui::Color32::from_rgb(45, 52, 68)
                    });
                    if ui.add(btn).clicked() {
                        self.send(ClientMessage::SetCleanFeedBypass(!bypass));
                    }
                }
            });
        });

        // Left panel: Overlays & window sharing
        egui::SidePanel::left("op_overlays")
            .default_width(300.0)
            .show(ctx, |ui| {
                ui.heading("Overlays");
                ui.horizontal_wrapped(|ui| {
                    if ui.button("+ Text").clicked() {
                        self.add_text_overlay();
                    }
                    if ui.button("+ Paste Image").clicked() {
                        self.paste_clipboard_image();
                    }
                    if ui.button("+ Image File").clicked() {
                        self.load_image_file();
                    }
                });
                ui.separator();

                ui.horizontal(|ui| {
                    ui.strong("Share Window (This PC)");
                    if ui.small_button("↻").clicked() {
                        self.local_windows = enumerate_windows();
                    }
                });
                egui::ComboBox::from_id_salt("s3_win_share")
                    .selected_text("Pick local window...")
                    .width(270.0)
                    .show_ui(ui, |ui| {
                        let wins = self.local_windows.clone();
                        for w in &wins {
                            if ui
                                .selectable_label(false, truncate_label(&w.title, 38))
                                .clicked()
                            {
                                self.start_remote_window_share(w);
                            }
                        }
                    });

                ui.add_space(6.0);
                ui.strong("Capture Window (System 2)");
                egui::ComboBox::from_id_salt("s2_win_cap")
                    .selected_text("Pick System 2 window...")
                    .width(270.0)
                    .show_ui(ui, |ui| {
                        let wins = self.remote_state.local_windows.clone();
                        for w in &wins {
                            if ui
                                .selectable_label(false, truncate_label(&w.title, 38))
                                .clicked()
                            {
                                let id = Uuid::new_v4();
                                let spec = OverlaySpec {
                                    id,
                                    name: format!("[S2] {}", truncate_label(&w.title, 24)),
                                    kind: OverlayKind::LiveWindow {
                                        source_label: w.title.clone(),
                                        origin: WindowOrigin::LocalNode,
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
                                self.send(ClientMessage::StartLocalWindowCapture {
                                    overlay_id: id,
                                    hwnd: w.hwnd,
                                });
                                self.local_overlays_draft.push(spec);
                                self.selected_overlay = Some(id);
                            }
                        }
                    });

                ui.separator();
                let mut remove_id = None;
                let mut upsert_list = Vec::new();

                egui::ScrollArea::vertical()
                    .max_height(200.0)
                    .show(ui, |ui| {
                        for ov in &mut self.local_overlays_draft {
                            let selected = self.selected_overlay == Some(ov.id);
                            ui.horizontal(|ui| {
                                if ui.checkbox(&mut ov.transform.visible, "").changed() {
                                    upsert_list.push(ov.clone());
                                }
                                if ui.selectable_label(selected, &ov.name).clicked() {
                                    self.selected_overlay = Some(ov.id);
                                }
                                ui.with_layout(
                                    egui::Layout::right_to_left(egui::Align::Center),
                                    |ui| {
                                        if ui.small_button("✕").clicked() {
                                            remove_id = Some(ov.id);
                                        }
                                    },
                                );
                            });
                        }
                    });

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
                    if let Some(ov) = self.local_overlays_draft.iter_mut().find(|o| o.id == sel_id)
                    {
                        let mut dirty = false;
                        ui.separator();
                        ui.strong("Inspector");
                        if ui.text_edit_singleline(&mut ov.name).changed() {
                            dirty = true;
                        }
                        if let OverlayKind::Text {
                            content,
                            font_size,
                            text_color,
                            bg_color,
                            padding,
                        } = &mut ov.kind
                        {
                            ui.label("Text (English / فارسی):");
                            if ui.text_edit_multiline(content).changed() {
                                dirty = true;
                            }
                            if ui
                                .add(egui::Slider::new(font_size, 12.0..=120.0).text("Font"))
                                .changed()
                            {
                                dirty = true;
                            }
                            if ui
                                .add(egui::Slider::new(padding, 0.0..=48.0).text("Padding"))
                                .changed()
                            {
                                dirty = true;
                            }
                            ui.horizontal(|ui| {
                                ui.label("Text");
                                if ui
                                    .color_edit_button_srgba_unmultiplied(text_color)
                                    .changed()
                                {
                                    dirty = true;
                                }
                                ui.label("BG");
                                if ui
                                    .color_edit_button_srgba_unmultiplied(bg_color)
                                    .changed()
                                {
                                    dirty = true;
                                }
                            });
                        }
                        if ui
                            .add(
                                egui::Slider::new(&mut ov.transform.opacity, 0.0..=1.0)
                                    .text("Opacity"),
                            )
                            .changed()
                        {
                            dirty = true;
                        }
                        ui.horizontal(|ui| {
                            if ui
                                .checkbox(&mut ov.transform.show_on_projector, "On Display 2")
                                .changed()
                            {
                                dirty = true;
                            }
                            if ui.small_button("Z+").clicked() {
                                ov.transform.z_index += 10;
                                dirty = true;
                            }
                            if ui.small_button("Z-").clicked() {
                                ov.transform.z_index -= 10;
                                dirty = true;
                            }
                        });
                        ui.collapsing("Crop", |ui| {
                            for (idx, label) in
                                ["Left", "Top", "Right", "Bottom"].iter().enumerate()
                            {
                                if ui
                                    .add(
                                        egui::Slider::new(&mut ov.transform.crop[idx], 0.0..=0.45)
                                            .text(*label),
                                    )
                                    .changed()
                                {
                                    dirty = true;
                                }
                            }
                        });
                        if dirty {
                            upsert_list.push(ov.clone());
                        }
                    }
                }

                for spec in upsert_list {
                    self.send(ClientMessage::UpsertOverlay(spec));
                }
            });

        // Right panel: Remote Node Hardware Controls
        egui::SidePanel::right("op_remote_io")
            .default_width(280.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Remote Node");
                    if ui.button("Refresh").clicked() {
                        self.send(ClientMessage::RefreshDevices);
                    }
                });
                ui.separator();

                let tel = &self.remote_state.telemetry;
                ui.label(format!(
                    "Signal: {} {}x{} @ {:.0}fps",
                    tel.pixel_format, tel.capture_width, tel.capture_height, tel.capture_fps
                ));
                ui.label(format!(
                    "Node Render: {:.0}fps | Latency: {:.1}ms",
                    tel.render_fps, tel.frame_latency_ms
                ));
                ui.separator();

                ui.strong("Video Input (System 2)");
                let cur_vid = &self.remote_state.active_video_device;
                let cur_vid_name = self
                    .remote_state
                    .video_devices
                    .iter()
                    .find(|d| &d.id == cur_vid)
                    .map(|d| d.name.as_str())
                    .unwrap_or("—");
                egui::ComboBox::from_id_salt("r_vid")
                    .selected_text(cur_vid_name)
                    .width(250.0)
                    .show_ui(ui, |ui| {
                        for d in &self.remote_state.video_devices {
                            if ui.selectable_label(&d.id == cur_vid, &d.name).clicked() {
                                self.send(ClientMessage::SelectVideoDevice(Some(d.id.clone())));
                            }
                        }
                    });

                ui.add_space(10.0);
                ui.strong("Audio Mixer (System 2)");
                let mut a_in = self.remote_state.active_audio_input.clone();
                let mut a_out = self.remote_state.active_audio_output.clone();
                let mut passthrough = self.remote_state.audio_passthrough;
                let mut gain = self.remote_state.audio_gain;
                let mut muted = self.remote_state.audio_muted;
                let mut audio_dirty = false;

                egui::ComboBox::from_label("In")
                    .selected_text(a_in.as_deref().unwrap_or("None"))
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(a_in.is_none(), "None").clicked() {
                            a_in = None;
                            audio_dirty = true;
                        }
                        for d in &self.remote_state.audio_inputs {
                            if ui
                                .selectable_label(a_in.as_deref() == Some(&d.name), &d.name)
                                .clicked()
                            {
                                a_in = Some(d.name.clone());
                                audio_dirty = true;
                            }
                        }
                    });

                egui::ComboBox::from_label("Out")
                    .selected_text(a_out.as_deref().unwrap_or("Default"))
                    .width(210.0)
                    .show_ui(ui, |ui| {
                        if ui.selectable_label(a_out.is_none(), "Default").clicked() {
                            a_out = None;
                            audio_dirty = true;
                        }
                        for d in &self.remote_state.audio_outputs {
                            if ui
                                .selectable_label(a_out.as_deref() == Some(&d.name), &d.name)
                                .clicked()
                            {
                                a_out = Some(d.name.clone());
                                audio_dirty = true;
                            }
                        }
                    });

                if ui.checkbox(&mut passthrough, "Audio Passthrough").changed() {
                    audio_dirty = true;
                }
                ui.horizontal(|ui| {
                    if ui.checkbox(&mut muted, "Mute").changed() {
                        audio_dirty = true;
                    }
                    if ui
                        .add(egui::Slider::new(&mut gain, 0.0..=2.0).text("Gain"))
                        .changed()
                    {
                        audio_dirty = true;
                    }
                });
                let peak = self.remote_state.audio_peak_level.clamp(0.0, 1.0);
                ui.add(egui::ProgressBar::new(peak).desired_height(10.0));
                if audio_dirty {
                    self.send(ClientMessage::SetAudioConfig {
                        input: a_in,
                        output: a_out,
                        passthrough,
                        gain,
                        muted,
                    });
                }

                ui.add_space(12.0);
                ui.strong("Display 2 Projector");
                let mut proj_idx = self.remote_state.projector_monitor_index;
                let mut proj_on = self.remote_state.projector_enabled;
                let mut proj_top = self.remote_state.projector_topmost;
                let mut clip = self.remote_state.confine_cursor_to_primary;
                let mut proj_dirty = false;

                let mon_name = self
                    .remote_state
                    .monitors
                    .get(proj_idx)
                    .map(|m| m.name.as_str())
                    .unwrap_or("—");
                egui::ComboBox::from_id_salt("r_mon")
                    .selected_text(mon_name)
                    .width(250.0)
                    .show_ui(ui, |ui| {
                        for m in &self.remote_state.monitors {
                            if ui.selectable_label(proj_idx == m.index, &m.name).clicked() {
                                proj_idx = m.index;
                                proj_dirty = true;
                            }
                        }
                    });
                if ui.checkbox(&mut proj_top, "Always on Top").changed() {
                    proj_dirty = true;
                }
                if ui
                    .checkbox(&mut clip, "Confine Mouse to Primary")
                    .changed()
                {
                    proj_dirty = true;
                }
                if ui
                    .button(if proj_on {
                        "Close Projector (Display 2)"
                    } else {
                        "Open Clean Projector (Display 2)"
                    })
                    .clicked()
                {
                    proj_on = !proj_on;
                    proj_dirty = true;
                }
                if proj_dirty {
                    self.send(ClientMessage::SetProjector {
                        enabled: proj_on,
                        monitor_index: proj_idx,
                        topmost: proj_top,
                        confine_cursor_to_primary: clip,
                    });
                }

                ui.separator();
                ui.small(&self.status_msg);
            });

        // Center live interactive preview canvas
        egui::CentralPanel::default().show(ctx, |ui| {
            if let Some(tex) = self.preview_tex.as_ref() {
                let avail = ui.available_size();
                let aspect = 16.0 / 9.0;
                let draw_w = avail.x.min(avail.y * aspect).max(120.0);
                let draw_h = draw_w / aspect;
                let (rect, response) = ui.allocate_exact_size(
                    egui::vec2(draw_w, draw_h),
                    egui::Sense::click_and_drag(),
                );
                ui.painter().image(
                    tex.id(),
                    rect,
                    egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                    egui::Color32::WHITE,
                );

                let pointer = ui.input(|i| i.pointer.interact_pos());
                for ov in &self.local_overlays_draft {
                    if !ov.transform.visible {
                        continue;
                    }
                    let r = egui::Rect::from_min_size(
                        egui::pos2(
                            rect.left() + ov.transform.x * rect.width(),
                            rect.top() + ov.transform.y * rect.height(),
                        ),
                        egui::vec2(
                            ov.transform.width * rect.width(),
                            ov.transform.height * rect.height(),
                        ),
                    );
                    let is_sel = self.selected_overlay == Some(ov.id);
                    let color = if is_sel {
                        egui::Color32::from_rgb(76, 175, 255)
                    } else {
                        egui::Color32::from_rgba_unmultiplied(255, 255, 255, 75)
                    };
                    ui.painter().rect_stroke(
                        r,
                        2.0,
                        egui::Stroke::new(if is_sel { 2.0_f32 } else { 1.0_f32 }, color),
                        egui::StrokeKind::Inside,
                    );
                    if is_sel {
                        let handle =
                            egui::Rect::from_center_size(r.right_bottom(), egui::vec2(12.0, 12.0));
                        ui.painter()
                            .rect_filled(handle, 2.0, egui::Color32::from_rgb(76, 175, 255));
                    }
                }

                if response.drag_started() {
                    if let Some(pos) = pointer {
                        let mut order: Vec<usize> =
                            (0..self.local_overlays_draft.len()).collect();
                        order.sort_by_key(|&i| -self.local_overlays_draft[i].transform.z_index);
                        for i in order {
                            let ov = &self.local_overlays_draft[i];
                            if !ov.transform.visible {
                                continue;
                            }
                            let r = egui::Rect::from_min_size(
                                egui::pos2(
                                    rect.left() + ov.transform.x * rect.width(),
                                    rect.top() + ov.transform.y * rect.height(),
                                ),
                                egui::vec2(
                                    ov.transform.width * rect.width(),
                                    ov.transform.height * rect.height(),
                                ),
                            );
                            let handle = egui::Rect::from_center_size(
                                r.right_bottom(),
                                egui::vec2(18.0, 18.0),
                            );
                            if handle.contains(pos) {
                                self.selected_overlay = Some(ov.id);
                                self.drag_state = Some(ActiveDrag {
                                    id: ov.id,
                                    mode: DragMode::ResizeBottomRight,
                                    start_mouse: pos,
                                    start_transform: ov.transform.clone(),
                                });
                                break;
                            } else if r.contains(pos) {
                                self.selected_overlay = Some(ov.id);
                                self.drag_state = Some(ActiveDrag {
                                    id: ov.id,
                                    mode: DragMode::Move,
                                    start_mouse: pos,
                                    start_transform: ov.transform.clone(),
                                });
                                break;
                            }
                        }
                    }
                }

                if response.dragged() {
                    if let (Some(drag), Some(pos)) = (self.drag_state.as_ref(), pointer) {
                        let mut to_send = None;
                        if let Some(ov) = self
                            .local_overlays_draft
                            .iter_mut()
                            .find(|o| o.id == drag.id)
                        {
                            let dx = (pos.x - drag.start_mouse.x) / rect.width();
                            let dy = (pos.y - drag.start_mouse.y) / rect.height();
                            match drag.mode {
                                DragMode::Move => {
                                    ov.transform.x = drag.start_transform.x + dx;
                                    ov.transform.y = drag.start_transform.y + dy;
                                }
                                DragMode::ResizeBottomRight => {
                                    ov.transform.width = drag.start_transform.width + dx;
                                    ov.transform.height = drag.start_transform.height + dy;
                                }
                            }
                            ov.transform = ov.transform.clone().clamped();
                            if self.last_drag_send.elapsed() >= Duration::from_millis(33) {
                                to_send = Some(ov.clone());
                                self.last_drag_send = Instant::now();
                            }
                        }
                        if let Some(spec) = to_send {
                            self.send(ClientMessage::UpsertOverlay(spec));
                        }
                    }
                }

                if response.drag_stopped() {
                    if let Some(drag) = self.drag_state.take() {
                        if let Some(ov) = self
                            .local_overlays_draft
                            .iter()
                            .find(|o| o.id == drag.id)
                            .cloned()
                        {
                            self.send(ClientMessage::UpsertOverlay(ov));
                        }
                    }
                }
            } else {
                ui.centered_and_justified(|ui| {
                    ui.label("Waiting for live preview stream from studio-node...");
                });
            }
        });
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    let mut out: String = s.chars().take(max_chars).collect();
    if s.chars().count() > max_chars {
        out.push('…');
    }
    out
}

fn main() -> eframe::Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .init();

    let native_options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Operator Desk — Remote Control")
            .with_inner_size([1360.0, 820.0]),
        ..Default::default()
    };

    eframe::run_native(
        "operator-desk",
        native_options,
        Box::new(|cc| Ok(Box::new(OperatorApp::new(cc)))),
    )
}
