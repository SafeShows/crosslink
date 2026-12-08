use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::net::IpAddr;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Shown to players.
    pub name: String,
    /// Host name or IP that players use to reach this server; goes into the connect link.
    pub public_host: String,
    /// Address to listen on. `0.0.0.0` = all IPv4 interfaces, `::` = all interfaces.
    pub bind: IpAddr,
    pub game_port: u16,
    pub wt_port: u16,
    pub web_port: u16,
    /// Relative paths are relative to the config file's folder.
    pub data_dir: PathBuf,
    /// Extra web origins allowed to open browser sessions, besides this server's own page
    /// (e.g. `http://localhost:3000` for `pnpm dev`).
    pub web_origins: Vec<String>,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            name: "Crosslink server".into(),
            public_host: "localhost".into(),
            bind: [0, 0, 0, 0].into(),
            game_port: crosslink_protocol::DEFAULT_GAME_PORT,
            wt_port: crosslink_protocol::DEFAULT_WT_PORT,
            web_port: crosslink_protocol::DEFAULT_HTTPS_PORT,
            data_dir: "data".into(),
            web_origins: Vec::new(),
        }
    }
}

impl Config {
    /// Loads `path`, or writes a default one if it does not exist. Returns `(config, created)`.
    /// `data_dir` is resolved against the config file's folder.
    pub fn load_or_create(path: &Path) -> Result<(Self, bool)> {
        let created = !path.exists();
        let mut cfg: Config = if created {
            let cfg = Config::default();
            std::fs::write(path, toml::to_string_pretty(&cfg)?)
                .with_context(|| format!("cannot write {}", path.display()))?;
            cfg
        } else {
            let text = std::fs::read_to_string(path)
                .with_context(|| format!("cannot read {}", path.display()))?;
            toml::from_str(&text).with_context(|| format!("invalid {}", path.display()))?
        };
        if cfg.data_dir.is_relative() {
            let base = path.parent().unwrap_or(Path::new("."));
            cfg.data_dir = base.join(&cfg.data_dir);
        }
        std::fs::create_dir_all(&cfg.data_dir)
            .with_context(|| format!("cannot create {}", cfg.data_dir.display()))?;
        Ok((cfg, created))
    }
}
