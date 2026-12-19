//! Configuration loading, precedence, validation, and secret handling.

use crate::redact::{SecretString, redact_all};
use serde::Deserialize;
use std::fs;
use std::path::{Path, PathBuf};
use thiserror::Error;

const PROJECT_CONFIG_FILE: &str = "fulcrum.toml";
const USER_CONFIG_FILE: &str = "config.toml";

const DEFAULT_MAX_ITERATIONS: u32 = 30;
const DEFAULT_TIMEOUT_SECONDS: u64 = 120;
const DEFAULT_MAX_TIMEOUT_SECONDS: u64 = 600;
const DEFAULT_MAX_CAPTURE_BYTES: usize = 1_048_576;
const DEFAULT_MAX_MODEL_OUTPUT_BYTES: usize = 65_536;
const DEFAULT_SEARCH_LIMIT: usize = 100;
const DEFAULT_SEARCH_TIMEOUT_SECONDS: u64 = 30;
const DEFAULT_READ_MAX_LINES: usize = 2_000;
const DEFAULT_READ_MAX_BYTES: usize = 51_200;
const DEFAULT_READ_MAX_LINE_CHARS: usize = 2_000;

#[derive(Debug, Clone, PartialEq)]
pub struct Config {
    pub model: ModelConfig,
    pub agent: AgentConfig,
    pub runtime: RuntimeConfig,
    pub tools: ToolsConfig,
    /// Raw `[ui]` table; validated by the TUI when it consumes it.
    pub ui: toml::Table,
    /// Raw `[keybinds]` table; validated by the TUI when it consumes it.
    pub keybinds: toml::Table,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelConfig {
    pub base_url: String,
    pub api_key: SecretString,
    pub model: String,
    pub context_window: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AgentConfig {
    pub max_iterations: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RuntimeConfig {
    pub bash_path: String,
    pub default_timeout_seconds: u64,
    pub max_timeout_seconds: u64,
    pub max_capture_bytes: usize,
    pub max_model_output_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolsConfig {
    pub search_limit: usize,
    pub search_timeout_seconds: u64,
    pub read_max_lines: usize,
    pub read_max_bytes: usize,
    pub read_max_line_chars: usize,
}

/// Inputs needed to locate and load configuration.
///
/// This type intentionally does not implement `Debug`, because `env_api_key` may contain a secret.
#[derive(Clone)]
pub struct LoadOptions {
    /// Working directory of the invocation; relative `cwd` and `config` are resolved against it.
    pub invocation_dir: PathBuf,
    /// Raw `--cwd` value, relative or absolute. Defaults to `invocation_dir`.
    pub cwd: Option<PathBuf>,
    /// Raw `--config` value, relative to `invocation_dir` or absolute.
    pub config: Option<PathBuf>,
    /// Value of `FULCRUM_API_KEY` if the variable is present (even when empty).
    pub env_api_key: Option<String>,
    /// Override for the user config directory. Production uses the platform config directory.
    pub user_config_dir: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConfigSource {
    Explicit(PathBuf),
    Project(PathBuf),
    User(PathBuf),
}

impl ConfigSource {
    pub fn path(&self) -> &Path {
        match self {
            Self::Explicit(path) | Self::Project(path) | Self::User(path) => path,
        }
    }

    pub fn kind(&self) -> &'static str {
        match self {
            Self::Explicit(_) => "explicit",
            Self::Project(_) => "project",
            Self::User(_) => "user",
        }
    }
}

#[derive(Debug, Clone)]
pub struct LoadedConfig {
    pub config: Config,
    pub source: ConfigSource,
    pub project_root: PathBuf,
}

#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("project root does not exist: {path:?}")]
    ProjectRootNotFound { path: PathBuf },

    #[error("project root is not a directory: {path:?}")]
    ProjectRootNotDirectory { path: PathBuf },

    #[error("failed to access project root {path:?}: {message}")]
    ProjectRootAccess { path: PathBuf, message: String },

    #[error("config file not found: {path:?}")]
    ConfigFileNotFound { path: PathBuf },

    #[error("config path is not a file: {path:?}")]
    ConfigPathNotFile { path: PathBuf },

    #[error("failed to inspect config path {path:?}: {message}")]
    ConfigAccess { path: PathBuf, message: String },

    #[error("no configuration file found; checked {project_path}{user_hint}")]
    ConfigNotFound {
        project_path: String,
        user_hint: String,
    },

    #[error("failed to read config file {path:?}: {message}")]
    ReadConfig { path: PathBuf, message: String },

    #[error("invalid configuration in {path:?}: {message}")]
    Invalid { path: PathBuf, message: String },
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawConfig {
    #[serde(default)]
    model: Option<RawModel>,
    #[serde(default)]
    agent: Option<RawAgent>,
    #[serde(default)]
    runtime: Option<RawRuntime>,
    #[serde(default)]
    tools: Option<RawTools>,
    #[serde(default)]
    ui: Option<toml::Table>,
    #[serde(default)]
    keybinds: Option<toml::Table>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawModel {
    base_url: Option<String>,
    /// Kept untyped so wrong-typed values never echo a possible secret in a serde error.
    api_key: Option<toml::Value>,
    model: Option<String>,
    context_window: Option<u64>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawAgent {
    max_iterations: Option<u32>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawRuntime {
    bash_path: Option<String>,
    default_timeout_seconds: Option<u64>,
    max_timeout_seconds: Option<u64>,
    max_capture_bytes: Option<usize>,
    max_model_output_bytes: Option<usize>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawTools {
    search_limit: Option<usize>,
    search_timeout_seconds: Option<u64>,
    read_max_lines: Option<usize>,
    read_max_bytes: Option<usize>,
    read_max_line_chars: Option<usize>,
}

impl Config {
    /// Locates, parses, and validates configuration according to the documented precedence:
    /// explicit `--config` > `<project root>/fulcrum.toml` > user config directory.
    ///
    /// Only one file is used; files are never merged. A present but invalid higher-precedence
    /// file is an error and does not fall back to a lower-precedence file.
    pub fn load(options: &LoadOptions) -> Result<LoadedConfig, ConfigError> {
        let project_root = resolve_project_root(options.cwd.as_deref(), &options.invocation_dir)?;
        let (file_path, source) = select_config_file(options, &project_root)?;
        let contents = fs::read_to_string(&file_path).map_err(|error| ConfigError::ReadConfig {
            path: file_path.clone(),
            message: error.to_string(),
        })?;
        let config = parse_config(&file_path, &contents, options.env_api_key.as_deref())?;

        Ok(LoadedConfig {
            config,
            source,
            project_root,
        })
    }
}

fn resolve_project_root(cwd: Option<&Path>, invocation_dir: &Path) -> Result<PathBuf, ConfigError> {
    let candidate = match cwd {
        Some(path) if path.is_absolute() => path.to_path_buf(),
        Some(path) => invocation_dir.join(path),
        None => invocation_dir.to_path_buf(),
    };

    let metadata = match fs::metadata(&candidate) {
        Ok(metadata) => metadata,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            return Err(ConfigError::ProjectRootNotFound { path: candidate });
        }
        Err(error) => {
            return Err(ConfigError::ProjectRootAccess {
                path: candidate,
                message: error.to_string(),
            });
        }
    };
    if !metadata.is_dir() {
        return Err(ConfigError::ProjectRootNotDirectory { path: candidate });
    }

    fs::canonicalize(&candidate).map_err(|error| ConfigError::ProjectRootAccess {
        path: candidate,
        message: error.to_string(),
    })
}

fn select_config_file(
    options: &LoadOptions,
    project_root: &Path,
) -> Result<(PathBuf, ConfigSource), ConfigError> {
    if let Some(explicit) = &options.config {
        let path = if explicit.is_absolute() {
            explicit.clone()
        } else {
            options.invocation_dir.join(explicit)
        };
        ensure_config_file(&path)?;
        return Ok((path.clone(), ConfigSource::Explicit(path)));
    }

    let project_path = project_root.join(PROJECT_CONFIG_FILE);
    if probe_config_file(&project_path)? {
        return Ok((project_path.clone(), ConfigSource::Project(project_path)));
    }

    let user_dir = options
        .user_config_dir
        .clone()
        .or_else(default_user_config_dir);
    let user_path = user_dir.map(|dir| dir.join(USER_CONFIG_FILE));
    if let Some(path) = &user_path {
        if probe_config_file(path)? {
            return Ok((path.clone(), ConfigSource::User(path.clone())));
        }
    }

    let user_hint = match &user_path {
        Some(path) => format!(" and {}", path.display()),
        None => String::new(),
    };
    Err(ConfigError::ConfigNotFound {
        project_path: project_path.display().to_string(),
        user_hint,
    })
}

fn ensure_config_file(path: &Path) -> Result<(), ConfigError> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(()),
        Ok(_) => Err(ConfigError::ConfigPathNotFile {
            path: path.to_path_buf(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
            Err(ConfigError::ConfigFileNotFound {
                path: path.to_path_buf(),
            })
        }
        Err(error) => Err(ConfigError::ConfigAccess {
            path: path.to_path_buf(),
            message: error.to_string(),
        }),
    }
}

/// Returns `true` when the path is an existing regular file, `false` when it is absent.
fn probe_config_file(path: &Path) -> Result<bool, ConfigError> {
    match fs::metadata(path) {
        Ok(metadata) if metadata.is_file() => Ok(true),
        Ok(_) => Err(ConfigError::ConfigPathNotFile {
            path: path.to_path_buf(),
        }),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(error) => Err(ConfigError::ConfigAccess {
            path: path.to_path_buf(),
            message: error.to_string(),
        }),
    }
}

fn default_user_config_dir() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "fulcrum").map(|dirs| dirs.config_dir().to_path_buf())
}

fn parse_config(
    file_path: &Path,
    contents: &str,
    env_api_key: Option<&str>,
) -> Result<Config, ConfigError> {
    let value = contents
        .parse::<toml::Value>()
        .map_err(|error| toml_parse_error(file_path, contents, &error))?;
    let secret_candidates = collect_secret_candidates(&value);
    let secret_refs: Vec<&str> = secret_candidates.iter().map(String::as_str).collect();

    let raw: RawConfig =
        value
            .try_into()
            .map_err(|error: toml::de::Error| ConfigError::Invalid {
                path: file_path.to_path_buf(),
                message: format!(
                    "invalid structure: {}",
                    redact_all(error.message(), &secret_refs)
                ),
            })?;

    build_config(file_path, raw, env_api_key)
}

fn collect_secret_candidates(value: &toml::Value) -> Vec<String> {
    let Some(api_key) = value.get("model").and_then(|model| model.get("api_key")) else {
        return Vec::new();
    };
    match api_key {
        toml::Value::String(secret) if !secret.is_empty() => vec![secret.clone()],
        _ => Vec::new(),
    }
}

fn toml_parse_error(file_path: &Path, contents: &str, error: &toml::de::Error) -> ConfigError {
    let location = error
        .span()
        .map(|span| line_column(contents, span.start))
        .map(|(line, column)| format!(" at line {line}, column {column}"))
        .unwrap_or_default();
    ConfigError::Invalid {
        path: file_path.to_path_buf(),
        message: format!("invalid TOML{location}: {}", error.message()),
    }
}

fn line_column(contents: &str, offset: usize) -> (usize, usize) {
    let mut end = offset.min(contents.len());
    while end > 0 && !contents.is_char_boundary(end) {
        end -= 1;
    }
    let before = &contents[..end];
    let line = before.bytes().filter(|byte| *byte == b'\n').count() + 1;
    let column = before
        .rsplit('\n')
        .next()
        .map_or(0, |line| line.chars().count())
        + 1;
    (line, column)
}

fn invalid_field(file_path: &Path, field: &str, reason: impl Into<String>) -> ConfigError {
    ConfigError::Invalid {
        path: file_path.to_path_buf(),
        message: format!("{field}: {}", reason.into()),
    }
}

fn required_string(
    file_path: &Path,
    field: &str,
    value: Option<String>,
) -> Result<String, ConfigError> {
    let value = value.ok_or_else(|| invalid_field(file_path, field, "missing required field"))?;
    if value.trim().is_empty() {
        return Err(invalid_field(file_path, field, "must not be empty"));
    }
    Ok(value)
}

fn validate_base_url(file_path: &Path, value: &str) -> Result<(), ConfigError> {
    let field = "model.base_url";
    if value.trim() != value {
        return Err(invalid_field(
            file_path,
            field,
            "must not have leading or trailing whitespace",
        ));
    }
    if value.chars().any(char::is_whitespace) {
        return Err(invalid_field(
            file_path,
            field,
            "must not contain whitespace",
        ));
    }
    let rest = value
        .strip_prefix("http://")
        .or_else(|| value.strip_prefix("https://"));
    match rest {
        Some(rest) if !rest.is_empty() && !rest.starts_with('/') => Ok(()),
        _ => Err(invalid_field(
            file_path,
            field,
            "must be an http:// or https:// URL",
        )),
    }
}

fn build_config(
    file_path: &Path,
    raw: RawConfig,
    env_api_key: Option<&str>,
) -> Result<Config, ConfigError> {
    let raw_model = raw
        .model
        .ok_or_else(|| invalid_field(file_path, "model", "missing required [model] section"))?;

    let base_url = required_string(file_path, "model.base_url", raw_model.base_url)?;
    validate_base_url(file_path, &base_url)?;

    let model_name = required_string(file_path, "model.model", raw_model.model)?;

    let context_window = raw_model.context_window.ok_or_else(|| {
        invalid_field(file_path, "model.context_window", "missing required field")
    })?;
    if context_window == 0 {
        return Err(invalid_field(
            file_path,
            "model.context_window",
            "must be greater than 0",
        ));
    }

    let file_api_key = match raw_model.api_key {
        None => None,
        Some(toml::Value::String(value)) => Some(value),
        Some(_) => {
            return Err(invalid_field(
                file_path,
                "model.api_key",
                "must be a string",
            ));
        }
    };

    let api_key = match env_api_key {
        Some(value) if !value.trim().is_empty() => SecretString::new(value),
        Some(_) => {
            return Err(invalid_field(
                file_path,
                "model.api_key",
                "FULCRUM_API_KEY is set but empty",
            ));
        }
        None => match file_api_key {
            Some(value) if !value.trim().is_empty() => SecretString::new(value),
            _ => {
                return Err(invalid_field(
                    file_path,
                    "model.api_key",
                    "missing; set FULCRUM_API_KEY or model.api_key in the config file",
                ));
            }
        },
    };

    let raw_agent = raw.agent;
    let max_iterations = raw_agent
        .as_ref()
        .and_then(|agent| agent.max_iterations)
        .unwrap_or(DEFAULT_MAX_ITERATIONS);
    if max_iterations == 0 {
        return Err(invalid_field(
            file_path,
            "agent.max_iterations",
            "must be greater than 0",
        ));
    }

    let raw_runtime = raw.runtime;
    let runtime = build_runtime(file_path, raw_runtime.as_ref())?;
    let raw_tools = raw.tools;
    let tools = build_tools(file_path, raw_tools.as_ref())?;

    Ok(Config {
        model: ModelConfig {
            base_url,
            api_key,
            model: model_name,
            context_window,
        },
        agent: AgentConfig { max_iterations },
        runtime,
        tools,
        ui: raw.ui.unwrap_or_default(),
        keybinds: raw.keybinds.unwrap_or_default(),
    })
}

fn build_runtime(file_path: &Path, raw: Option<&RawRuntime>) -> Result<RuntimeConfig, ConfigError> {
    let bash_path = raw
        .and_then(|runtime| runtime.bash_path.clone())
        .unwrap_or_default();
    let default_timeout_seconds = raw
        .and_then(|runtime| runtime.default_timeout_seconds)
        .unwrap_or(DEFAULT_TIMEOUT_SECONDS);
    let max_timeout_seconds = raw
        .and_then(|runtime| runtime.max_timeout_seconds)
        .unwrap_or(DEFAULT_MAX_TIMEOUT_SECONDS);
    let max_capture_bytes = raw
        .and_then(|runtime| runtime.max_capture_bytes)
        .unwrap_or(DEFAULT_MAX_CAPTURE_BYTES);
    let max_model_output_bytes = raw
        .and_then(|runtime| runtime.max_model_output_bytes)
        .unwrap_or(DEFAULT_MAX_MODEL_OUTPUT_BYTES);

    if default_timeout_seconds == 0 {
        return Err(invalid_field(
            file_path,
            "runtime.default_timeout_seconds",
            "must be greater than 0",
        ));
    }
    if max_timeout_seconds == 0 {
        return Err(invalid_field(
            file_path,
            "runtime.max_timeout_seconds",
            "must be greater than 0",
        ));
    }
    if default_timeout_seconds > max_timeout_seconds {
        return Err(invalid_field(
            file_path,
            "runtime.default_timeout_seconds",
            "must not exceed runtime.max_timeout_seconds",
        ));
    }
    if max_capture_bytes == 0 {
        return Err(invalid_field(
            file_path,
            "runtime.max_capture_bytes",
            "must be greater than 0",
        ));
    }
    if max_model_output_bytes == 0 {
        return Err(invalid_field(
            file_path,
            "runtime.max_model_output_bytes",
            "must be greater than 0",
        ));
    }
    if max_model_output_bytes > max_capture_bytes {
        return Err(invalid_field(
            file_path,
            "runtime.max_model_output_bytes",
            "must not exceed runtime.max_capture_bytes",
        ));
    }

    Ok(RuntimeConfig {
        bash_path,
        default_timeout_seconds,
        max_timeout_seconds,
        max_capture_bytes,
        max_model_output_bytes,
    })
}

fn build_tools(file_path: &Path, raw: Option<&RawTools>) -> Result<ToolsConfig, ConfigError> {
    let search_limit = raw
        .and_then(|tools| tools.search_limit)
        .unwrap_or(DEFAULT_SEARCH_LIMIT);
    let search_timeout_seconds = raw
        .and_then(|tools| tools.search_timeout_seconds)
        .unwrap_or(DEFAULT_SEARCH_TIMEOUT_SECONDS);
    let read_max_lines = raw
        .and_then(|tools| tools.read_max_lines)
        .unwrap_or(DEFAULT_READ_MAX_LINES);
    let read_max_bytes = raw
        .and_then(|tools| tools.read_max_bytes)
        .unwrap_or(DEFAULT_READ_MAX_BYTES);
    let read_max_line_chars = raw
        .and_then(|tools| tools.read_max_line_chars)
        .unwrap_or(DEFAULT_READ_MAX_LINE_CHARS);

    let checks = [
        ("tools.search_limit", search_limit),
        ("tools.read_max_lines", read_max_lines),
        ("tools.read_max_bytes", read_max_bytes),
        ("tools.read_max_line_chars", read_max_line_chars),
    ];
    for (field, value) in checks {
        if value == 0 {
            return Err(invalid_field(file_path, field, "must be greater than 0"));
        }
    }
    if search_timeout_seconds == 0 {
        return Err(invalid_field(
            file_path,
            "tools.search_timeout_seconds",
            "must be greater than 0",
        ));
    }

    Ok(ToolsConfig {
        search_limit,
        search_timeout_seconds,
        read_max_lines,
        read_max_bytes,
        read_max_line_chars,
    })
}
