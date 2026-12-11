//! Persistent settings: `config.toml` in the platform config directory
//! (`~/.config/muxdeck/` on Linux, `%APPDATA%\muxdeck\config\` on Windows).
//! `MUXDECK_CONFIG_DIR` overrides the directory (used for testing).

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Config {
    /// Hosts the user has connected to (ssh alias / user@host / "local"), in display order.
    #[serde(default)]
    pub hosts: Vec<String>,
}

impl Config {
    pub fn path() -> Option<PathBuf> {
        let dir = match std::env::var_os("MUXDECK_CONFIG_DIR") {
            Some(d) => PathBuf::from(d),
            None => directories::ProjectDirs::from("", "", "muxdeck")?.config_dir().to_path_buf(),
        };
        Some(dir.join("config.toml"))
    }

    /// Load the config; a missing or unreadable file yields the defaults.
    pub fn load() -> Self {
        Self::path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|s| toml::from_str(&s).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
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
