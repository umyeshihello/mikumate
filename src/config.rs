//! Persistent settings. The file name, location and keys match the Electron build
//! (`<userData>/config.json`), so existing settings carry over after an update.

use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub model_path: Option<PathBuf>,
    pub size: u32,
    pub muted: bool,
    pub bubbles: bool,
    /// Sit on other apps' windows and hop between them (otherwise only taskbars and screen edges).
    pub windows: bool,
    pub voice_dir: Option<PathBuf>,
}

impl Default for Config {
    fn default() -> Self {
        Self { model_path: None, size: 380, muted: false, bubbles: true, windows: true, voice_dir: None }
    }
}

/// `%APPDATA%\MikuMate` on Windows, `~/Library/Application Support/MikuMate` on macOS.
#[must_use]
pub fn user_data_dir() -> PathBuf {
    dirs::config_dir().unwrap_or_else(std::env::temp_dir).join("MikuMate")
}

fn config_path() -> PathBuf {
    user_data_dir().join("config.json")
}

impl Config {
    /// Load the config, apply `MIKU_MODEL`, and auto-pick a model from a `models` folder.
    #[must_use]
    pub fn load() -> Self {
        let mut cfg: Self = std::fs::read_to_string(config_path()).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        if let Some(m) = std::env::var_os("MIKU_MODEL") {
            cfg.model_path = Some(PathBuf::from(m));
        }
        if cfg.voice_dir.is_none() {
            cfg.voice_dir = Some(user_data_dir().join("voices"));
        }
        if !cfg.model_path.as_deref().is_some_and(Path::exists) {
            cfg.model_path = model_dirs().iter().find_map(|d| first_vrm(d));
        }
        cfg
    }

    /// Write the config (skipped in self-test mode so tests never touch user settings).
    pub fn save(&self) {
        if std::env::var_os("MIKU_TEST").is_some() {
            return;
        }
        let path = config_path();
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(s) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, s);
        }
    }

    #[must_use]
    pub fn voice_dir(&self) -> PathBuf {
        self.voice_dir.clone().unwrap_or_else(|| user_data_dir().join("voices"))
    }
}

fn model_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    if let Some(exe_dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        dirs.push(exe_dir.join("models"));
        // macOS: a `models` folder next to MikuMate.app (exe is MikuMate.app/Contents/MacOS/MikuMate).
        if let Some(beside_bundle) = exe_dir.ancestors().nth(3) {
            dirs.push(beside_bundle.join("models"));
        }
    }
    dirs.push(user_data_dir().join("models"));
    dirs.push(PathBuf::from("models"));
    dirs
}

fn first_vrm(dir: &Path) -> Option<PathBuf> {
    let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("vrm")))
        .collect();
    found.sort();
    found.into_iter().next()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_electron_config() {
        let json = r#"{"modelPath":"/m/miku.vrm","size":520,"muted":true,"bubbles":false,"walk":true,"voiceDir":"/v"}"#;
        let cfg: Config = serde_json::from_str(json).unwrap();
        assert_eq!(cfg.model_path.as_deref(), Some(Path::new("/m/miku.vrm")));
        assert_eq!(cfg.size, 520);
        assert!(cfg.muted && !cfg.bubbles && cfg.windows, "the old \"walk\" key is ignored");
        assert_eq!(serde_json::from_str::<Config>("{}").unwrap(), Config::default());
    }
}
