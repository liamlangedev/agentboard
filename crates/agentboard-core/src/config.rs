//! Configuration (`~/.config/agentboard/config.toml`) with XDG defaults.
//!
//! Environment overrides (used by tests and for running several boards):
//! - `AGENTBOARD_CONFIG`   path of the config file
//! - `AGENTBOARD_DATA_DIR` data directory (database, runs, worktrees, exports)

use crate::error::{AbError, AbResult};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub paths: PathsConfig,
    pub terminal: TerminalConfig,
    pub tmux: TmuxConfig,
    pub pi: PiConfig,
    pub cage: CageConfig,
    pub permissions: PermissionsConfig,
    pub hermes: HermesConfig,
    /// Loaded from this file (not serialized).
    #[serde(skip)]
    pub source: Option<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    /// Defaults to $XDG_DATA_HOME/agentboard.
    pub data_dir: Option<PathBuf>,
    /// Defaults to <data_dir>/worktrees.
    pub worktree_dir: Option<PathBuf>,
    /// Where new project folders are created (Hermes asks first). Defaults to ~/Projekte/agentboard.
    pub projects_dir: Option<PathBuf>,
    /// Refuse to create worktrees / run dirs when less space is free.
    pub min_free_mb: u64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TerminalConfig {
    /// argv of the terminal emulator. Placeholders: {instance} {class} {title}.
    /// (Alacritty: `--class <class>,<instance>`; the window is found again via the WM_CLASS instance.)
    /// The tmux attach command is appended after these arguments.
    pub command: Vec<String>,
    /// Try to focus an already open terminal window via `bspc` before opening a new one.
    pub focus_existing_with_bspc: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct TmuxConfig {
    pub binary: String,
    /// Dedicated tmux server socket name so AgentBoard never touches your own sessions.
    pub socket: String,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PiConfig {
    /// Pi's normal config directory (models.json with provider settings lives here).
    pub agent_dir: PathBuf,
    /// Pi launcher used for uncaged runs.
    pub launcher: PathBuf,
    /// Directory containing the managed Pi release (node_modules/.bin/pi). Auto-detected when empty.
    pub release_dir: Option<PathBuf>,
    /// Node.js installation used by Pi. Auto-detected when empty.
    pub node_dir: Option<PathBuf>,
    /// Model passed with --model. None = Pi's default model.
    pub model: Option<String>,
    /// Keys copied from Pi's settings.json into the per-run curated settings.
    /// `packages` / `extensions` are deliberately not copied.
    pub settings_keys: Vec<String>,
    /// Files from agent_dir bind-mounted read-only into the curated per-run Pi
    /// config dir. They may contain credentials (models.json holds API keys).
    pub credential_files: Vec<String>,
    /// Send an initial "start the task" message so Pi begins immediately.
    pub autostart: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CageConfig {
    /// When true, Pi is never started outside the cage unless the user
    /// explicitly chooses an uncaged start for one run.
    pub required: bool,
    pub bwrap: PathBuf,
    pub network: bool,
    /// "commit" (default): git objects, this run's branch refs and worktree
    ///   metadata writable; hooks, config and other refs read-only.
    /// "readonly": all git metadata read-only (git status/diff work, commits fail).
    /// "hidden": git metadata not mounted at all.
    pub git_metadata: String,
    /// Read-only /etc entries visible in the cage.
    pub etc_paths: Vec<String>,
    /// Paths that must NOT be visible inside the cage; checked by the preflight probe.
    pub must_be_hidden: Vec<PathBuf>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct HermesConfig {
    pub binary: String,
    /// Extra arguments for `hermes chat` (e.g. ["-m", "provider/model"]).
    pub args: Vec<String>,
}

impl Default for HermesConfig {
    fn default() -> Self {
        HermesConfig { binary: "hermes".into(), args: vec![] }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionsConfig {
    /// Allow `run start --yes` without an interactive confirmation (e.g. by Hermes).
    /// Only ever applies to caged runs. Uncaged starts always need interactive approval.
    pub allow_noninteractive_start: bool,
}

pub fn home() -> PathBuf {
    std::env::var_os("HOME").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/"))
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() && Path::new(&v).is_absolute() => PathBuf::from(v),
        _ => home().join(fallback),
    }
}

impl Default for PathsConfig {
    fn default() -> Self {
        PathsConfig { data_dir: None, worktree_dir: None, projects_dir: None, min_free_mb: 1024 }
    }
}

impl Default for TerminalConfig {
    fn default() -> Self {
        TerminalConfig {
            command: vec![
                "alacritty".into(),
                "--class".into(),
                "{class},{instance}".into(),
                "-T".into(),
                "{title}".into(),
                "-e".into(),
            ],
            focus_existing_with_bspc: true,
        }
    }
}

impl Default for TmuxConfig {
    fn default() -> Self {
        TmuxConfig { binary: "tmux".into(), socket: "agentboard".into() }
    }
}

impl Default for PiConfig {
    fn default() -> Self {
        let agent = home().join(".pi/agent");
        PiConfig {
            launcher: agent.join("bin/pi"),
            agent_dir: agent,
            release_dir: None,
            node_dir: None,
            model: None,
            settings_keys: [
                "defaultProvider",
                "defaultModel",
                "defaultThinkingLevel",
                "enabledModels",
                "compaction",
                "retry",
                "theme",
                "hideThinkingBlock",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            credential_files: vec!["models.json".into()],
            autostart: true,
        }
    }
}

impl Default for CageConfig {
    fn default() -> Self {
        CageConfig {
            required: true,
            bwrap: "/usr/bin/bwrap".into(),
            network: true,
            git_metadata: "commit".into(),
            etc_paths: [
                "/etc/resolv.conf",
                "/etc/hosts",
                "/etc/nsswitch.conf",
                "/etc/ssl",
                "/etc/ca-certificates",
                "/etc/passwd",
                "/etc/group",
                "/etc/ld.so.cache",
                "/etc/alternatives",
                "/etc/localtime",
                "/etc/gitconfig",
                "/etc/mime.types",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            must_be_hidden: vec![],
        }
    }
}

impl Default for PermissionsConfig {
    fn default() -> Self {
        PermissionsConfig { allow_noninteractive_start: false }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            paths: PathsConfig::default(),
            terminal: TerminalConfig::default(),
            tmux: TmuxConfig::default(),
            pi: PiConfig::default(),
            cage: CageConfig::default(),
            permissions: PermissionsConfig::default(),
            hermes: HermesConfig::default(),
            source: None,
        }
    }
}

pub fn default_config_path() -> PathBuf {
    if let Some(p) = std::env::var_os("AGENTBOARD_CONFIG") {
        return PathBuf::from(p);
    }
    xdg("XDG_CONFIG_HOME", ".config").join("agentboard/config.toml")
}

impl Config {
    /// Load config from AGENTBOARD_CONFIG / XDG path. A missing file means defaults.
    pub fn load() -> AbResult<Config> {
        Self::load_from(&default_config_path())
    }

    pub fn load_from(path: &Path) -> AbResult<Config> {
        let mut cfg = if path.exists() {
            let text = std::fs::read_to_string(path)?;
            toml::from_str::<Config>(&text)
                .map_err(|e| AbError::Invalid(format!("config {}: {e}", path.display())))?
        } else {
            Config::default()
        };
        cfg.source = Some(path.to_path_buf());
        Ok(cfg)
    }

    pub fn data_dir(&self) -> PathBuf {
        if let Some(p) = std::env::var_os("AGENTBOARD_DATA_DIR") {
            return PathBuf::from(p);
        }
        self.paths
            .data_dir
            .clone()
            .unwrap_or_else(|| xdg("XDG_DATA_HOME", ".local/share").join("agentboard"))
    }

    pub fn db_path(&self) -> PathBuf {
        self.data_dir().join("board.sqlite3")
    }
    pub fn runs_dir(&self) -> PathBuf {
        self.data_dir().join("runs")
    }
    pub fn run_dir(&self, run_id: &str) -> PathBuf {
        self.runs_dir().join(run_id)
    }
    /// Parent folder for new project folders; never the bare home directory.
    pub fn projects_root(&self) -> PathBuf {
        self.paths.projects_dir.clone().unwrap_or_else(|| home().join("Projekte").join("agentboard"))
    }

    pub fn exports_dir(&self) -> PathBuf {
        self.data_dir().join("exports")
    }
    pub fn worktree_root(&self) -> PathBuf {
        self.paths.worktree_dir.clone().unwrap_or_else(|| self.data_dir().join("worktrees"))
    }
    pub fn assets_dir(&self) -> PathBuf {
        self.data_dir().join("assets")
    }

    /// Resolve the Pi release directory (contains node_modules/.bin/pi).
    pub fn pi_release_dir(&self) -> AbResult<PathBuf> {
        if let Some(d) = &self.pi.release_dir {
            return Ok(d.clone());
        }
        let install = self.pi.agent_dir.join("install");
        let ver = std::fs::read_to_string(install.join("current-version")).map_err(|e| {
            AbError::Environment(format!(
                "cannot read Pi version file {}: {e}",
                install.join("current-version").display()
            ))
        })?;
        let ver = ver.trim();
        if ver.is_empty() || ver.contains('/') || ver.starts_with('.') {
            return Err(AbError::Environment(format!("invalid Pi version string '{ver}'")));
        }
        let dir = install.join("releases").join(ver);
        if !dir.join("node_modules/.bin/pi").exists() {
            return Err(AbError::Environment(format!("Pi executable missing in {}", dir.display())));
        }
        Ok(dir)
    }

    /// Resolve the Node.js installation used by Pi (canonical path, no symlinks).
    pub fn pi_node_dir(&self) -> AbResult<PathBuf> {
        let d = match &self.pi.node_dir {
            Some(d) => d.clone(),
            None => xdg("XDG_DATA_HOME", ".local/share").join("pi-node/current"),
        };
        let d = std::fs::canonicalize(&d)
            .map_err(|e| AbError::Environment(format!("Pi node dir {}: {e}", d.display())))?;
        if !d.join("bin/node").exists() {
            return Err(AbError::Environment(format!("node binary missing in {}", d.display())));
        }
        Ok(d)
    }

    /// Persist one permission flag into the config file (other keys are kept; comments are not).
    pub fn set_allow_noninteractive_start(&mut self, on: bool) -> AbResult<()> {
        let path = self.source.clone().unwrap_or_else(default_config_path);
        let mut table: toml::Table = if path.exists() {
            std::fs::read_to_string(&path)?.parse().map_err(|e| AbError::Invalid(format!("config {}: {e}", path.display())))?
        } else {
            toml::Table::new()
        };
        let perms = table.entry("permissions").or_insert_with(|| toml::Value::Table(toml::Table::new()));
        if let Some(t) = perms.as_table_mut() {
            t.insert("allow_noninteractive_start".into(), toml::Value::Boolean(on));
        }
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        crate::util::write_atomic(&path, toml::to_string_pretty(&table).map_err(|e| AbError::Other(e.to_string()))?.as_bytes())?;
        self.permissions.allow_noninteractive_start = on;
        Ok(())
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}
