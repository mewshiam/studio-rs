use serde::{Deserialize, Serialize};
use thiserror::Error;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use uuid::Uuid;

pub mod config_store;

pub const DEFAULT_PORT: u16 = 9420;
pub const MAX_FRAME_SIZE: usize = 32 * 1024 * 1024;
pub const TEST_PATTERN_DEVICE_ID: &str = "__test_pattern__";

pub type OverlayId = Uuid;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum WindowOrigin {
    LocalNode,
    RemoteOperator,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum TextAlign {
    #[default]
    Auto,
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HotkeyBinding {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub key: String,
}

impl HotkeyBinding {
    pub fn clean_feed_default() -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: "F9".to_string(),
        }
    }

    pub fn talkback_default() -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: "F8".to_string(),
        }
    }

    pub fn record_default() -> Self {
        Self {
            ctrl: false,
            alt: false,
            shift: false,
            key: "F10".to_string(),
        }
    }

    pub fn display_label(&self) -> String {
        let mut parts = Vec::with_capacity(4);
        if self.ctrl {
            parts.push("Ctrl");
        }
        if self.alt {
            parts.push("Alt");
        }
        if self.shift {
            parts.push("Shift");
        }
        parts.push(self.key.as_str());
        parts.join("+")
    }

    pub fn to_win32_vk(&self) -> Option<u32> {
        let k = self.key.as_str();
        if let Some(rest) = k.strip_prefix('F') {
            if let Ok(n) = rest.parse::<u32>() {
                if (1..=12).contains(&n) {
                    return Some(0x70 + (n - 1));
                }
            }
        }
        if let Some(rest) = k.strip_prefix("Numpad") {
            if rest.len() == 1 {
                let b = rest.as_bytes()[0];
                if b.is_ascii_digit() {
                    return Some(0x60 + (b - b'0') as u32);
                }
            }
        }
        if k.len() == 1 {
            let b = k.as_bytes()[0].to_ascii_uppercase();
            if b.is_ascii_uppercase() {
                return Some(b as u32);
            }
            if b.is_ascii_digit() {
                return Some(b as u32);
            }
        }
        match k {
            "Space" => Some(0x20),
            "Pause" => Some(0x13),
            "ScrollLock" => Some(0x91),
            "Insert" => Some(0x2D),
            "Home" => Some(0x24),
            "End" => Some(0x23),
            "PageUp" => Some(0x21),
            "PageDown" => Some(0x22),
            "Backquote" => Some(0xC0),
            "Minus" => Some(0xBD),
            "Equals" => Some(0xBB),
            "LeftBracket" => Some(0xDB),
            "RightBracket" => Some(0xDD),
            "Backslash" => Some(0xDC),
            "Semicolon" => Some(0xBA),
            "Quote" => Some(0xDE),
            "Comma" => Some(0xBC),
            "Period" => Some(0xBE),
            "Slash" => Some(0xBF),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum OverlayKind {
    Text {
        content: String,
        font_size: f32,
        text_color: [u8; 4],
        bg_color: [u8; 4],
        padding: f32,
        align: TextAlign,
    },
    Image {
        name: String,
        width: u32,
        height: u32,
    },
    LiveWindow {
        source_label: String,
        origin: WindowOrigin,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlayTransform {
    /// Normalized left position [0.0..1.0]
    pub x: f32,
    /// Normalized top position [0.0..1.0]
    pub y: f32,
    /// Normalized width [0.02..1.0]
    pub width: f32,
    /// Normalized height [0.02..1.0]
    pub height: f32,
    /// Normalized crop [left, top, right, bottom], each in [0.0..0.49]
    pub crop: [f32; 4],
    /// Opacity [0.0..1.0]
    pub opacity: f32,
    /// Z-order; higher values render on top
    pub z_index: i32,
    pub visible: bool,
    pub show_on_projector: bool,
    #[serde(default)]
    pub locked: bool,
}

impl Default for OverlayTransform {
    fn default() -> Self {
        Self {
            x: 0.1,
            y: 0.1,
            width: 0.35,
            height: 0.2,
            crop: [0.0, 0.0, 0.0, 0.0],
            opacity: 1.0,
            z_index: 10,
            visible: true,
            show_on_projector: true,
            locked: false,
        }
    }
}

impl OverlayTransform {
    pub fn clamped(mut self) -> Self {
        self.x = self.x.clamp(-0.5, 0.98);
        self.y = self.y.clamp(-0.5, 0.98);
        self.width = self.width.clamp(0.02, 1.5);
        self.height = self.height.clamp(0.02, 1.5);
        for c in &mut self.crop {
            *c = c.clamp(0.0, 0.49);
        }
        self.opacity = self.opacity.clamp(0.0, 1.0);
        self
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct OverlaySpec {
    pub id: OverlayId,
    pub name: String,
    pub kind: OverlayKind,
    pub transform: OverlayTransform,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CaptureDeviceInfo {
    pub id: String,
    pub name: String,
    pub is_synthetic: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AudioDeviceInfo {
    pub name: String,
    pub is_default: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct MonitorInfo {
    pub index: usize,
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
    pub is_primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowInfo {
    pub hwnd: isize,
    pub title: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct TelemetrySnapshot {
    pub capture_fps: f32,
    pub render_fps: f32,
    pub capture_width: u32,
    pub capture_height: u32,
    pub pixel_format: String,
    pub frame_latency_ms: f32,
    pub signal_locked: bool,
    pub connected_operators: usize,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WhisperModelInfo {
    pub id: String,
    pub label: String,
    pub filename: String,
    pub size_mb: u32,
    pub installed: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct TranscriptEntry {
    pub id: Uuid,
    pub timestamp_label: String,
    pub mp4_path: String,
    pub txt_path: String,
    pub text: String,
    pub model_id: String,
    pub backend_used: String,
    pub duration_secs: f32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct HotRecordState {
    pub recording: bool,
    pub recording_elapsed_secs: f32,
    pub transcribing: bool,
    pub whisper_status: String,
    pub active_backend: String,
    pub cuda_runtime_installed: bool,
    pub cpu_runtime_installed: bool,
    pub downloading: bool,
    pub download_label: String,
    pub download_progress: f32,
    pub selected_model_id: String,
    pub custom_model_path: Option<String>,
    pub whisper_language: String,
    pub whisper_use_cuda: bool,
    pub auto_transcribe: bool,
    pub models: Vec<WhisperModelInfo>,
    pub latest_transcript: Option<TranscriptEntry>,
    pub recent_transcripts: Vec<TranscriptEntry>,
    #[serde(default)]
    pub full_recording: bool,
    #[serde(default)]
    pub full_recording_elapsed_secs: f32,
    #[serde(default)]
    pub auto_full_record: bool,
    #[serde(default)]
    pub full_recording_status: String,
    #[serde(default)]
    pub full_recording_last_path: Option<String>,
}

fn default_recordings_dir() -> String {
    "recordings".to_string()
}

fn default_screenshots_dir() -> String {
    "screenshots".to_string()
}

fn default_whisper_dir() -> String {
    "whisper".to_string()
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StoragePaths {
    #[serde(default = "default_recordings_dir")]
    pub recordings_dir: String,
    #[serde(default = "default_screenshots_dir")]
    pub screenshots_dir: String,
    #[serde(default = "default_whisper_dir")]
    pub whisper_dir: String,
}

impl Default for StoragePaths {
    fn default() -> Self {
        Self {
            recordings_dir: default_recordings_dir(),
            screenshots_dir: default_screenshots_dir(),
            whisper_dir: default_whisper_dir(),
        }
    }
}

impl StoragePaths {
    pub fn normalized(mut self) -> Self {
        let r = self.recordings_dir.trim();
        self.recordings_dir = if r.is_empty() {
            default_recordings_dir()
        } else {
            r.to_string()
        };
        let s = self.screenshots_dir.trim();
        self.screenshots_dir = if s.is_empty() {
            default_screenshots_dir()
        } else {
            s.to_string()
        };
        let w = self.whisper_dir.trim();
        self.whisper_dir = if w.is_empty() {
            default_whisper_dir()
        } else {
            w.to_string()
        };
        self
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ScreenshotEntry {
    pub id: Uuid,
    pub timestamp_label: String,
    pub filename: String,
    pub file_path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct NodeStateSnapshot {
    pub video_devices: Vec<CaptureDeviceInfo>,
    pub active_video_device: String,

    pub audio_inputs: Vec<AudioDeviceInfo>,
    pub audio_outputs: Vec<AudioDeviceInfo>,
    pub active_audio_input: Option<String>,
    pub active_audio_output: Option<String>,
    pub audio_passthrough: bool,
    pub audio_gain: f32,
    pub audio_muted: bool,
    pub audio_peak_level: f32,

    pub talkback_input: Option<String>,
    pub talkback_enabled: bool,
    pub talkback_push_to_talk: bool,
    pub talkback_live: bool,
    pub talkback_gain: f32,
    pub talkback_ducking: f32,
    pub talkback_peak_level: f32,

    #[serde(default)]
    pub monitor_output: Option<String>,
    #[serde(default)]
    pub monitor_enabled: bool,
    #[serde(default)]
    pub monitor_gain: f32,
    #[serde(default)]
    pub monitor_muted: bool,
    #[serde(default)]
    pub talkback_output: Option<String>,
    #[serde(default)]
    pub record_audio_input: Option<String>,

    pub monitors: Vec<MonitorInfo>,
    pub projector_monitor_index: usize,
    pub projector_enabled: bool,
    pub projector_topmost: bool,
    pub confine_cursor_to_primary: bool,
    pub clean_feed_bypass: bool,

    pub local_windows: Vec<WindowInfo>,
    pub overlays: Vec<OverlaySpec>,
    pub telemetry: TelemetrySnapshot,

    #[serde(default)]
    pub hot_record: HotRecordState,
    #[serde(default)]
    pub storage_paths: StoragePaths,
    #[serde(default)]
    pub screenshots: Vec<ScreenshotEntry>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ClientMessage {
    Auth {
        token: String,
        client_name: String,
    },
    SelectVideoDevice(Option<String>),
    SetAudioConfig {
        input: Option<String>,
        output: Option<String>,
        passthrough: bool,
        gain: f32,
        muted: bool,
        monitor_output: Option<String>,
        monitor_enabled: bool,
        monitor_gain: f32,
        monitor_muted: bool,
    },
    SetTalkbackConfig {
        input: Option<String>,
        output: Option<String>,
        enabled: bool,
        push_to_talk: bool,
        gain: f32,
        ducking: f32,
    },
    SetRecordAudioInput(Option<String>),
    SetTalkbackPtt(bool),
    SetProjector {
        enabled: bool,
        monitor_index: usize,
        topmost: bool,
        confine_cursor_to_primary: bool,
    },
    SetCleanFeedBypass(bool),
    ToggleHotRecord,
    ToggleFullRecord,
    SetAutoFullRecord(bool),
    SetWhisperConfig {
        model_id: String,
        custom_model_path: Option<String>,
        language: String,
        use_cuda: bool,
        auto_transcribe: bool,
    },
    DownloadWhisperModel(String),
    DownloadWhisperRuntime {
        cuda: bool,
    },
    ClearTranscriptHistory,
    SetStoragePaths(StoragePaths),
    TakeScreenshot,
    RequestScreenshotData {
        id: Uuid,
        copy_to_clipboard: bool,
    },
    ClearScreenshotHistory,
    UpsertOverlay(OverlaySpec),
    RemoveOverlay(OverlayId),
    UploadImage {
        overlay_id: OverlayId,
        png_or_jpeg: Vec<u8>,
    },
    PushLiveFrame {
        overlay_id: OverlayId,
        width: u32,
        height: u32,
        jpeg_bytes: Vec<u8>,
    },
    StartLocalWindowCapture {
        overlay_id: OverlayId,
        hwnd: isize,
    },
    RefreshDevices,
    Ping(u64),
    RefreshWindows,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum ServerMessage {
    AuthResult {
        ok: bool,
        error: Option<String>,
    },
    StateSnapshot(NodeStateSnapshot),
    PreviewFrame {
        width: u32,
        height: u32,
        timestamp_ms: u64,
        jpeg_bytes: Vec<u8>,
    },
    ScreenshotData {
        entry: ScreenshotEntry,
        png_bytes: Vec<u8>,
        copy_to_clipboard: bool,
    },
    Pong(u64),
}

#[derive(Debug, Error)]
pub enum ProtocolError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("serialization error: {0}")]
    Codec(#[from] bincode::Error),
    #[error("frame too large: {0} bytes (max {MAX_FRAME_SIZE})")]
    FrameTooLarge(usize),
}

pub fn encode_frame<T: Serialize>(msg: &T) -> Result<Vec<u8>, ProtocolError> {
    let payload = bincode::serialize(msg)?;
    if payload.len() > MAX_FRAME_SIZE {
        return Err(ProtocolError::FrameTooLarge(payload.len()));
    }
    let mut out = Vec::with_capacity(4 + payload.len());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&payload);
    Ok(out)
}

pub fn decode_payload<T: for<'de> Deserialize<'de>>(bytes: &[u8]) -> Result<T, ProtocolError> {
    Ok(bincode::deserialize(bytes)?)
}

pub async fn write_frame<W, T>(writer: &mut W, msg: &T) -> Result<(), ProtocolError>
where
    W: AsyncWrite + Unpin,
    T: Serialize,
{
    let frame = encode_frame(msg)?;
    writer.write_all(&frame).await?;
    writer.flush().await?;
    Ok(())
}

pub async fn read_frame<R, T>(reader: &mut R) -> Result<T, ProtocolError>
where
    R: AsyncRead + Unpin,
    T: for<'de> Deserialize<'de>,
{
    let mut len_buf = [0u8; 4];
    reader.read_exact(&mut len_buf).await?;
    let len = u32::from_le_bytes(len_buf) as usize;
    if len > MAX_FRAME_SIZE {
        return Err(ProtocolError::FrameTooLarge(len));
    }
    let mut payload = vec![0u8; len];
    reader.read_exact(&mut payload).await?;
    decode_payload(&payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip_client(msg: ClientMessage) {
        let encoded = encode_frame(&msg).expect("encode client");
        let len = u32::from_le_bytes(encoded[..4].try_into().unwrap()) as usize;
        assert_eq!(len, encoded.len() - 4);
        let decoded: ClientMessage = decode_payload(&encoded[4..]).expect("decode client");
        assert_eq!(msg, decoded);
    }

    fn roundtrip_server(msg: ServerMessage) {
        let encoded = encode_frame(&msg).expect("encode server");
        let len = u32::from_le_bytes(encoded[..4].try_into().unwrap()) as usize;
        assert_eq!(len, encoded.len() - 4);
        let decoded: ServerMessage = decode_payload(&encoded[4..]).expect("decode server");
        assert_eq!(msg, decoded);
    }

    #[test]
    fn client_messages_roundtrip() {
        let id = Uuid::new_v4();
        roundtrip_client(ClientMessage::Auth {
            token: "secret-123".into(),
            client_name: "Operator Desk".into(),
        });
        roundtrip_client(ClientMessage::SelectVideoDevice(Some(
            TEST_PATTERN_DEVICE_ID.into(),
        )));
        roundtrip_client(ClientMessage::SetAudioConfig {
            input: Some("GameLink U3 Audio".into()),
            output: Some("User 1 Headphones".into()),
            passthrough: true,
            gain: 1.25,
            muted: false,
            monitor_output: Some("Studio Speakers".into()),
            monitor_enabled: true,
            monitor_gain: 0.85,
            monitor_muted: false,
        });
        roundtrip_client(ClientMessage::SetTalkbackConfig {
            input: Some("USB Mic".into()),
            output: None,
            enabled: true,
            push_to_talk: false,
            gain: 1.1,
            ducking: 0.5,
        });
        roundtrip_client(ClientMessage::SetRecordAudioInput(Some(
            "GameLink U3 Audio".into(),
        )));
        roundtrip_client(ClientMessage::SetTalkbackPtt(true));
        roundtrip_client(ClientMessage::SetProjector {
            enabled: true,
            monitor_index: 1,
            topmost: true,
            confine_cursor_to_primary: false,
        });
        roundtrip_client(ClientMessage::SetCleanFeedBypass(true));
        roundtrip_client(ClientMessage::ToggleHotRecord);
        roundtrip_client(ClientMessage::ToggleFullRecord);
        roundtrip_client(ClientMessage::SetAutoFullRecord(true));
        roundtrip_client(ClientMessage::SetWhisperConfig {
            model_id: "large-v3-turbo-q5_0".into(),
            custom_model_path: None,
            language: "fa".into(),
            use_cuda: true,
            auto_transcribe: true,
        });
        roundtrip_client(ClientMessage::DownloadWhisperModel(
            "large-v3-turbo-q5_0".into(),
        ));
        roundtrip_client(ClientMessage::DownloadWhisperRuntime { cuda: true });
        roundtrip_client(ClientMessage::ClearTranscriptHistory);
        roundtrip_client(ClientMessage::SetStoragePaths(StoragePaths {
            recordings_dir: "D:\\Studio\\Rec".into(),
            screenshots_dir: "D:\\Studio\\Shots".into(),
            whisper_dir: "D:\\Studio\\Whisper".into(),
        }));
        roundtrip_client(ClientMessage::TakeScreenshot);
        roundtrip_client(ClientMessage::RequestScreenshotData {
            id,
            copy_to_clipboard: true,
        });
        roundtrip_client(ClientMessage::ClearScreenshotHistory);
        roundtrip_client(ClientMessage::UpsertOverlay(OverlaySpec {
            id,
            name: "Title".into(),
            kind: OverlayKind::Text {
                content: "سلام - Live Studio".into(),
                font_size: 36.0,
                text_color: [255, 255, 255, 255],
                bg_color: [10, 12, 18, 200],
                padding: 12.0,
                align: TextAlign::Auto,
            },
            transform: OverlayTransform {
                locked: true,
                ..Default::default()
            },
        }));
        roundtrip_client(ClientMessage::RemoveOverlay(id));
        roundtrip_client(ClientMessage::UploadImage {
            overlay_id: id,
            png_or_jpeg: vec![1, 2, 3, 4],
        });
        roundtrip_client(ClientMessage::PushLiveFrame {
            overlay_id: id,
            width: 640,
            height: 360,
            jpeg_bytes: vec![0xFF, 0xD8, 0xFF, 0xD9],
        });
        roundtrip_client(ClientMessage::StartLocalWindowCapture {
            overlay_id: id,
            hwnd: 4242,
        });
        roundtrip_client(ClientMessage::RefreshDevices);
        roundtrip_client(ClientMessage::Ping(999));
        roundtrip_client(ClientMessage::RefreshWindows);
    }

    #[test]
    fn hotkey_binding_labels_and_vk() {
        let cf = HotkeyBinding::clean_feed_default();
        assert_eq!(cf.display_label(), "F9");
        assert_eq!(cf.to_win32_vk(), Some(0x78));

        let tb = HotkeyBinding::talkback_default();
        assert_eq!(tb.display_label(), "F8");
        assert_eq!(tb.to_win32_vk(), Some(0x77));

        let rec = HotkeyBinding::record_default();
        assert_eq!(rec.display_label(), "F10");
        assert_eq!(rec.to_win32_vk(), Some(0x79));

        let combo = HotkeyBinding {
            ctrl: true,
            alt: false,
            shift: true,
            key: "C".into(),
        };
        assert_eq!(combo.display_label(), "Ctrl+Shift+C");
        assert_eq!(combo.to_win32_vk(), Some(b'C' as u32));

        let num = HotkeyBinding {
            ctrl: false,
            alt: true,
            shift: false,
            key: "Numpad5".into(),
        };
        assert_eq!(num.display_label(), "Alt+Numpad5");
        assert_eq!(num.to_win32_vk(), Some(0x65));

        let space = HotkeyBinding {
            ctrl: false,
            alt: false,
            shift: false,
            key: "Space".into(),
        };
        assert_eq!(space.to_win32_vk(), Some(0x20));

        let bad = HotkeyBinding {
            ctrl: false,
            alt: false,
            shift: false,
            key: "F13".into(),
        };
        assert_eq!(bad.to_win32_vk(), None);
    }

    #[test]
    fn server_messages_roundtrip() {
        let entry = TranscriptEntry {
            id: Uuid::new_v4(),
            timestamp_label: "2026-12-29 16:40:00".into(),
            mp4_path: "recordings/rec_20261229_164000.mp4".into(),
            txt_path: "recordings/rec_20261229_164000.txt".into(),
            text: "سلام دنیا".into(),
            model_id: "large-v3-turbo-q5_0".into(),
            backend_used: "CUDA".into(),
            duration_secs: 12.5,
        };
        let shot = ScreenshotEntry {
            id: Uuid::new_v4(),
            timestamp_label: "2026-12-30 05:00:00".into(),
            filename: "shot_20261230_050000.png".into(),
            file_path: "screenshots/shot_20261230_050000.png".into(),
            width: 1920,
            height: 1080,
        };
        roundtrip_server(ServerMessage::AuthResult {
            ok: true,
            error: None,
        });
        roundtrip_server(ServerMessage::StateSnapshot(NodeStateSnapshot {
            video_devices: vec![CaptureDeviceInfo {
                id: TEST_PATTERN_DEVICE_ID.into(),
                name: "Test Pattern (1080p60)".into(),
                is_synthetic: true,
            }],
            active_video_device: TEST_PATTERN_DEVICE_ID.into(),
            audio_gain: 1.0,
            monitor_output: Some("Studio Speakers".into()),
            monitor_enabled: true,
            monitor_gain: 0.8,
            monitor_muted: false,
            talkback_output: Some("User 1 Headphones".into()),
            record_audio_input: Some("GameLink U3 Audio".into()),
            hot_record: HotRecordState {
                recording: true,
                recording_elapsed_secs: 4.2,
                whisper_status: "Ready".into(),
                active_backend: "CUDA".into(),
                cuda_runtime_installed: true,
                cpu_runtime_installed: false,
                selected_model_id: "large-v3-turbo-q5_0".into(),
                whisper_language: "fa".into(),
                whisper_use_cuda: true,
                auto_transcribe: true,
                models: vec![WhisperModelInfo {
                    id: "large-v3-turbo-q5_0".into(),
                    label: "Large v3 Turbo Q5_0".into(),
                    filename: "ggml-large-v3-turbo-q5_0.bin".into(),
                    size_mb: 547,
                    installed: true,
                }],
                latest_transcript: Some(entry.clone()),
                recent_transcripts: vec![entry],
                full_recording: true,
                full_recording_elapsed_secs: 12.0,
                auto_full_record: true,
                full_recording_status: "Recording full feed…".into(),
                full_recording_last_path: Some("recordings/full_20261230_000000.mp4".into()),
                ..Default::default()
            },
            storage_paths: StoragePaths::default(),
            screenshots: vec![shot.clone()],
            ..Default::default()
        }));
        roundtrip_server(ServerMessage::PreviewFrame {
            width: 960,
            height: 540,
            timestamp_ms: 123456,
            jpeg_bytes: vec![9, 8, 7, 6],
        });
        roundtrip_server(ServerMessage::ScreenshotData {
            entry: shot,
            png_bytes: vec![137, 80, 78, 71],
            copy_to_clipboard: true,
        });
        roundtrip_server(ServerMessage::Pong(999));
    }

    #[test]
    fn transform_clamps_bounds() {
        let t = OverlayTransform {
            x: -5.0,
            y: 5.0,
            width: 0.0,
            height: 99.0,
            crop: [-1.0, 0.9, 0.25, 0.5],
            opacity: 2.0,
            z_index: 5,
            visible: true,
            show_on_projector: true,
            locked: false,
        }
        .clamped();
        assert_eq!(t.x, -0.5);
        assert_eq!(t.y, 0.98);
        assert_eq!(t.width, 0.02);
        assert_eq!(t.height, 1.5);
        assert_eq!(t.crop, [0.0, 0.49, 0.25, 0.49]);
        assert_eq!(t.opacity, 1.0);
        assert!(!t.locked);
    }

    #[tokio::test]
    async fn async_frame_io_roundtrip() {
        let (mut tx, mut rx) = tokio::io::duplex(4096);
        let msg = ServerMessage::Pong(42);
        write_frame(&mut tx, &msg).await.unwrap();
        let got: ServerMessage = read_frame(&mut rx).await.unwrap();
        assert_eq!(msg, got);
    }
}
