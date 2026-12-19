//! Loads `sdkgen.yaml` and layers environment variables and `--set` overrides on top of it.
//!
//! Precedence, the later winning: defaults < YAML file < `SDKGEN__*` environment variables < `--set` < dedicated
//! CLI flags (applied by the CLI as `--set` entries after the user's own).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde_json::{Map, Value};

use crate::config::Config;

/// Prefix of environment variables that override configuration keys: `SDKGEN__TARGETS__RUST__OUT=../rust-sdk`.
pub const ENV_OVERRIDE_PREFIX: &str = "SDKGEN__";

/// File names looked up in the working directory when no config path is given.
pub const DEFAULT_CONFIG_FILES: &[&str] = &["sdkgen.yaml", "sdkgen.yml", ".sdkgen.yaml"];

/// Inputs of [`load_config`].
#[derive(Debug, Default, Clone)]
pub struct LoadOptions {
    /// Explicit config file. `None` looks for [`DEFAULT_CONFIG_FILES`] in `cwd`.
    pub config_path: Option<PathBuf>,
    /// Working directory; relative paths without a config file resolve against it.
    pub cwd: PathBuf,
    /// Environment, usually `std::env::vars()`. Only `SDKGEN__*` entries are read here.
    pub env: Vec<(String, String)>,
    /// `key.path=value` overrides, applied in order.
    pub sets: Vec<String>,
}

/// A resolved configuration.
#[derive(Debug, Clone)]
pub struct LoadedConfig {
    /// The merged configuration.
    pub config: Config,
    /// Directory that relative paths in the configuration resolve against.
    pub root: PathBuf,
    /// The file that was read, if any.
    pub file: Option<PathBuf>,
    /// The merged configuration before it was typed, for `sdkgen config show`.
    pub raw: Value,
}

impl LoadedConfig {
    /// Resolves a path from the configuration against its root.
    pub fn resolve(&self, path: &str) -> PathBuf {
        let path = Path::new(path);
        let joined = if path.is_absolute() { path.to_path_buf() } else { self.root.join(path) };
        // Drop `.` segments so reports show `sdk/out`, not `sdk/./out`.
        joined.components().filter(|c| !matches!(c, std::path::Component::CurDir)).collect()
    }
}

/// Reads the config file (if any), interpolates `${VAR}`, then applies env and `--set` overrides.
pub fn load_config(options: &LoadOptions) -> Result<LoadedConfig> {
    let file = match &options.config_path {
        Some(path) => {
            let path = if path.is_absolute() { path.clone() } else { options.cwd.join(path) };
            if !path.exists() {
                bail!("config file {} does not exist", path.display());
            }
            Some(path)
        }
        None => DEFAULT_CONFIG_FILES.iter().map(|name| options.cwd.join(name)).find(|path| path.exists()),
    };

    let mut raw = match &file {
        Some(path) => {
            let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
            let yaml: serde_yaml::Value =
                serde_yaml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
            let json = serde_json::to_value(yaml).context("config must be a YAML mapping")?;
            if json.is_null() { Value::Object(Map::new()) } else { json }
        }
        None => Value::Object(Map::new()),
    };
    if !raw.is_object() {
        bail!("the config file must contain a mapping at the top level");
    }

    let lookup = |name: &str| options.env.iter().find(|(key, _)| key == name).map(|(_, value)| value.clone());
    interpolate(&mut raw, &lookup).context("interpolating ${VAR} references")?;

    let mut env_overrides: Vec<_> = options
        .env
        .iter()
        .filter(|(key, _)| key.starts_with(ENV_OVERRIDE_PREFIX) && key.len() > ENV_OVERRIDE_PREFIX.len())
        .collect();
    env_overrides.sort();
    for (key, value) in env_overrides {
        let path = env_key_to_path(&key[ENV_OVERRIDE_PREFIX.len()..]);
        set_path(&mut raw, &path, parse_scalar(value)).with_context(|| format!("applying {key}"))?;
    }

    for entry in &options.sets {
        let (key, value) =
            entry.split_once('=').with_context(|| format!("--set {entry:?} must look like key.path=value"))?;
        let path = split_path(key.trim());
        set_path(&mut raw, &path, parse_scalar(value)).with_context(|| format!("applying --set {entry}"))?;
    }

    let config: Config = serde_json::from_value(raw.clone()).map_err(|error| {
        anyhow::anyhow!(
            "invalid configuration: {error}{}",
            file.as_ref().map(|f| format!(" (in {})", f.display())).unwrap_or_default()
        )
    })?;
    if config.version != 1 {
        bail!("unsupported config version {}; this sdkgen understands version 1", config.version);
    }

    let root = file.as_ref().and_then(|f| f.parent().map(Path::to_path_buf)).unwrap_or_else(|| options.cwd.clone());
    Ok(LoadedConfig { config, root, file, raw })
}

/// `TARGETS__RUST__OUT` → `["targets", "rust", "out"]`. A single `_` stays inside the key (`BASE_URL` → `base_url`).
pub fn env_key_to_path(key: &str) -> Vec<String> {
    key.split("__").map(|segment| segment.to_ascii_lowercase()).collect()
}

/// `targets.rust.out` → segments; `resources."payment-links".doc` keeps the quoted key whole.
pub fn split_path(key: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut quoted = false;
    for ch in key.chars() {
        match ch {
            '"' => quoted = !quoted,
            '.' if !quoted => segments.push(std::mem::take(&mut current)),
            _ => current.push(ch),
        }
    }
    segments.push(current);
    segments
}

/// Reads an override value as YAML so `true`, `42`, `[a, b]` and `{a: 1}` keep their types. Plain text stays a string.
pub fn parse_scalar(value: &str) -> Value {
    match serde_yaml::from_str::<serde_yaml::Value>(value) {
        Ok(yaml) => match serde_json::to_value(yaml) {
            Ok(Value::Null) if !value.trim().is_empty() && value.trim() != "null" && value.trim() != "~" => {
                Value::String(value.to_owned())
            }
            Ok(json) => json,
            Err(_) => Value::String(value.to_owned()),
        },
        Err(_) => Value::String(value.to_owned()),
    }
}

/// Sets `value` at `path`, creating mappings on the way. A numeric segment indexes an existing array.
pub fn set_path(root: &mut Value, path: &[String], value: Value) -> Result<()> {
    if path.is_empty() || path.iter().any(String::is_empty) {
        bail!("empty key in path {:?}", path.join("."));
    }
    let mut node = root;
    for (index, segment) in path.iter().enumerate() {
        let last = index + 1 == path.len();
        if let Value::Array(items) = node {
            let position: usize = segment.parse().with_context(|| format!("{segment:?} is not an array index"))?;
            let len = items.len();
            let slot =
                items.get_mut(position).with_context(|| format!("index {position} is out of range (len {len})"))?;
            if last {
                *slot = value;
                return Ok(());
            }
            node = slot;
            continue;
        }
        if !node.is_object() {
            *node = Value::Object(Map::new());
        }
        let map = node.as_object_mut().expect("object");
        if last {
            map.insert(segment.clone(), value);
            return Ok(());
        }
        node = map.entry(segment.clone()).or_insert_with(|| Value::Object(Map::new()));
    }
    Ok(())
}

/// Replaces `${VAR}` and `${VAR:-default}` in every string. `$${` writes a literal `${`.
fn interpolate(value: &mut Value, lookup: &dyn Fn(&str) -> Option<String>) -> Result<()> {
    match value {
        Value::String(text) => {
            if text.contains("${") {
                *text = interpolate_str(text, lookup)?;
            }
        }
        Value::Array(items) => {
            for item in items {
                interpolate(item, lookup)?;
            }
        }
        Value::Object(map) => {
            for item in map.values_mut() {
                interpolate(item, lookup)?;
            }
        }
        _ => {}
    }
    Ok(())
}

/// Interpolates one string. See [`interpolate`].
pub fn interpolate_str(text: &str, lookup: &dyn Fn(&str) -> Option<String>) -> Result<String> {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find("${") {
        if start > 0 && rest.as_bytes()[start - 1] == b'$' {
            out.push_str(&rest[..start - 1]);
            out.push_str("${");
            rest = &rest[start + 2..];
            continue;
        }
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        let end = after.find('}').with_context(|| format!("unclosed ${{ in {text:?}"))?;
        let expr = &after[..end];
        let (name, default) = match expr.split_once(":-") {
            Some((name, default)) => (name, Some(default)),
            None => (expr, None),
        };
        match (lookup(name), default) {
            (Some(value), _) if !value.is_empty() => out.push_str(&value),
            (_, Some(default)) => out.push_str(default),
            (Some(value), None) => out.push_str(&value),
            (None, None) => {
                bail!("environment variable {name} is not set (write ${{{name}:-default}} to give a default)")
            }
        }
        rest = &after[end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn options(dir: &Path, env: &[(&str, &str)], sets: &[&str]) -> LoadOptions {
        LoadOptions {
            config_path: None,
            cwd: dir.to_path_buf(),
            env: env.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            sets: sets.iter().map(|s| s.to_string()).collect(),
        }
    }

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sdkgen-loader-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn precedence_is_yaml_then_env_then_set() {
        let dir = temp_dir("precedence");
        std::fs::write(
            dir.join("sdkgen.yaml"),
            "spec: ${SPEC_PATH:-api.json}\nproject:\n  name: Acme\ntargets:\n  rust:\n    out: yaml-out\n",
        )
        .unwrap();

        let loaded = load_config(&options(&dir, &[], &[])).unwrap();
        assert_eq!(loaded.config.spec.as_deref(), Some("api.json"));
        assert_eq!(loaded.config.targets["rust"].out.as_deref(), Some("yaml-out"));

        let loaded = load_config(&options(
            &dir,
            &[
                ("SPEC_PATH", "other.json"),
                ("SDKGEN__TARGETS__RUST__OUT", "env-out"),
                ("SDKGEN__HTTP__MAX_RETRIES", "5"),
            ],
            &[],
        ))
        .unwrap();
        assert_eq!(loaded.config.spec.as_deref(), Some("other.json"));
        assert_eq!(loaded.config.targets["rust"].out.as_deref(), Some("env-out"));
        assert_eq!(loaded.config.http.max_retries, 5);

        let loaded = load_config(&options(
            &dir,
            &[("SDKGEN__TARGETS__RUST__OUT", "env-out")],
            &["targets.rust.out=set-out", "targets.rust.enabled=false"],
        ))
        .unwrap();
        assert_eq!(loaded.config.targets["rust"].out.as_deref(), Some("set-out"));
        assert!(!loaded.config.targets["rust"].enabled);
    }

    #[test]
    fn missing_variable_without_default_fails() {
        let error = interpolate_str("${NOPE}", &|_| None).unwrap_err();
        assert!(error.to_string().contains("NOPE"));
        assert_eq!(interpolate_str("a$${b}", &|_| None).unwrap(), "a${b}");
    }

    #[test]
    fn scalars_keep_their_types() {
        assert_eq!(parse_scalar("true"), json!(true));
        assert_eq!(parse_scalar("12"), json!(12));
        assert_eq!(parse_scalar("[a, b]"), json!(["a", "b"]));
        assert_eq!(parse_scalar("hello world"), json!("hello world"));
        assert_eq!(split_path(r#"resources."payment-links".doc"#), vec!["resources", "payment-links", "doc"]);
    }

    #[test]
    fn no_file_gives_defaults() {
        let dir = temp_dir("empty");
        let loaded = load_config(&options(&dir, &[], &["spec=x.json"])).unwrap();
        assert_eq!(loaded.config.spec.as_deref(), Some("x.json"));
        assert!(loaded.file.is_none());
    }
}
