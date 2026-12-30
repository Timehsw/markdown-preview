use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

const MAX_RECENT_FILES: usize = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub theme: String,
    pub view_mode: String,
    pub toc_visible: bool,
    pub split_ratio: f32,
    pub recent_files: Vec<String>,
    pub pdf_positions: Vec<(String, crate::pdf::Position)>,
    pub pdf_sidebar: bool,
    pub window_width: u32,
    pub window_height: u32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: "github".to_string(),
            view_mode: "split".to_string(),
            toc_visible: true,
            split_ratio: 0.48,
            recent_files: Vec::new(),
            pdf_positions: Vec::new(),
            pdf_sidebar: true,
            window_width: 1280,
            window_height: 820,
        }
    }
}

pub fn app_data_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .unwrap_or_else(std::env::temp_dir);
    base.join("MarkLite")
}

pub fn cleanup_legacy_webview_cache() {
    let dir = app_data_dir();
    for name in ["webview2", "webview2_v2"] {
        let p = dir.join(name);
        if p.exists() {
            let _ = fs::remove_dir_all(p);
        }
    }
}

pub fn config_path() -> PathBuf {
    app_data_dir().join("config.json")
}

impl AppConfig {
    pub fn load() -> Self {
        let path = config_path();
        if let Ok(content) = fs::read_to_string(&path) {
            if let Ok(mut cfg) = serde_json::from_str::<AppConfig>(&content) {
                cfg.sanitize();
                return cfg;
            }
        }
        Self::default()
    }

    pub fn save(&self) {
        let path = config_path();
        if let Some(parent) = path.parent() {
            let _ = fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = fs::write(path, json);
        }
    }

    pub fn add_recent_file(&mut self, path: &str) {
        let trimmed = path.trim();
        if trimmed.is_empty() {
            return;
        }
        self.recent_files
            .retain(|p| !p.eq_ignore_ascii_case(trimmed));
        self.recent_files.insert(0, trimmed.to_string());
        self.recent_files.truncate(MAX_RECENT_FILES);
    }

    pub fn sanitize(&mut self) {
        if self.theme != "github" && self.theme != "paper" {
            self.theme = "github".to_string();
        }
        if !matches!(self.view_mode.as_str(), "split" | "preview" | "edit") {
            self.view_mode = "split".to_string();
        }
        if !self.split_ratio.is_finite() {
            self.split_ratio = 0.48;
        }
        self.split_ratio = self.split_ratio.clamp(0.2, 0.8);
        if self.window_width < 680 {
            self.window_width = 1280;
        }
        if self.window_height < 480 {
            self.window_height = 820;
        }
        // Disconnected network shares and removable drives must not block startup.
        // Opening a recent entry performs the real availability check.
        self.recent_files.retain(|p| !p.trim().is_empty());
        self.pdf_positions.truncate(32);
        self.recent_files.truncate(MAX_RECENT_FILES);
    }
}
