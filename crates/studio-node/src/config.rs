use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use uuid::Uuid;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct NodeConfig {
    pub port: u16,
    pub token: String,
    pub auto_projector: bool,
    pub preferred_projector_monitor: Option<usize>,
}

impl Default for NodeConfig {
    fn default() -> Self {
        let short = Uuid::new_v4().simple().to_string();
        Self {
            port: protocol::DEFAULT_PORT,
            token: format!("studio-{}", &short[..8]),
            auto_projector: false,
            preferred_projector_monitor: None,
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
