//! Recipes: reviewed, pinned, versioned entry points that recompute a measurement offline, without a
//! model, from the raw outputs of a candidate.
//!
//! A recipe is a directory with `recipe.toml` (name, version, entry argv without a shell, typed
//! parameters, input globs, the expected case inventory, the output contract and resource limits).
//! A recipe is *untrusted* until the owner pins its exact files (`recipe_pins`, keyed by the sha256 of
//! the directory); any change of any file gives another digest and the recipe is untrusted again.
//! The directory is read once into memory, digested from those bytes and staged from the same bytes,
//! so what is pinned is exactly what runs.

use crate::error::{AbError, AbResult};
use crate::sha256::{hex_of, Sha256};
use crate::invalid;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::io::Read;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Component, Path, PathBuf};

pub const MAX_RECIPE_FILES: usize = 2000;
pub const MAX_RECIPE_FILE_BYTES: u64 = 8 * 1024 * 1024;
pub const MAX_RECIPE_BYTES: u64 = 32 * 1024 * 1024;
pub const MAX_CASES: usize = 10_000;
pub const MAX_CASE_ID_LEN: usize = 128;

/// Resource limits of one recipe run. The recipe names them (within the ceilings); the preview shows them.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Limits {
    pub wall_seconds: u64,
    pub cpu_seconds: u64,
    pub memory_mb: u64,
    pub processes: u64,
    pub max_output_mb: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Limits { wall_seconds: 60, cpu_seconds: 60, memory_mb: 1024, processes: 64, max_output_mb: 16 }
    }
}

/// Ceilings no recipe can raise.
pub const CEILING: Limits = Limits { wall_seconds: 3600, cpu_seconds: 3600, memory_mb: 8192, processes: 512, max_output_mb: 256 };

impl Limits {
    pub fn check(&self) -> AbResult<()> {
        let c = &CEILING;
        for (n, v, max) in [("wall_seconds", self.wall_seconds, c.wall_seconds), ("cpu_seconds", self.cpu_seconds, c.cpu_seconds), ("memory_mb", self.memory_mb, c.memory_mb), ("processes", self.processes, c.processes), ("max_output_mb", self.max_output_mb, c.max_output_mb)] {
            if v == 0 || v > max {
                return Err(invalid!("recipe limit {n} = {v} must be between 1 and {max}"));
            }
        }
        Ok(())
    }
    pub fn max_output_bytes(&self) -> u64 {
        self.max_output_mb * 1024 * 1024
    }
    pub fn line(&self) -> String {
        format!("wall {} s, cpu {} s, memory {} MB, processes {}, output {} MB", self.wall_seconds, self.cpu_seconds, self.memory_mb, self.processes, self.max_output_mb)
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ParamDef {
    pub name: String,
    /// `int` | `float` | `bool` | `string`
    #[serde(rename = "type")]
    pub ptype: String,
    #[serde(default)]
    pub unit: String,
    #[serde(default)]
    pub min: Option<f64>,
    #[serde(default)]
    pub max: Option<f64>,
    pub default: toml::Value,
    /// string parameters only: the allowed values.
    #[serde(default)]
    pub choices: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ValueDef {
    pub name: String,
    #[serde(default)]
    pub unit: String,
}

/// The expected case inventory: a fixed list, or a deterministic generator (`prefix` + a number).
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct CaseRule {
    pub ids: Vec<String>,
    pub prefix: Option<String>,
    pub start: i64,
    pub count: usize,
    /// Zero padding width of the generated number.
    pub pad: usize,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RecipeDef {
    pub name: String,
    pub version: String,
    pub entry: Vec<String>,
    #[serde(default, rename = "param")]
    pub params: Vec<ParamDef>,
    /// Globs relative to the candidate's folder; the files they match are hashed into the inputs digest.
    #[serde(default)]
    pub inputs: Vec<String>,
    pub cases: CaseRule,
    #[serde(default, rename = "value")]
    pub values: Vec<ValueDef>,
    #[serde(default)]
    pub limits: Limits,
}

/// A file of the recipe directory, read once.
#[derive(Clone, Debug)]
pub struct RecipeFile {
    pub rel: String,
    pub data: Vec<u8>,
    pub executable: bool,
}

#[derive(Clone, Debug)]
pub struct LoadedRecipe {
    pub dir: PathBuf,
    pub def: RecipeDef,
    pub digest: String,
    pub files: Vec<RecipeFile>,
}

fn name_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= 64 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-' || b == b'.')
}

/// A case id is a short plain token: it is used as a table key and printed.
pub fn case_id_ok(s: &str) -> bool {
    !s.is_empty() && s.len() <= MAX_CASE_ID_LEN && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b':'))
}

impl CaseRule {
    pub fn expand(&self) -> AbResult<Vec<String>> {
        let ids: Vec<String> = match &self.prefix {
            Some(p) => {
                if !self.ids.is_empty() {
                    return Err(invalid!("[cases]: give either ids or a generator (prefix, start, count), not both"));
                }
                (0..self.count as i64).map(|i| format!("{p}{:0w$}", self.start + i, w = self.pad)).collect()
            }
            None => self.ids.clone(),
        };
        if ids.is_empty() {
            return Err(invalid!("[cases]: the expected case inventory is empty"));
        }
        if ids.len() > MAX_CASES {
            return Err(invalid!("[cases]: {} cases is over the limit of {MAX_CASES}", ids.len()));
        }
        let mut seen = std::collections::BTreeSet::new();
        for id in &ids {
            if !case_id_ok(id) {
                return Err(invalid!("[cases]: '{id}' is not a valid case id (letters, digits, _ - . : up to {MAX_CASE_ID_LEN})"));
            }
            if !seen.insert(id) {
                return Err(invalid!("[cases]: case id '{id}' appears twice in the expected inventory"));
            }
        }
        Ok(ids)
    }
}

pub fn inventory_digest(ids: &[String]) -> String {
    let mut sorted: Vec<&String> = ids.iter().collect();
    sorted.sort();
    let mut h = Sha256::new();
    h.update(b"agentboard.inventory.v1\n");
    for i in sorted {
        h.update(format!("{i}\n").as_bytes());
    }
    h.finish_hex()
}

impl RecipeDef {
    pub fn parse(text: &str) -> AbResult<RecipeDef> {
        let def: RecipeDef = toml::from_str(text).map_err(|e| invalid!("recipe.toml: {e}"))?;
        def.validate()?;
        Ok(def)
    }

    fn validate(&self) -> AbResult<()> {
        if !name_ok(&self.name) {
            return Err(invalid!("recipe name '{}' must be 1-64 letters, digits, _ - .", self.name));
        }
        if self.version.is_empty() || self.version.len() > 32 || self.version.chars().any(|c| c.is_control()) {
            return Err(invalid!("recipe version must be 1-32 printable characters"));
        }
        if self.entry.is_empty() || self.entry.iter().any(|a| a.contains('\0') || a.is_empty()) {
            return Err(invalid!("entry must be a non-empty argument list (argv, no shell)"));
        }
        self.limits.check()?;
        self.cases.expand()?;
        let mut names = std::collections::BTreeSet::new();
        for p in &self.params {
            if !name_ok(&p.name) || !names.insert(p.name.clone()) {
                return Err(invalid!("parameter name '{}' is invalid or repeated", p.name));
            }
            if !matches!(p.ptype.as_str(), "int" | "float" | "bool" | "string") {
                return Err(invalid!("parameter {}: type must be int, float, bool or string", p.name));
            }
            if !p.choices.is_empty() && p.ptype != "string" {
                return Err(invalid!("parameter {}: choices exist for string parameters only", p.name));
            }
            // the default must itself satisfy the contract
            let dv = toml_to_json(&p.default);
            check_param(p, &dv).map_err(|e| invalid!("parameter {}: default: {e}", p.name))?;
        }
        let mut vn = std::collections::BTreeSet::new();
        for v in &self.values {
            if !name_ok(&v.name) || !vn.insert(v.name.clone()) {
                return Err(invalid!("value name '{}' is invalid or repeated", v.name));
            }
        }
        for g in &self.inputs {
            if g.is_empty() || g.starts_with('/') || g.split('/').any(|c| c == "..") || g.contains('\0') {
                return Err(invalid!("input pattern '{g}' must be relative to the candidate and without .."));
            }
        }
        Ok(())
    }

    pub fn inventory(&self) -> Vec<String> {
        self.cases.expand().unwrap_or_default()
    }

    /// Resolve `--param k=v` over the defaults. Unknown names and values outside the contract are refused.
    pub fn resolve_params(&self, given: &[(String, String)]) -> AbResult<BTreeMap<String, serde_json::Value>> {
        let mut out: BTreeMap<String, serde_json::Value> = self.params.iter().map(|p| (p.name.clone(), toml_to_json(&p.default))).collect();
        for (k, v) in given {
            let Some(p) = self.params.iter().find(|p| &p.name == k) else {
                return Err(invalid!("recipe {} has no parameter '{k}' (parameters: {})", self.name, self.params.iter().map(|p| p.name.as_str()).collect::<Vec<_>>().join(", ")));
            };
            let val = match p.ptype.as_str() {
                "int" => serde_json::Value::from(v.parse::<i64>().map_err(|_| invalid!("parameter {k}: '{v}' is not an integer"))?),
                "float" => {
                    let f: f64 = v.parse().map_err(|_| invalid!("parameter {k}: '{v}' is not a number"))?;
                    if !f.is_finite() {
                        return Err(invalid!("parameter {k}: '{v}' is not finite"));
                    }
                    serde_json::json!(f)
                }
                "bool" => serde_json::Value::Bool(match v.as_str() {
                    "true" => true,
                    "false" => false,
                    _ => return Err(invalid!("parameter {k}: '{v}' must be true or false")),
                }),
                _ => serde_json::Value::String(v.clone()),
            };
            check_param(p, &val).map_err(|e| invalid!("parameter {k}: {e}"))?;
            out.insert(k.clone(), val);
        }
        Ok(out)
    }
}

fn toml_to_json(v: &toml::Value) -> serde_json::Value {
    match v {
        toml::Value::String(s) => serde_json::Value::String(s.clone()),
        toml::Value::Integer(i) => serde_json::Value::from(*i),
        toml::Value::Float(f) => serde_json::json!(*f),
        toml::Value::Boolean(b) => serde_json::Value::Bool(*b),
        other => serde_json::Value::String(other.to_string()),
    }
}

fn check_param(p: &ParamDef, v: &serde_json::Value) -> Result<(), String> {
    match (p.ptype.as_str(), v) {
        ("int", serde_json::Value::Number(n)) if n.is_i64() => {}
        ("float", serde_json::Value::Number(n)) if n.as_f64().is_some_and(f64::is_finite) => {}
        ("bool", serde_json::Value::Bool(_)) => {}
        ("string", serde_json::Value::String(s)) => {
            if s.len() > 256 || s.chars().any(|c| c.is_control()) {
                return Err("a string parameter is at most 256 printable characters".into());
            }
            if !p.choices.is_empty() && !p.choices.contains(s) {
                return Err(format!("'{s}' is not one of {}", p.choices.join(", ")));
            }
        }
        (t, other) => return Err(format!("{other} is not of type {t}")),
    }
    if let Some(f) = v.as_f64() {
        if p.min.is_some_and(|m| f < m) || p.max.is_some_and(|m| f > m) {
            return Err(format!("{f} is outside [{}, {}]{}", p.min.map(|m| m.to_string()).unwrap_or_else(|| "-inf".into()), p.max.map(|m| m.to_string()).unwrap_or_else(|| "inf".into()), if p.unit.is_empty() { String::new() } else { format!(" {}", p.unit) }));
        }
    }
    Ok(())
}

fn skip_name(name: &str) -> bool {
    name == "__pycache__" || name.ends_with(".pyc")
}

fn read_regular(path: &Path, rel: &str) -> AbResult<(Vec<u8>, bool)> {
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(path).map_err(|e| invalid!("recipe file {rel}: {e}"))?;
    let meta = f.metadata().map_err(|e| invalid!("recipe file {rel}: {e}"))?;
    if !meta.is_file() {
        return Err(invalid!("recipe file {rel} is not a regular file"));
    }
    if meta.len() > MAX_RECIPE_FILE_BYTES {
        return Err(invalid!("recipe file {rel} is {} bytes, over the {MAX_RECIPE_FILE_BYTES} byte limit", meta.len()));
    }
    let mut data = vec![];
    f.take(MAX_RECIPE_FILE_BYTES + 1).read_to_end(&mut data).map_err(|e| invalid!("recipe file {rel}: {e}"))?;
    Ok((data, meta.mode() & 0o111 != 0))
}

fn collect(root: &Path, dir: &Path, depth: usize, out: &mut Vec<RecipeFile>, total: &mut u64) -> AbResult<()> {
    if depth > 12 {
        return Err(invalid!("recipe directory is nested deeper than 12 levels"));
    }
    let mut names: Vec<std::fs::DirEntry> = std::fs::read_dir(dir)?.flatten().collect();
    names.sort_by_key(|e| e.file_name());
    for e in names {
        let name = e.file_name().to_string_lossy().to_string();
        if skip_name(&name) {
            continue;
        }
        let rel = e.path().strip_prefix(root).map(|p| p.to_string_lossy().to_string()).unwrap_or(name.clone());
        let ft = e.file_type()?;
        if ft.is_symlink() {
            return Err(invalid!("recipe directory contains a symlink ({rel}); a recipe must be plain files"));
        }
        if ft.is_dir() {
            collect(root, &e.path(), depth + 1, out, total)?;
        } else if ft.is_file() {
            if out.len() >= MAX_RECIPE_FILES {
                return Err(invalid!("recipe directory has more than {MAX_RECIPE_FILES} files"));
            }
            let (data, executable) = read_regular(&e.path(), &rel)?;
            *total += data.len() as u64;
            if *total > MAX_RECIPE_BYTES {
                return Err(invalid!("recipe directory is over {MAX_RECIPE_BYTES} bytes"));
            }
            out.push(RecipeFile { rel, data, executable });
        } else {
            return Err(invalid!("recipe directory contains {rel}, which is not a regular file"));
        }
    }
    Ok(())
}

pub fn digest_files(files: &[RecipeFile]) -> String {
    let mut h = Sha256::new();
    h.update(b"agentboard.recipe.v1\n");
    for f in files {
        h.update(format!("{}\0{}\0{}\0{}\n", f.rel, f.executable as u8, f.data.len(), hex_of(&f.data)).as_bytes());
    }
    h.finish_hex()
}

/// Read a recipe directory (once) and parse its `recipe.toml`.
pub fn load(dir: &Path) -> AbResult<LoadedRecipe> {
    let canon = std::fs::canonicalize(dir).map_err(|e| AbError::NotFound(format!("recipe {}: {e}", dir.display())))?;
    if !canon.is_dir() {
        return Err(invalid!("{} is not a directory", canon.display()));
    }
    let mut files = vec![];
    let mut total = 0;
    collect(&canon, &canon, 0, &mut files, &mut total)?;
    files.sort_by(|a, b| a.rel.cmp(&b.rel));
    let toml = files.iter().find(|f| f.rel == "recipe.toml").ok_or_else(|| AbError::NotFound(format!("{}/recipe.toml", canon.display())))?;
    let text = std::str::from_utf8(&toml.data).map_err(|_| invalid!("recipe.toml is not UTF-8"))?;
    let def = RecipeDef::parse(text)?;
    let digest = digest_files(&files);
    Ok(LoadedRecipe { dir: canon, def, digest, files })
}

impl LoadedRecipe {
    /// Write the exact bytes that were digested into `dst` (a fresh directory).
    pub fn stage(&self, dst: &Path) -> AbResult<()> {
        use std::os::unix::fs::PermissionsExt;
        for f in &self.files {
            let rel = Path::new(&f.rel);
            if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
                return Err(invalid!("recipe file path {} is not plain", f.rel));
            }
            let p = dst.join(rel);
            if let Some(d) = p.parent() {
                std::fs::create_dir_all(d)?;
            }
            std::fs::write(&p, &f.data)?;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(if f.executable { 0o755 } else { 0o644 }))?;
        }
        Ok(())
    }
}

// ------------------------------------------------------------------ inputs

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct InputFile {
    pub path: String,
    pub sha256: String,
    pub size: u64,
}

/// `*` and `?` stay inside a path segment, `**` as a whole segment matches any number of segments.
pub fn glob_match(pattern: &str, path: &str) -> bool {
    fn seg(p: &[u8], s: &[u8]) -> bool {
        match (p.first(), s.first()) {
            (None, None) => true,
            (Some(b'*'), _) => seg(&p[1..], s) || (!s.is_empty() && seg(p, &s[1..])),
            (Some(b'?'), Some(_)) => seg(&p[1..], &s[1..]),
            (Some(a), Some(b)) if a == b => seg(&p[1..], &s[1..]),
            _ => false,
        }
    }
    fn parts(p: &[&str], s: &[&str]) -> bool {
        match p.first() {
            None => s.is_empty(),
            Some(&"**") => (0..=s.len()).any(|i| parts(&p[1..], &s[i..])),
            Some(seg_p) => !s.is_empty() && seg(seg_p.as_bytes(), s[0].as_bytes()) && parts(&p[1..], &s[1..]),
        }
    }
    let p: Vec<&str> = pattern.split('/').collect();
    let s: Vec<&str> = path.split('/').collect();
    parts(&p, &s)
}

pub const MAX_INPUT_FILES: usize = 5000;
pub const MAX_INPUT_FILE_BYTES: u64 = 256 * 1024 * 1024;

fn walk_inputs(root: &Path, dir: &Path, depth: usize, patterns: &[String], out: &mut Vec<InputFile>, problems: &mut Vec<String>) {
    if depth > 30 {
        return;
    }
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<std::fs::DirEntry> = rd.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for e in entries {
        let name = e.file_name().to_string_lossy().to_string();
        let Ok(ft) = e.file_type() else { continue };
        if ft.is_dir() {
            if name == ".git" {
                continue;
            }
            walk_inputs(root, &e.path(), depth + 1, patterns, out, problems);
            continue;
        }
        let rel = e.path().strip_prefix(root).map(|p| p.to_string_lossy().to_string()).unwrap_or(name);
        if !patterns.iter().any(|p| glob_match(p, &rel)) {
            continue;
        }
        if ft.is_symlink() {
            problems.push(format!("input {rel} is a symlink and is not followed"));
            continue;
        }
        if !ft.is_file() {
            continue;
        }
        if out.len() >= MAX_INPUT_FILES {
            problems.push(format!("more than {MAX_INPUT_FILES} input files match"));
            return;
        }
        let f = match std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(e.path()) {
            Ok(f) => f,
            Err(err) => {
                problems.push(format!("input {rel}: {err}"));
                continue;
            }
        };
        let Ok(meta) = f.metadata() else { continue };
        if meta.len() > MAX_INPUT_FILE_BYTES {
            problems.push(format!("input {rel} is {} bytes, over the {MAX_INPUT_FILE_BYTES} byte limit", meta.len()));
            continue;
        }
        let mut h = Sha256::new();
        let mut buf = vec![0u8; 64 * 1024];
        let mut r = f;
        loop {
            match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => h.update(&buf[..n]),
                Err(err) => {
                    problems.push(format!("input {rel}: {err}"));
                    break;
                }
            }
        }
        out.push(InputFile { path: rel, sha256: h.finish_hex(), size: meta.len() });
    }
}

/// The files of the candidate's folder the recipe declares as inputs, with their hashes, and what is wrong
/// with them (a pattern that matches nothing, an oversized file, a symlink).
pub fn collect_inputs(root: &Path, patterns: &[String]) -> (Vec<InputFile>, Vec<String>) {
    let mut out = vec![];
    let mut problems = vec![];
    if !patterns.is_empty() {
        walk_inputs(root, root, 0, patterns, &mut out, &mut problems);
    }
    out.sort_by(|a, b| a.path.cmp(&b.path));
    for p in patterns {
        if !out.iter().any(|f| glob_match(p, &f.path)) {
            problems.push(format!("input pattern '{p}' matches no file in the candidate"));
        }
    }
    (out, problems)
}

pub fn inputs_digest(files: &[InputFile]) -> String {
    let mut h = Sha256::new();
    h.update(b"agentboard.inputs.v1\n");
    for f in files {
        h.update(format!("{}\0{}\0{}\n", f.path, f.size, f.sha256).as_bytes());
    }
    h.finish_hex()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn globs() {
        assert!(glob_match("data/*.csv", "data/a.csv"));
        assert!(!glob_match("data/*.csv", "data/x/a.csv"));
        assert!(glob_match("**/*.csv", "a/b/c.csv"));
        assert!(glob_match("**/*.csv", "c.csv"));
        assert!(glob_match("d?ta", "data"));
        assert!(!glob_match("data", "data/a"));
    }

    #[test]
    fn inventory_rules() {
        let r = CaseRule { prefix: Some("c".into()), start: 1, count: 3, pad: 2, ..Default::default() };
        assert_eq!(r.expand().unwrap(), vec!["c01", "c02", "c03"]);
        let dup = CaseRule { ids: vec!["a".into(), "a".into()], ..Default::default() };
        assert!(dup.expand().is_err());
        assert!(CaseRule::default().expand().is_err());
        assert_eq!(inventory_digest(&["b".into(), "a".into()]), inventory_digest(&["a".into(), "b".into()]));
    }
}
