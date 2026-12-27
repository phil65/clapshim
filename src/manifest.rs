use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub const SUPPORTED_SCHEMA_VERSION: u32 = 1;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("unsupported manifest schema version {found} (expected {expected})")]
    UnsupportedSchema { found: u32, expected: u32 },
    #[error("manifest not found at {0}")]
    ManifestNotFound(PathBuf),
    #[error("i/o error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("{0}")]
    Message(String),
}

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
    pub schema_version: u32,
    pub name: String,
    #[serde(default)]
    pub version: Option<String>,
    pub python: String,
    /// Options for `python` from the first line of the original script (`-sP`, `-u`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub python_options: Vec<String>,
    #[serde(default)]
    pub original_script: Option<String>,
    pub entrypoint: Entrypoint,
    #[serde(default)]
    pub watched_files: Vec<WatchedFile>,
    pub command: CommandSpec,
    /// Options `clapshim wrap` exported this manifest with (reused by `refresh`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wrap_options: Option<WrapRecord>,
}

/// The `wrap` options a manifest was exported with.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
pub struct WrapRecord {
    #[serde(default)]
    pub app: Option<String>,
    #[serde(default)]
    pub no_direct: bool,
    #[serde(default)]
    pub from_help: bool,
    /// The interpreter given with `--python`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub python: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Entrypoint {
    pub module: String,
    pub attr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct WatchedFile {
    pub path: String,
    pub mtime_ns: u128,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandSpec {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub usage: String,
    #[serde(default)]
    pub epilog: Option<String>,
    #[serde(default)]
    pub deprecated: bool,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub has_callback: bool,
    #[serde(default)]
    pub dispatch: DispatchSpec,
    #[serde(default)]
    pub params: Vec<ParamSpec>,
    #[serde(default)]
    pub subcommands: BTreeMap<String, CommandSpec>,
    /// Whether the command takes unknown options as arguments (Click's context setting).
    #[serde(default)]
    pub ignore_unknown_options: bool,
    /// Whether the command takes more arguments than it declares (Click's context setting).
    #[serde(default)]
    pub allow_extra_args: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(tag = "mode", rename_all = "lowercase")]
pub enum DispatchSpec {
    Passthrough {
        #[serde(default)]
        reason: Option<String>,
    },
    Direct {
        module: String,
        qualname: String,
        #[serde(default)]
        coercions: BTreeMap<String, String>,
    },
}

impl Default for DispatchSpec {
    fn default() -> Self {
        Self::Passthrough { reason: None }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Nargs {
    Int(i64),
    Str(String),
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ParamSpec {
    pub name: String,
    #[serde(default = "default_param_type_name")]
    pub param_type_name: String,
    #[serde(default)]
    pub opts: Vec<String>,
    #[serde(default)]
    pub secondary_opts: Vec<String>,
    #[serde(default)]
    pub help: Option<String>,
    #[serde(default)]
    pub help_heading: Option<String>,
    #[serde(default)]
    pub default: Option<Value>,
    #[serde(default)]
    pub envvar: Option<String>,
    #[serde(rename = "type", default)]
    pub value_type: Option<String>,
    #[serde(default)]
    pub required: bool,
    #[serde(default)]
    pub is_flag: bool,
    #[serde(default)]
    pub flag_value: bool,
    #[serde(default)]
    pub count: bool,
    #[serde(default)]
    pub multiple: bool,
    #[serde(default)]
    pub nargs: Option<Nargs>,
    #[serde(default)]
    pub hidden: bool,
    #[serde(default)]
    pub metavar: Option<String>,
    #[serde(default)]
    pub choices: Option<Vec<String>>,
    /// Whether `choices` match case-sensitively (Click's `Choice(case_sensitive=False)`).
    #[serde(default = "default_true")]
    pub case_sensitive: bool,
    /// The value a flag stores when given, any JSON value (`flag_value` is its bool form).
    #[serde(default)]
    pub flag_value_json: Option<Value>,
    /// Lower bound of a numeric value (Click `IntRange` / `FloatRange`, Typer `min`), as declared
    /// (`0` or `0.0`: Click's error message shows it).
    #[serde(default)]
    pub min: Option<serde_json::Number>,
    /// Upper bound of a numeric value.
    #[serde(default)]
    pub max: Option<serde_json::Number>,
    /// Whether `min` itself is excluded.
    #[serde(default)]
    pub min_open: bool,
    /// Whether `max` itself is excluded.
    #[serde(default)]
    pub max_open: bool,
    /// Whether out-of-range values are clamped to the bounds instead of rejected.
    #[serde(default)]
    pub clamp: bool,
    #[serde(default)]
    pub is_eager: bool,
    #[serde(default = "default_true")]
    pub expose_value: bool,
    /// Whether the option can also be given by position (Cyclopts).
    #[serde(default)]
    pub allow_positional: bool,
}

fn default_param_type_name() -> String {
    "option".to_string()
}

fn default_true() -> bool {
    true
}

impl Manifest {
    pub fn load(path: &Path) -> Result<Self> {
        if !path.is_file() {
            return Err(Error::ManifestNotFound(path.to_path_buf()));
        }
        let raw = std::fs::read_to_string(path)?;
        let mut manifest: Self = serde_json::from_str(&raw)?;
        if manifest.schema_version != SUPPORTED_SCHEMA_VERSION {
            return Err(Error::UnsupportedSchema {
                found: manifest.schema_version,
                expected: SUPPORTED_SCHEMA_VERSION,
            });
        }
        // `mcp.cli:app [cli]`: the extras an entry point needs aren't part of the name
        if let Some((attr, _)) = manifest.entrypoint.attr.split_once('[') {
            manifest.entrypoint.attr = attr.trim_end().to_string();
        }
        name_by_key(&mut manifest.command);
        crate::cleo::complete(&mut manifest.command);
        Ok(manifest)
    }

    /// The options this manifest was wrapped with. Manifests written before they were recorded
    /// count as `--no-direct` when a command says so in its passthrough reason.
    pub fn recorded_wrap_options(&self) -> WrapRecord {
        if let Some(record) = &self.wrap_options {
            return record.clone();
        }
        WrapRecord {
            no_direct: disabled_direct(&self.command),
            ..WrapRecord::default()
        }
    }

    /// Whether it was made from the `--help` output instead of the application itself.
    pub fn is_from_help(&self) -> bool {
        let DispatchSpec::Passthrough { reason } = &self.command.dispatch else {
            return false;
        };
        reason.as_deref() == Some("parsed from --help")
    }

    /// Returns `true` if any watched Python source file has changed since export.
    pub fn is_stale(&self) -> bool {
        for wf in &self.watched_files {
            let Ok(meta) = std::fs::metadata(&wf.path) else {
                return true;
            };
            let Ok(modified) = meta.modified() else {
                continue;
            };
            let Ok(dur) = modified.duration_since(UNIX_EPOCH) else {
                continue;
            };
            if dur.as_nanos() != wf.mtime_ns {
                return true;
            }
        }
        false
    }
}

/// Give each subcommand the name it is called by: its key (`group.add_command(list_items, "ls")`
/// is exported as `"ls": {"name": "list-items"}`).
fn name_by_key(spec: &mut CommandSpec) {
    for (key, sub) in &mut spec.subcommands {
        sub.name.clone_from(key);
        name_by_key(sub);
    }
}

/// Normalize a directory path to an absolute lexical path without `.` or `..` components,
/// so taking `.parent()` yields the true parent even for `.`, `..`, or `foo/..`.
fn normalize_dir(dir: &Path) -> PathBuf {
    use std::path::Component;
    let dir = if dir.as_os_str().is_empty() {
        Path::new(".")
    } else {
        dir
    };
    let abs = std::path::absolute(dir).unwrap_or_else(|_| dir.to_path_buf());
    let mut out = PathBuf::new();
    for component in abs.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// Resolve the `share/clapshim` directory for a `bin_dir`.
///
/// Layout: `<bin_dir>/../share/clapshim`
pub fn share_dir_for(bin_dir: &Path) -> PathBuf {
    let normalized = normalize_dir(bin_dir);
    normalized
        .parent()
        .unwrap_or(&normalized)
        .join("share")
        .join("clapshim")
}

/// Resolve the default manifest path for a wrapped command living in `bin_dir`.
///
/// Layout: `<bin_dir>/../share/clapshim/<cmd_name>.json`
pub fn manifest_path_for(bin_dir: &Path, cmd_name: &str) -> PathBuf {
    share_dir_for(bin_dir).join(format!("{cmd_name}.json"))
}

fn disabled_direct(spec: &CommandSpec) -> bool {
    matches!(&spec.dispatch, DispatchSpec::Passthrough { reason: Some(r) } if r.contains("--no-direct"))
        || spec.subcommands.values().any(disabled_direct)
}
