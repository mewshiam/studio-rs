use std::path::{Path, PathBuf};

use protocol::config_store::{
    backups_dir_for, list_config_backups, load_json_with_recovery, restore_config_backup,
    save_json_with_backup, ConfigBackupInfo, LoadOutcome, SaveOutcome,
};
use protocol::HotkeyBinding;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

fn default_clean_feed_hotkey() -> Option<HotkeyBinding> {
    Some(HotkeyBinding::clean_feed_default())
}

fn default_talkback_hotkey() -> Option<HotkeyBinding> {
    Some(HotkeyBinding::talkback_default())
}

fn default_hot_record_hotkey() -> Option<HotkeyBinding> {
    Some(HotkeyBinding::record_default())
}

fn default_whisper_model_id() -> String {
    capture_win::whisper::DEFAULT_WHISPER_MODEL_ID.to_string()
}

fn default_whisper_language() -> String {
    "fa".to_string()
}

fn default_true() -> bool {
    true
}

fn default_gain() -> f32 {
    1.0
}

fn default_ducking() -> f32 {
    0.5
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeConfig {
    pub port: u16,
    pub token: String,
    pub auto_projector: bool,
    pub preferred_projector_monitor: Option<usize>,

    #[serde(default)]
    pub video_device: Option<String>,
    #[serde(default = "default_true")]
    pub projector_topmost: bool,

    #[serde(default = "default_clean_feed_hotkey")]
    pub clean_feed_hotkey: Option<HotkeyBinding>,
    #[serde(default = "default_talkback_hotkey")]
    pub talkback_hotkey: Option<HotkeyBinding>,
    #[serde(default = "default_hot_record_hotkey")]
    pub hot_record_hotkey: Option<HotkeyBinding>,

    #[serde(default)]
    pub audio_input: Option<String>,
    #[serde(default)]
    pub audio_output: Option<String>,
    #[serde(default)]
    pub audio_passthrough: bool,
    #[serde(default = "default_gain")]
    pub audio_gain: f32,
    #[serde(default)]
    pub audio_muted: bool,

    #[serde(default)]
    pub monitor_output: Option<String>,
    #[serde(default)]
    pub monitor_enabled: bool,
    #[serde(default = "default_gain")]
    pub monitor_gain: f32,
    #[serde(default)]
    pub monitor_muted: bool,

    #[serde(default)]
    pub talkback_input: Option<String>,
    #[serde(default)]
    pub talkback_output: Option<String>,
    #[serde(default)]
    pub talkback_enabled: bool,
    #[serde(default)]
    pub talkback_push_to_talk: bool,
    #[serde(default = "default_gain")]
    pub talkback_gain: f32,
    #[serde(default = "default_ducking")]
    pub talkback_ducking: f32,

    #[serde(default)]
    pub record_audio_input: Option<String>,
    #[serde(default)]
    pub hide_cursor_on_display2: bool,
    #[serde(default)]
    pub auto_full_record: bool,
    #[serde(default)]
    pub storage_paths: protocol::StoragePaths,

    #[serde(default = "default_whisper_model_id")]
    pub whisper_model_id: String,
    #[serde(default)]
    pub whisper_custom_model_path: Option<String>,
    #[serde(default = "default_whisper_language")]
    pub whisper_language: String,
    #[serde(default = "default_true")]
    pub whisper_use_cuda: bool,
    #[serde(default = "default_true")]
    pub whisper_auto_transcribe: bool,
}

impl Default for NodeConfig {
    fn default() -> Self {
        let short = Uuid::new_v4().simple().to_string();
        Self {
            port: protocol::DEFAULT_PORT,
            token: format!("studio-{}", &short[..8]),
            auto_projector: false,
            preferred_projector_monitor: None,
            video_device: None,
            projector_topmost: true,
            clean_feed_hotkey: default_clean_feed_hotkey(),
            talkback_hotkey: default_talkback_hotkey(),
            hot_record_hotkey: default_hot_record_hotkey(),
            audio_input: None,
            audio_output: None,
            audio_passthrough: false,
            audio_gain: default_gain(),
            audio_muted: false,
            monitor_output: None,
            monitor_enabled: false,
            monitor_gain: default_gain(),
            monitor_muted: false,
            talkback_input: None,
            talkback_output: None,
            talkback_enabled: false,
            talkback_push_to_talk: false,
            talkback_gain: default_gain(),
            talkback_ducking: default_ducking(),
            record_audio_input: None,
            hide_cursor_on_display2: false,
            auto_full_record: false,
            storage_paths: protocol::StoragePaths::default(),
            whisper_model_id: default_whisper_model_id(),
            whisper_custom_model_path: None,
            whisper_language: default_whisper_language(),
            whisper_use_cuda: true,
            whisper_auto_transcribe: true,
        }
    }
}

impl NodeConfig {
    pub fn config_path() -> PathBuf {
        PathBuf::from("config.json")
    }

    pub fn backups_dir() -> PathBuf {
        backups_dir_for(&Self::config_path())
    }

    pub fn load_or_create() -> (Self, Option<String>) {
        match load_json_with_recovery::<NodeConfig>(&Self::config_path()) {
            LoadOutcome::Loaded(cfg) => (cfg, None),
            LoadOutcome::RecoveredFromBackup { value, source } => (value, Some(source)),
            LoadOutcome::NotFound => {
                let cfg = Self::default();
                let _ = cfg.save();
                (cfg, None)
            }
        }
    }

    pub fn save(&self) -> std::io::Result<SaveOutcome> {
        save_json_with_backup(&Self::config_path(), self, false)
    }

    pub fn save_with_backup(&self) -> std::io::Result<SaveOutcome> {
        save_json_with_backup(&Self::config_path(), self, true)
    }

    pub fn list_backups() -> Vec<ConfigBackupInfo> {
        list_config_backups(&Self::config_path())
    }

    pub fn restore_backup(backup_path: &Path) -> std::io::Result<Self> {
        restore_config_backup(&Self::config_path(), backup_path)
    }
}
