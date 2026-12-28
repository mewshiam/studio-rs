mod config;
mod win_projector;

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use capture_win::audio::{
    enumerate_audio_inputs, enumerate_audio_outputs, find_preferred_input, AudioEngine,
};
use capture_win::video::{enumerate_video_devices, find_preferred_device, VideoCaptureHandle};
use capture_win::window_capture::{capture_window_rgba, downscale_rgba, enumerate_windows};
use clap::Parser;
use compositor::{Compositor, PreviewReadback};
use config::NodeConfig;
use net_transport::server::ServerHandle;
use protocol::{
    AudioDeviceInfo, CaptureDeviceInfo, ClientMessage, MonitorInfo, NodeStateSnapshot, OverlayId,
    OverlayKind, OverlaySpec, OverlayTransform, TelemetrySnapshot, WindowInfo, WindowOrigin,
    TEST_PATTERN_DEVICE_ID,
};
use studio_ui::canvas::{draw_program_monitor, ActiveDrag, MonitorTelemetryBar};
use studio_ui::theme::{
    apply_studio_theme, monitor_frame, sidebar_frame, top_bar_frame, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use studio_ui::widgets::{
    bypass_button, layer_row, overlay_inspector, overlay_kind_tag, primary_button,
    secondary_button, section_card, tally_badge, vu_meter, LayerRowAction, TallyState,
};
use tracing::{info, warn};
use uuid::Uuid;
use win_projector::{apply_projector_styles, confine_cursor, detect_local_ips, set_keep_awake};
use winit::application::ApplicationHandler;
use winit::dpi::{PhysicalPosition, PhysicalSize};
use winit::event::WindowEvent;
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::window::{Window, WindowId};

const PREVIEW_W: u32 = 960;
const PREVIEW_H: u32 = 540;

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
    port: u16,
    token: String,
    local_ips: Vec<String>,
    auto_projector: bool,
    preferred_projector_monitor: Option<usize>,

    video_capture: VideoCaptureHandle,
    audio_engine: AudioEngine,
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

    control_win: Option<WindowSurface<'static>>,
    projector_win: Option<WindowSurface<'static>>,
    compositor: Option<Compositor>,
    preview_readback: Option<PreviewReadback>,
    preview_egui_id: Option<egui::TextureId>,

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
    last_state_push: Instant,
    last_cursor_clip_active: bool,
    drag_state: Option<ActiveDrag>,
    status_banner: String,
    clipboard: Option<arboard::Clipboard>,
}

impl StudioApp {
    fn new(args: Args) -> anyhow::Result<Self> {
        let mut cfg = NodeConfig::load_or_create();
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
        let initial_video = find_preferred_device(&video_devices);
        info!("Initial video device: {initial_video}");
        let video_capture = VideoCaptureHandle::start(initial_video);

        let audio_inputs = enumerate_audio_inputs();
        let audio_outputs = enumerate_audio_outputs();
        let preferred_audio_in = find_preferred_input(&audio_inputs);
        let mut audio_engine = AudioEngine::new();
        audio_engine.configure(preferred_audio_in, None, false, 1.0, false);

        let local_windows = enumerate_windows();
        let local_ips = detect_local_ips();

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
            monitors: Vec::new(),
            projector_monitor_index: 0,
            projector_enabled: false,
            projector_topmost: true,
            confine_cursor_to_primary: false,
            clean_feed_bypass: false,
            local_windows: local_windows.clone(),
            overlays: Vec::new(),
            telemetry: TelemetrySnapshot::default(),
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

        // Background JPEG encoder for LAN preview stream
        let (jpeg_job_tx, jpeg_job_rx) = std::sync::mpsc::sync_channel::<PreviewJpegJob>(1);
        let (encoded_preview_tx, encoded_preview_rx) = std::sync::mpsc::channel::<(u32, u32, Vec<u8>)>();
        std::thread::Builder::new()
            .name("preview-jpeg-enc".into())
            .spawn(move || {
                while let Ok(job) = jpeg_job_rx.recv() {
                    let mut buf = Vec::with_capacity(64 * 1024);
                    let enc = jpeg_encoder::Encoder::new(&mut buf, 75);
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

        Ok(Self {
            port: cfg.port,
            token: cfg.token,
            local_ips,
            auto_projector: cfg.auto_projector,
            preferred_projector_monitor: cfg.preferred_projector_monitor,
            video_capture,
            audio_engine,
            server,
            video_devices,
            audio_inputs,
            audio_outputs,
            local_windows,
            monitors: Vec::new(),
            projector_monitor_index: 0,
            projector_enabled: false,
            projector_topmost: true,
            confine_cursor_to_primary: false,
            clean_feed_bypass: false,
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
            control_win: None,
            projector_win: None,
            compositor: None,
            preview_readback: None,
            preview_egui_id: None,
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
            last_state_push: Instant::now(),
            last_cursor_clip_active: false,
            drag_state: None,
            status_banner: "Ready".to_string(),
            clipboard: arboard::Clipboard::new().ok(),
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
        if self.projector_monitor_index >= list.len() {
            self.projector_monitor_index = self
                .preferred_projector_monitor
                .filter(|&i| i < list.len())
                .unwrap_or(default_ext);
        } else if self.preferred_projector_monitor.is_none() && self.projector_monitor_index == 0 {
            self.projector_monitor_index = default_ext;
        }
        self.monitors = list;
    }

    fn refresh_devices(&mut self, event_loop: &ActiveEventLoop) {
        self.video_devices = enumerate_video_devices();
        self.audio_inputs = enumerate_audio_inputs();
        self.audio_outputs = enumerate_audio_outputs();
        self.local_windows = enumerate_windows();
        self.refresh_monitors(event_loop);
        self.push_state_now();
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
                if self.last_cursor_clip_active {
                    confine_cursor(None);
                    self.last_cursor_clip_active = false;
                }
                info!("Clean projector closed");
            }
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
                    w.set_cursor_visible(false);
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

        // Update optional cursor confinement to primary monitor
        if self.confine_cursor_to_primary {
            if let Some(primary) = self.monitors.iter().find(|m| m.is_primary) {
                confine_cursor(Some((primary.x, primary.y, primary.width, primary.height)));
                self.last_cursor_clip_active = true;
            }
        } else if self.last_cursor_clip_active {
            confine_cursor(None);
            self.last_cursor_clip_active = false;
        }
    }

    fn process_network_commands(&mut self, event_loop: &ActiveEventLoop) {
        let mut state_dirty = false;
        let mut projector_dirty = false;

        while let Ok(msg) = self.server.incoming_rx.try_recv() {
            match msg {
                ClientMessage::Auth { .. } | ClientMessage::Ping(_) => {}
                ClientMessage::SelectVideoDevice(dev) => {
                    let id = dev.unwrap_or_else(|| TEST_PATTERN_DEVICE_ID.to_string());
                    self.video_capture.select_device(id);
                    state_dirty = true;
                }
                ClientMessage::SetAudioConfig {
                    input,
                    output,
                    passthrough,
                    gain,
                    muted,
                } => {
                    self.audio_engine
                        .configure(input, output, passthrough, gain, muted);
                    state_dirty = true;
                }
                ClientMessage::SetProjector {
                    enabled,
                    monitor_index,
                    topmost,
                    confine_cursor_to_primary,
                } => {
                    self.projector_enabled = enabled;
                    self.projector_monitor_index = monitor_index.min(self.monitors.len().saturating_sub(1));
                    self.projector_topmost = topmost;
                    self.confine_cursor_to_primary = confine_cursor_to_primary;
                    projector_dirty = true;
                    state_dirty = true;
                }
                ClientMessage::SetCleanFeedBypass(bypass) => {
                    self.clean_feed_bypass = bypass;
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
                    self.overlays.retain(|o| o.id != id);
                    self.local_window_targets.lock().unwrap().remove(&id);
                    if self.selected_overlay == Some(id) {
                        self.selected_overlay = None;
                    }
                    state_dirty = true;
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
            }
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

        // 4. Render offscreen preview texture (used by Display 1 Control UI AND System 3 LAN preview)
        let mut preview_encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("preview-encoder"),
        });
        if let Some(preview) = self.preview_readback.as_mut() {
            compositor.render_to_view(
                queue,
                &mut preview_encoder,
                &preview.view,
                (preview.width, preview.height),
                &self.overlays,
                !self.clean_feed_bypass,
                false,
            );

            if self.server.connected_operators() > 0
                && self.last_preview_push.elapsed() >= Duration::from_millis(40)
            {
                preview.enqueue_copy(&mut preview_encoder);
                self.last_preview_push = Instant::now();
            }
        }
        queue.submit(Some(preview_encoder.finish()));

        // Non-blocking readback of previous preview frame -> JPEG encoder thread
        if let Some(preview) = self.preview_readback.as_mut() {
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

        // 5. Render Clean Fullscreen Projector (Display 2) — ZERO UI, lowest latency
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

        // 6. Render Display 1 Control UI (egui)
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
        let mut need_state_push = false;
        let mut need_refresh = false;
        let mut need_add_text = false;
        let mut need_paste_img = false;
        let mut need_load_img = false;

        let full_output = self.egui_ctx.run(raw_input, |ctx| {
            // Global keyboard shortcuts (when not typing inside a text field)
            if !ctx.wants_keyboard_input() {
                if ctx.input(|i| i.modifiers.command && i.key_pressed(egui::Key::V)) {
                    need_paste_img = true;
                }
                if ctx.input(|i| i.key_pressed(egui::Key::B)) {
                    self.clean_feed_bypass = !self.clean_feed_bypass;
                    need_state_push = true;
                }
                if ctx.input(|i| i.key_pressed(egui::Key::H)) {
                    if let Some(sel_id) = self.selected_overlay {
                        if let Some(ov) = self.overlays.iter_mut().find(|o| o.id == sel_id) {
                            ov.transform.visible = !ov.transform.visible;
                            need_state_push = true;
                        }
                    }
                }
                if ctx.input(|i| i.key_pressed(egui::Key::Delete)) {
                    if let Some(sel_id) = self.selected_overlay.take() {
                        self.overlays.retain(|o| o.id != sel_id);
                        self.local_window_targets.lock().unwrap().remove(&sel_id);
                        need_state_push = true;
                    }
                }
            }

            let cap_tel = self.video_capture.telemetry();

            // Top Chrome Bar (48px, Graphite #141415)
            egui::TopBottomPanel::top("top_bar")
                .exact_height(48.0)
                .frame(top_bar_frame())
                .show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.label(
                            egui::RichText::new("Studio Node")
                                .color(TEXT_PRIMARY)
                                .size(15.5)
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
                                if bypass_button(ui, self.clean_feed_bypass).clicked() {
                                    self.clean_feed_bypass = !self.clean_feed_bypass;
                                    need_state_push = true;
                                }

                                ui.separator();

                                let ops = self.server.connected_operators();
                                let op_state = if ops > 0 {
                                    TallyState::Live
                                } else {
                                    TallyState::Offline
                                };
                                let op_label = if ops == 1 {
                                    "1 operator".to_string()
                                } else {
                                    format!("{ops} operators")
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

            // Left Sidebar: Overlays & Inspector (280px)
            egui::SidePanel::left("overlays_panel")
                .exact_width(284.0)
                .resizable(false)
                .frame(sidebar_frame())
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
                                ui.horizontal(|ui| {
                                    ui.spacing_mut().item_spacing.x = 6.0;
                                    if secondary_button(ui, "+ Text").clicked() {
                                        need_add_text = true;
                                    }
                                    if secondary_button(ui, "+ Paste").clicked() {
                                        need_paste_img = true;
                                    }
                                    if secondary_button(ui, "+ File").clicked() {
                                        need_load_img = true;
                                    }
                                });

                                ui.add_space(4.0);
                                egui::ComboBox::from_id_salt("local_win_add")
                                    .selected_text("Add local window...")
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        for win in &self.local_windows {
                                            let label = truncate_label(&win.title, 34);
                                            if ui.selectable_label(false, label).clicked() {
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
                                                        z_index: (self.overlays.len() as i32 + 1)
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
                                            &ov.name,
                                            overlay_kind_tag(&ov.kind),
                                            ov.transform.visible,
                                            selected,
                                        ) {
                                            LayerRowAction::Select => {
                                                self.selected_overlay = Some(ov.id);
                                            }
                                            LayerRowAction::ToggleVisible => {
                                                ov.transform.visible = !ov.transform.visible;
                                                need_state_push = true;
                                            }
                                            LayerRowAction::Delete => {
                                                remove_id = Some(ov.id);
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

            // Right Sidebar: Video Input, Audio Mixer, Display 2 Projector (284px)
            egui::SidePanel::right("io_panel")
                .exact_width(284.0)
                .resizable(false)
                .frame(sidebar_frame())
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
                                egui::ComboBox::from_id_salt("video_dev")
                                    .selected_text(active_vid_name)
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        for d in &self.video_devices {
                                            if ui
                                                .selectable_label(d.id == active_vid, &d.name)
                                                .clicked()
                                            {
                                                self.video_capture.select_device(d.id.clone());
                                                need_state_push = true;
                                            }
                                        }
                                    });
                            },
                        );

                        ui.add_space(10.0);

                        let mut in_sel = self.audio_engine.active_input();
                        let mut out_sel = self.audio_engine.active_output();
                        let mut passthrough = self.audio_engine.passthrough();
                        let mut gain = self.audio_engine.gain();
                        let mut muted = self.audio_engine.muted();
                        let mut audio_changed = false;
                        let peak = self.audio_engine.peak_level().clamp(0.0, 1.0);

                        let mut mute_header = muted;
                        let mut mute_header_changed = false;
                        section_card(
                            ui,
                            "Audio mixer",
                            |ui| {
                                if ui.checkbox(&mut mute_header, "Mute").changed() {
                                    mute_header_changed = true;
                                }
                            },
                            |ui| {
                                ui.label(egui::RichText::new("Input").color(TEXT_MUTED).size(11.5));
                                egui::ComboBox::from_id_salt("audio_in")
                                    .selected_text(in_sel.as_deref().unwrap_or("None"))
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        if ui.selectable_label(in_sel.is_none(), "None").clicked() {
                                            in_sel = None;
                                            audio_changed = true;
                                        }
                                        for d in &self.audio_inputs {
                                            if ui
                                                .selectable_label(
                                                    in_sel.as_deref() == Some(&d.name),
                                                    &d.name,
                                                )
                                                .clicked()
                                            {
                                                in_sel = Some(d.name.clone());
                                                audio_changed = true;
                                            }
                                        }
                                    });

                                ui.label(egui::RichText::new("Output").color(TEXT_MUTED).size(11.5));
                                egui::ComboBox::from_id_salt("audio_out")
                                    .selected_text(out_sel.as_deref().unwrap_or("System default"))
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        if ui
                                            .selectable_label(out_sel.is_none(), "System default")
                                            .clicked()
                                        {
                                            out_sel = None;
                                            audio_changed = true;
                                        }
                                        for d in &self.audio_outputs {
                                            if ui
                                                .selectable_label(
                                                    out_sel.as_deref() == Some(&d.name),
                                                    &d.name,
                                                )
                                                .clicked()
                                            {
                                                out_sel = Some(d.name.clone());
                                                audio_changed = true;
                                            }
                                        }
                                    });

                                if ui.checkbox(&mut passthrough, "Monitor passthrough").changed() {
                                    audio_changed = true;
                                }
                                if ui
                                    .add(
                                        egui::Slider::new(&mut gain, 0.0..=2.0)
                                            .custom_formatter(|v, _| format!("{:.0}%", v * 100.0))
                                            .text("Gain"),
                                    )
                                    .changed()
                                {
                                    audio_changed = true;
                                }
                                ui.add_space(4.0);
                                vu_meter(ui, if muted { 0.0 } else { peak });
                            },
                        );

                        if mute_header_changed {
                            muted = mute_header;
                            audio_changed = true;
                        }

                        if audio_changed {
                            self.audio_engine
                                .configure(in_sel, out_sel, passthrough, gain, muted);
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
                                egui::ComboBox::from_id_salt("projector_mon")
                                    .selected_text(mon_label)
                                    .width(ui.available_width())
                                    .show_ui(ui, |ui| {
                                        for m in &self.monitors {
                                            if ui
                                                .selectable_label(
                                                    self.projector_monitor_index == m.index,
                                                    &m.name,
                                                )
                                                .clicked()
                                            {
                                                self.projector_monitor_index = m.index;
                                                need_projector_sync = true;
                                                need_state_push = true;
                                            }
                                        }
                                    });
                                if ui
                                    .checkbox(&mut self.projector_topmost, "Always on top")
                                    .changed()
                                {
                                    need_projector_sync = true;
                                    need_state_push = true;
                                }
                                if ui
                                    .checkbox(
                                        &mut self.confine_cursor_to_primary,
                                        "Confine cursor to primary",
                                    )
                                    .changed()
                                {
                                    need_projector_sync = true;
                                    need_state_push = true;
                                }
                                ui.add_space(6.0);
                                let full_w = ui.available_width();
                                let btn_label = if self.projector_enabled {
                                    "Close projector"
                                } else {
                                    "Open clean projector"
                                };
                                if self.projector_enabled {
                                    if ui
                                        .add(
                                            egui::Button::new(
                                                egui::RichText::new(btn_label)
                                                    .color(TEXT_PRIMARY)
                                                    .size(12.5)
                                                    .strong(),
                                            )
                                            .fill(studio_ui::theme::BG_RAISED)
                                            .stroke(egui::Stroke::new(
                                                1.0_f32,
                                                studio_ui::theme::HAIRLINE_STRONG,
                                            ))
                                            .corner_radius(egui::CornerRadius::same(
                                                studio_ui::theme::RADIUS_CONTROL,
                                            ))
                                            .min_size(egui::vec2(full_w, 32.0)),
                                        )
                                        .clicked()
                                    {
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
                        ui.label(
                            egui::RichText::new(&self.status_banner)
                                .color(TEXT_SECONDARY)
                                .size(11.5),
                        );
                    });
                });

            // Central Calibrated Program Monitor (#0B0B0C)
            egui::CentralPanel::default()
                .frame(monitor_frame())
                .show(ctx, |ui| {
                    let telemetry = MonitorTelemetryBar {
                        format_label: &cap_tel.pixel_format,
                        resolution_label: format!("{}×{}", cap_tel.width, cap_tel.height),
                        fps_label: format!("{:.0} cap / {:.0} render fps", cap_tel.fps, self.render_fps),
                        latency_label: format!("{:.1} ms", self.frame_latency_ms),
                        clean_feed_bypass: self.clean_feed_bypass,
                    };
                    let outcome = draw_program_monitor(
                        ui,
                        self.preview_egui_id,
                        PREVIEW_W as f32 / PREVIEW_H as f32,
                        &mut self.overlays,
                        &mut self.selected_overlay,
                        &mut self.drag_state,
                        &telemetry,
                        "Initializing program monitor",
                        "Starting GPU compositor",
                    );
                    if outcome.updated_overlay.is_some() || outcome.drag_finished_id.is_some() {
                        need_state_push = true;
                    }
                });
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

        if need_add_text {
            self.add_text_overlay();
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
            .with_title("Studio Node — Control (Display 1)")
            .with_inner_size(PhysicalSize::new(1360, 820));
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
        let preview_readback = PreviewReadback::new(&device, format, PREVIEW_W, PREVIEW_H);
        let mut egui_renderer = egui_wgpu::Renderer::new(&device, format, None, 1, false);
        let preview_egui_id = egui_renderer.register_native_texture(
            &device,
            &preview_readback.view,
            wgpu::FilterMode::Linear,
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
        self.adapter = Some(adapter);
        self.device = Some(device);
        self.queue = Some(queue);
        self.compositor = Some(compositor);
        self.preview_readback = Some(preview_readback);
        self.preview_egui_id = Some(preview_egui_id);
        self.egui_renderer = Some(egui_renderer);
        self.egui_state = Some(egui_state);
        self.control_win = Some(WindowSurface {
            window,
            surface,
            config,
        });

        if self.auto_projector {
            self.projector_enabled = true;
            self.sync_projector_window(event_loop);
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
                    confine_cursor(None);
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
                        }
                    }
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
        self.process_network_commands(event_loop);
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

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

fn main() -> anyhow::Result<()> {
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
    confine_cursor(None);
    set_keep_awake(false);
    Ok(())
}
