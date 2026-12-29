use std::path::PathBuf;

use protocol::HotkeyBinding;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

fn default_clean_feed_hotkey() -> Option<HotkeyBinding> {
    Some(HotkeyBinding::clean_feed_default())
}

fn default_talkback_hotkey() -> Option<HotkeyBinding> {
    Some(HotkeyBinding::talkback_default())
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

    #[serde(default = "default_clean_feed_hotkey")]
    pub clean_feed_hotkey: Option<HotkeyBinding>,
    #[serde(default = "default_talkback_hotkey")]
    pub talkback_hotkey: Option<HotkeyBinding>,

    #[serde(default)]
    pub audio_input: Option<String>,
    #[serde(default)]
    pub audio_output: Option<String>,
    #[serde(default)]
    pub audio_passthrough: bool,
    #[serde(default = "default_gain")]
    pub audio_gain: f32,

    #[serde(default)]
    pub talkback_input: Option<String>,
    #[serde(default)]
    pub talkback_push_to_talk: bool,
    #[serde(default = "default_gain")]
    pub talkback_gain: f32,
    #[serde(default = "default_ducking")]
    pub talkback_ducking: f32,
}

impl Default for NodeConfig {
    fn default() -> Self {
        let short = Uuid::new_v4().simple().to_string();
        Self {
            port: protocol::DEFAULT_PORT,
            token: format!("studio-{}", &short[..8]),
            auto_projector: false,
            preferred_projector_monitor: None,
            clean_feed_hotkey: default_clean_feed_hotkey(),
            talkback_hotkey: default_talkback_hotkey(),
            audio_input: None,
            audio_output: None,
            audio_passthrough: false,
            audio_gain: default_gain(),
            talkback_input: None,
            talkback_push_to_talk: false,
            talkback_gain: default_gain(),
            talkback_ducking: default_ducking(),
        }
    }
}

impl NodeConfig {
    pub fn config_path() -> PathBuf {
        PathBuf::from("config.json")
    }

    pub fn load_or_create() -> Self {
        let path = Self::config_path();
        if let Ok(text) = std::fs::read_to_string(&path) {
            if let Ok(cfg) = serde_json::from_str::<NodeConfig>(&text) {
                return cfg;
            }
        }
        let cfg = Self::default();
        let _ = cfg.save();
        cfg
    }

    pub fn save(&self) -> std::io::Result<()> {
        let text = serde_json::to_string_pretty(self).unwrap_or_default();
        std::fs::write(Self::config_path(), text)
    }
}
