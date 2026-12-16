//! Persistent settings: `config.toml` in the platform config directory
//! (`~/.config/muxharbor/` on Linux, `%APPDATA%\muxharbor\config\` on Windows).
//! `MUXHARBOR_CONFIG_DIR` overrides the directory (used for testing).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Hosts the user has connected to (ssh alias / user@host / "local"), in display order.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// Zoom of the whole window (1.0 = 100 %); unset means 100 %.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub zoom: Option<f32>,
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        let dir = match std::env::var_os("MUXHARBOR_CONFIG_DIR") {
            Some(d) => PathBuf::from(d),
            None => directories::ProjectDirs::from("", "", "muxharbor")?.config_dir().to_path_buf(),
        };
        Some(dir.join("config.toml"))
    }

    /// Config file of versions before 0.2, when the app was called Muxdeck.
    fn old_path() -> Option<PathBuf> {
        if std::env::var_os("MUXHARBOR_CONFIG_DIR").is_some() {
            return None;
        }
        Some(directories::ProjectDirs::from("", "", "muxdeck")?.config_dir().join("config.toml"))
    }

    /// Load the config; a missing or unreadable file yields the defaults.
    pub fn load() -> Self {
        let config = Self::load_from(Self::path(), Self::old_path());
        // Take over the old file right away, so that it can be deleted.
        if !config.hosts.is_empty() && Self::path().is_some_and(|p| !p.exists()) {
            if let Err(e) = config.save() {
                eprintln!("muxharbor: could not save config: {e}");
            }
        }
        config
    }

    /// Reads `old` only while `path` doesn't exist yet.
    fn load_from(path: Option<PathBuf>, old: Option<PathBuf>) -> Self {
        let file = path.filter(|p| p.exists()).or(old);
        file.and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        // Unit tests must never touch the user's real config.
        if cfg!(test) {
            return Ok(());
        }
        let path = Self::path().ok_or("no config directory")?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
        }
        let text = toml::to_string_pretty(self).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Remember a host; returns true if it was new.
    pub fn add_host(&mut self, host: &str) -> bool {
        if self.hosts.iter().any(|h| h == host) {
            return false;
        }
        self.hosts.push(host.to_owned());
        true
    }

    pub fn remove_host(&mut self, host: &str) {
        self.hosts.retain(|h| h != host);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_hosts_from_the_old_app_name() {
        let dir = std::env::temp_dir().join(format!("muxharbor-config-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (new, old) = (dir.join("new.toml"), dir.join("old.toml"));
        std::fs::write(&old, "hosts = [\"myserver\"]").unwrap();
        let load = || Config::load_from(Some(new.clone()), Some(old.clone())).hosts;
        assert_eq!(load(), ["myserver"]);
        // Once saved under the new name, the old file no longer matters.
        std::fs::write(&new, "hosts = []").unwrap();
        assert!(load().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn roundtrip_and_hosts() {
        let mut c = Config::default();
        assert!(c.add_host("myserver"));
        assert!(c.add_host("local"));
        assert!(!c.add_host("myserver"));
        let text = toml::to_string_pretty(&c).unwrap();
        assert_eq!(toml::from_str::<Config>(&text).unwrap(), c);
        c.remove_host("myserver");
        assert_eq!(c.hosts, vec!["local"]);
        // Unknown/missing keys are tolerated.
        assert_eq!(toml::from_str::<Config>("future = 1").unwrap(), Config::default());
    }
}
