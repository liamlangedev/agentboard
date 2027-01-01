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
    pub omp: OmpConfig,
    pub run: RunConfig,
    pub cage: CageConfig,
    pub permissions: PermissionsConfig,
    pub github: GithubConfig,
    /// `[prices.<model>]`: per million tokens, for the optional cost estimate. No built-in table.
    pub prices: std::collections::BTreeMap<String, ModelPrice>,
    /// Loaded from this file (not serialized).
    #[serde(skip)]
    pub source: Option<PathBuf>,
    /// Sections of an old configuration that no longer do anything (`[pi]`, `[hermes]`); ignored on
    /// load, reported by `doctor` (not serialized).
    #[serde(skip)]
    pub legacy_keys: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PathsConfig {
    /// Defaults to $XDG_DATA_HOME/agentboard.
    pub data_dir: Option<PathBuf>,
    /// Defaults to <data_dir>/worktrees.
    pub worktree_dir: Option<PathBuf>,
    /// Where new project folders are created (the orchestrator asks first). Defaults to ~/Agentboard.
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

/// Which agent program new runs use unless the start says otherwise.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct RunConfig {
    /// "omp" (the only agent program). Old configurations with "pi" are refused at the start of a run.
    pub harness: String,
}

/// omp (oh-my-pi) as a worker. The cage gives it an empty home and a per-run agent directory, so
/// nothing of the user's own `~/.omp` (login, settings, history) is used except what is listed in the
/// start preview.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct OmpConfig {
    /// The omp executable (one self-contained binary). None: `~/.local/bin/omp`, then PATH.
    pub binary: Option<PathBuf>,
    /// Passed as `--model` (for example `openai-codex/gpt-6-luna`). There is no default: omp's own
    /// default model lives in the user's `~/.omp`, which the cage does not see.
    pub model: Option<String>,
    /// Passed as `--thinking` (off, minimal, low, medium, high, xhigh, max, auto). None: omp default.
    pub thinking: Option<String>,
    /// Provider whose login is handed to the cage: AgentBoard runs `omp token <provider>` on the host
    /// when a run starts and gives the cage that one token as a read-only file. None: the provider
    /// part of the model (`provider/model`). "none": no credential (a local model).
    pub credential_provider: Option<String>,
    /// Environment variable the cage's omp reads that token from. None: the known name for the
    /// provider (`openai-codex` -> `OPENAI_CODEX_OAUTH_TOKEN`); other providers must set it.
    pub credential_env: Option<String>,
    /// Another way to obtain the token (argv; the last line printed is the token), for example a
    /// command of your own secret store. None: `omp token <provider>`.
    pub credential_command: Option<Vec<String>>,
    /// An omp `models.yml` with custom providers, copied into each run's omp agent directory.
    /// omp's own login store and ~/.pi/~/.omp directories are not visible in the cage, so the file
    /// should read the token from the variable named by `credential_env`, for example
    /// `apiKey: "!printenv A6API_API_KEY"`.
    pub models_yml: Option<PathBuf>,
    /// Send an initial "start the task" message so omp begins immediately.
    pub autostart: bool,
}

impl Default for OmpConfig {
    fn default() -> Self {
        OmpConfig { binary: None, model: None, thinking: None, credential_provider: None, credential_env: None, credential_command: None, models_yml: None, autostart: true }
    }
}

impl Default for RunConfig {
    fn default() -> Self {
        RunConfig { harness: "omp".into() }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct CageConfig {
    /// When true, the agent is never started outside the cage unless the user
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
    /// Hardware devices in the cage: "all" (default; serial, USB, hidraw, i2c, spi, gpio, video, sound
    /// nodes that exist when a run starts) or "none". Never block devices; the cage always keeps its
    /// own /dev/pts and /dev/shm.
    pub devices: String,
}

/// Prices of one model per million tokens, in whatever currency the owner means. Missing = 0 is NOT
/// assumed: a model without an entry has no estimate.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct ModelPrice {
    pub input: f64,
    pub cache_read: f64,
    pub output: f64,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct PermissionsConfig {
    /// Legacy configuration, retained for loading old files. It grants no authority.
    pub allow_noninteractive_start: bool,
}

/// `[github]`: a private GitHub copy of every project folder is the default. `AGENTBOARD_GITHUB=off`
/// in the environment switches all of it off and wins over this section.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct GithubConfig {
    pub enabled: bool,
    /// Only "private" is created automatically; "public" is refused (see docs/security.md).
    pub visibility: String,
    /// Push `ab/...` run branches (and new project folders) to a private GitHub repository.
    pub auto_push: bool,
    /// The GitHub CLI.
    pub binary: String,
}

impl Default for GithubConfig {
    fn default() -> Self {
        GithubConfig { enabled: true, visibility: "private".into(), auto_push: true, binary: "gh".into() }
    }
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
                "/etc/fonts",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            must_be_hidden: vec![],
            devices: "all".into(),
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
            omp: OmpConfig::default(),
            run: RunConfig::default(),
            cage: CageConfig::default(),
            permissions: PermissionsConfig::default(),
            github: GithubConfig::default(),
            prices: Default::default(),
            source: None,
            legacy_keys: vec![],
        }
    }
}

/// Configuration sections of removed features: still accepted in old files, ignored.
pub const LEGACY_SECTIONS: &[&str] = &["pi", "hermes"];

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
        let mut legacy_keys = vec![];
        let mut cfg = if path.exists() {
            let text = std::fs::read_to_string(path)?;
            if let Ok(toml::Value::Table(t)) = toml::from_str::<toml::Value>(&text) {
                legacy_keys = LEGACY_SECTIONS.iter().filter(|k| t.contains_key(**k)).map(|k| k.to_string()).collect();
            }
            toml::from_str::<Config>(&text)
                .map_err(|e| AbError::Invalid(format!("config {}: {e}", path.display())))?
        } else {
            Config::default()
        };
        cfg.source = Some(path.to_path_buf());
        cfg.legacy_keys = legacy_keys;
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
        self.paths.projects_dir.clone().unwrap_or_else(|| home().join("Agentboard"))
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

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}
