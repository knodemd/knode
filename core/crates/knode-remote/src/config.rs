//! What remote access is set to on this machine: `remote.json` in the Knode home.

use std::io;
use std::path::{Path, PathBuf};

use knode_service::keys::write_private;
use serde::{Deserialize, Serialize};

use crate::url::WebUrl;

/// The file with the settings, in the Knode home.
pub const CONFIG_FILE: &str = "remote.json";
/// The loopback port remote access listens on unless told otherwise.
pub const DEFAULT_PORT: u16 = 47_821;
/// The path of the MCP endpoint.
pub const MCP_PATH: &str = "/mcp";

/// The settings of remote access.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Settings {
    /// Whether the service listens.
    #[serde(default)]
    pub enabled: bool,
    /// The port on `127.0.0.1`.
    #[serde(default = "default_port")]
    pub port: u16,
    /// Where agents reach it from the internet, such as `https://mac.example.ts.net`, without
    /// a path or a final slash.
    #[serde(default)]
    pub public_url: Option<String>,
    /// What Knode asked Tailscale to do, so `off` undoes that and nothing else.
    #[serde(default)]
    pub tailscale: Option<Funnel>,
}

/// The Tailscale Funnel Knode set up.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Funnel {
    /// The `tailscale` program.
    pub program: PathBuf,
    /// The public HTTPS port: 443, 8443 or 10000.
    pub https_port: u16,
    /// Whether Knode turned it on and has not turned it off since.
    pub active: bool,
}

fn default_port() -> u16 {
    DEFAULT_PORT
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            enabled: false,
            port: DEFAULT_PORT,
            public_url: None,
            tailscale: None,
        }
    }
}

impl Settings {
    /// The settings of the Knode home `home`; off when there are none.
    pub fn load(home: &Path) -> io::Result<Settings> {
        match std::fs::read(home.join(CONFIG_FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| {
                io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("{CONFIG_FILE} is not valid: {e}"),
                )
            }),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Settings::default()),
            Err(e) => Err(e),
        }
    }

    /// Writes the settings to the Knode home `home`.
    pub fn save(&self, home: &Path) -> io::Result<()> {
        let text = serde_json::to_vec_pretty(self).map_err(io::Error::other)?;
        write_private(&home.join(CONFIG_FILE), &text)
    }

    /// The address agents are given: the public URL and [`MCP_PATH`].
    pub fn address(&self) -> Option<String> {
        self.public_url
            .as_ref()
            .map(|url| format!("{url}{MCP_PATH}"))
    }
}

/// Checks a public URL given by the person and returns it without a final slash: `https`, a
/// host and maybe a port, and nothing else. `http` is only for this machine.
pub fn public_origin(text: &str) -> Result<String, String> {
    let text = text.trim();
    let bare = text.strip_suffix('/').unwrap_or(text);
    let url = WebUrl::parse(bare)?;
    if !url.path.is_empty() {
        return Err(
            "give only the address of the server, such as https://knode.example.com".into(),
        );
    }
    if !url.https && !url.is_loopback() {
        return Err("the address must start with https://".into());
    }
    Ok(bare.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_public_origin_is_https_and_only_a_host() {
        assert_eq!(
            public_origin("https://knode.example.com/").unwrap(),
            "https://knode.example.com"
        );
        assert_eq!(
            public_origin(" https://knode.example.com:8443 ").unwrap(),
            "https://knode.example.com:8443"
        );
        assert!(public_origin("http://127.0.0.1:9").is_ok());
        for bad in [
            "knode.example.com",
            "http://knode.example.com",
            "https://knode.example.com/mcp",
            "https://knode.example.com?x=1",
            "https://ada@knode.example.com",
            "https://KNODE.example.com",
        ] {
            assert!(public_origin(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn no_file_is_off_and_settings_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let settings = Settings::load(dir.path()).unwrap();
        assert!(!settings.enabled);
        assert_eq!(settings.address(), None);
        let on = Settings {
            enabled: true,
            public_url: Some("https://mac.example.ts.net".into()),
            ..settings
        };
        on.save(dir.path()).unwrap();
        assert_eq!(Settings::load(dir.path()).unwrap(), on);
        assert_eq!(on.address().unwrap(), "https://mac.example.ts.net/mcp");
    }
}
