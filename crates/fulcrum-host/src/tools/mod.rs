//! Built-in tool registry and shared execution types.

mod edit;
mod glob;
mod grep;
mod patch;
mod read;
pub(crate) mod shell;
mod write;

pub use shell::destructive::{DestructiveMatch, detect_destructive};
pub use shell::git_bash::{
    BashDiscoveryError, BashEnvironment, discover_git_bash, validate_git_bash,
};

use crate::config::{Config, RuntimeConfig, ToolsConfig};
use crate::model::ToolDefinition;
use serde::de::DeserializeOwned;
use serde_json::Value;
use std::fmt;
use std::future::Future;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::sync::Arc;
use thiserror::Error;
use tokio_util::sync::CancellationToken;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToolStatus {
    Success,
    Error,
    Cancelled,
    TimedOut,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToolResult {
    pub status: ToolStatus,
    pub content: String,
}

impl ToolResult {
    pub fn success(content: impl Into<String>) -> Self {
        Self {
            status: ToolStatus::Success,
            content: content.into(),
        }
    }

    pub fn error(message: impl Into<String>) -> Self {
        Self {
            status: ToolStatus::Error,
            content: message.into(),
        }
    }

    pub fn cancelled() -> Self {
        Self {
            status: ToolStatus::Cancelled,
            content: "tool execution cancelled".to_owned(),
        }
    }
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ToolError {
    #[error("invalid arguments for tool \"{tool}\": {message}")]
    InvalidArguments { tool: &'static str, message: String },

    #[error("{0}")]
    Failed(String),

    #[error("tool execution cancelled")]
    Cancelled,
}

impl ToolError {
    pub(crate) fn failed(message: impl Into<String>) -> Self {
        Self::Failed(message.into())
    }
}

pub(crate) fn parse_args<T: DeserializeOwned>(
    tool: &'static str,
    arguments: Value,
) -> Result<T, ToolError> {
    serde_json::from_value(arguments).map_err(|error| ToolError::InvalidArguments {
        tool,
        message: error.to_string(),
    })
}

pub(crate) fn invalid_arguments(tool: &'static str, message: impl Into<String>) -> ToolError {
    ToolError::InvalidArguments {
        tool,
        message: message.into(),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApprovalOutcome {
    Confirmed,
    Denied,
}

/// A request for the user to confirm an obviously destructive shell command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalPrompt {
    pub rule: &'static str,
    pub command: String,
    pub reason: String,
}

/// Asynchronous approval hook used by the shell runtime. I4 wires this to the Host's
/// `ApprovalRequested` / `ResolveApproval` flow; tests inject a fixed handler.
pub trait ApprovalHandler: Send + Sync {
    fn request_approval<'a>(
        &'a self,
        prompt: ApprovalPrompt,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>>;
}

/// Non-blocking sink for incremental tool output. Implementations must not block the tool runtime.
pub trait OutputHandler: Send + Sync {
    fn output_chunk(&self, chunk: &str);
}

/// Shared, owned execution context passed to tool implementations.
#[derive(Clone)]
pub struct ToolContext {
    project_root: PathBuf,
    tools: ToolsConfig,
    max_model_output_bytes: usize,
    runtime: Option<RuntimeConfig>,
    cancel: CancellationToken,
    approval_handler: Option<Arc<dyn ApprovalHandler>>,
    output_handler: Option<Arc<dyn OutputHandler>>,
}

impl fmt::Debug for ToolContext {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ToolContext")
            .field("project_root", &self.project_root)
            .field("tools", &self.tools)
            .field("max_model_output_bytes", &self.max_model_output_bytes)
            .field("has_runtime", &self.runtime.is_some())
            .field("has_approval_handler", &self.approval_handler.is_some())
            .field("has_output_handler", &self.output_handler.is_some())
            .finish_non_exhaustive()
    }
}

impl ToolContext {
    pub fn new(
        project_root: impl Into<PathBuf>,
        tools: ToolsConfig,
        max_model_output_bytes: usize,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            tools,
            max_model_output_bytes,
            runtime: None,
            cancel,
            approval_handler: None,
            output_handler: None,
        }
    }

    pub fn from_config(
        project_root: impl Into<PathBuf>,
        config: &Config,
        cancel: CancellationToken,
    ) -> Self {
        Self {
            project_root: project_root.into(),
            tools: config.tools.clone(),
            max_model_output_bytes: config.runtime.max_model_output_bytes,
            runtime: Some(config.runtime.clone()),
            cancel,
            approval_handler: None,
            output_handler: None,
        }
    }

    /// Attaches runtime configuration (required by `shell`) and updates the model output limit.
    pub fn with_runtime(mut self, runtime: RuntimeConfig) -> Self {
        self.max_model_output_bytes = runtime.max_model_output_bytes;
        self.runtime = Some(runtime);
        self
    }

    pub fn with_approval_handler(mut self, handler: Arc<dyn ApprovalHandler>) -> Self {
        self.approval_handler = Some(handler);
        self
    }

    pub fn with_output_handler(mut self, handler: Arc<dyn OutputHandler>) -> Self {
        self.output_handler = Some(handler);
        self
    }

    pub(crate) fn runtime(&self) -> Option<&RuntimeConfig> {
        self.runtime.as_ref()
    }

    pub(crate) fn approval_handler(&self) -> Option<&Arc<dyn ApprovalHandler>> {
        self.approval_handler.as_ref()
    }

    pub(crate) fn output_handler(&self) -> Option<&Arc<dyn OutputHandler>> {
        self.output_handler.as_ref()
    }

    pub fn project_root(&self) -> &Path {
        &self.project_root
    }

    pub fn tools(&self) -> &ToolsConfig {
        &self.tools
    }

    pub fn max_model_output_bytes(&self) -> usize {
        self.max_model_output_bytes
    }

    pub fn cancellation_token(&self) -> &CancellationToken {
        &self.cancel
    }

    pub fn is_cancelled(&self) -> bool {
        self.cancel.is_cancelled()
    }

    pub fn check_cancelled(&self) -> Result<(), ToolError> {
        if self.cancel.is_cancelled() {
            Err(ToolError::Cancelled)
        } else {
            Ok(())
        }
    }

    /// Resolves a model-supplied path against the project root. Absolute paths and `..` escapes are
    /// intentionally allowed by the v1 product contract.
    pub fn resolve_path(&self, raw: &str) -> PathBuf {
        let path = Path::new(raw);
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.project_root.join(path)
        }
    }
}

#[derive(Debug, Clone, Copy)]
enum ToolHandler {
    Read,
    Glob,
    Grep,
    Edit,
    Write,
    Patch,
    Shell,
}

#[derive(Debug, Clone, Copy)]
struct ToolRegistration {
    name: &'static str,
    description: &'static str,
    schema: fn() -> Value,
    handler: ToolHandler,
}

/// Registry of built-in tools. I2 registers `read`, `edit`, and `write`; later iterations add the
/// remaining v1 tools here with their model-facing schemas.
#[derive(Debug, Clone)]
pub struct ToolRegistry {
    tools: Vec<ToolRegistration>,
}

impl Default for ToolRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl ToolRegistry {
    pub fn new() -> Self {
        Self {
            tools: vec![
                ToolRegistration {
                    name: read::NAME,
                    description: read::DESCRIPTION,
                    schema: read::schema,
                    handler: ToolHandler::Read,
                },
                ToolRegistration {
                    name: glob::NAME,
                    description: glob::DESCRIPTION,
                    schema: glob::schema,
                    handler: ToolHandler::Glob,
                },
                ToolRegistration {
                    name: grep::NAME,
                    description: grep::DESCRIPTION,
                    schema: grep::schema,
                    handler: ToolHandler::Grep,
                },
                ToolRegistration {
                    name: edit::NAME,
                    description: edit::DESCRIPTION,
                    schema: edit::schema,
                    handler: ToolHandler::Edit,
                },
                ToolRegistration {
                    name: write::NAME,
                    description: write::DESCRIPTION,
                    schema: write::schema,
                    handler: ToolHandler::Write,
                },
                ToolRegistration {
                    name: patch::NAME,
                    description: patch::DESCRIPTION,
                    schema: patch::schema,
                    handler: ToolHandler::Patch,
                },
                ToolRegistration {
                    name: shell::NAME,
                    description: shell::DESCRIPTION,
                    schema: shell::schema,
                    handler: ToolHandler::Shell,
                },
            ],
        }
    }

    pub fn definitions(&self) -> Vec<ToolDefinition> {
        self.tools
            .iter()
            .map(|tool| ToolDefinition::function(tool.name, tool.description, (tool.schema)()))
            .collect()
    }

    /// Executes a named tool with already-parsed JSON arguments.
    ///
    /// Argument validation, tool errors, unknown tool names, cancellations, and output-size
    /// truncation all become a [`ToolResult`] so the caller can return a tool message and keep the
    /// turn alive.
    pub async fn execute(&self, name: &str, arguments: Value, ctx: &ToolContext) -> ToolResult {
        let Some(tool) = self.tools.iter().find(|tool| tool.name == name) else {
            return ToolResult::error(format!("unknown tool: {name}"));
        };
        if ctx.is_cancelled() {
            return ToolResult::cancelled();
        }

        let handler = tool.handler;
        let max_output_bytes = ctx.max_model_output_bytes;

        if matches!(handler, ToolHandler::Shell) {
            return match shell::execute(arguments, ctx).await {
                Ok(outcome) => ToolResult {
                    status: outcome.status,
                    content: outcome.content,
                },
                Err(ToolError::Cancelled) => ToolResult::cancelled(),
                Err(error) => {
                    ToolResult::error(truncate_model_output(&error.to_string(), max_output_bytes))
                }
            };
        }

        let owned_ctx = ctx.clone();
        let joined =
            tokio::task::spawn_blocking(move || execute_sync(handler, arguments, &owned_ctx)).await;

        match joined {
            Ok(Ok(content)) => {
                ToolResult::success(truncate_model_output(&content, max_output_bytes))
            }
            Ok(Err(ToolError::Cancelled)) => ToolResult::cancelled(),
            Ok(Err(error)) => {
                ToolResult::error(truncate_model_output(&error.to_string(), max_output_bytes))
            }
            Err(error) => ToolResult::error(format!("tool execution failed: {error}")),
        }
    }
}

fn execute_sync(
    handler: ToolHandler,
    arguments: Value,
    ctx: &ToolContext,
) -> Result<String, ToolError> {
    ctx.check_cancelled()?;
    let output = match handler {
        ToolHandler::Read => read::execute(arguments, ctx)?,
        ToolHandler::Glob => glob::execute(arguments, ctx)?,
        ToolHandler::Grep => grep::execute(arguments, ctx)?,
        ToolHandler::Edit => edit::execute(arguments, ctx)?,
        ToolHandler::Write => write::execute(arguments, ctx)?,
        ToolHandler::Patch => patch::execute(arguments, ctx)?,
        ToolHandler::Shell => {
            return Err(ToolError::failed(
                "shell must run through the async handler",
            ));
        }
    };
    ctx.check_cancelled()?;
    Ok(output)
}

/// Truncates a model-facing tool result to at most `max_bytes`, keeping a head (75%) and tail (25%)
/// with a byte-count omission marker between them.
pub fn truncate_model_output(content: &str, max_bytes: usize) -> String {
    if content.len() <= max_bytes {
        return content.to_owned();
    }
    if max_bytes == 0 {
        return String::new();
    }

    // Reserve enough room for the worst-case marker:
    // "\n... [18446744073709551615 bytes omitted] ...\n" is under 64 bytes.
    const MARKER_RESERVE: usize = 64;
    if max_bytes <= MARKER_RESERVE + 8 {
        let end = floor_char_boundary(content, max_bytes);
        return content[..end].to_owned();
    }

    let budget = max_bytes - MARKER_RESERVE;
    let head_budget = budget * 3 / 4;
    let tail_budget = budget - head_budget;
    let head_end = floor_char_boundary(content, head_budget);
    let tail_start = ceil_char_boundary(content, content.len() - tail_budget);
    if tail_start <= head_end {
        let end = floor_char_boundary(content, max_bytes);
        return content[..end].to_owned();
    }

    let omitted = tail_start - head_end;
    let marker = format!("\n... [{omitted} bytes omitted] ...\n");
    let approximate = head_end + marker.len() + (content.len() - tail_start);
    if approximate > max_bytes {
        let end = floor_char_boundary(content, max_bytes);
        return content[..end].to_owned();
    }

    let mut truncated = String::with_capacity(approximate);
    truncated.push_str(&content[..head_end]);
    truncated.push_str(&marker);
    truncated.push_str(&content[tail_start..]);
    truncated
}

pub(crate) fn floor_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index > 0 && !text.is_char_boundary(index) {
        index -= 1;
    }
    index
}

pub(crate) fn ceil_char_boundary(text: &str, mut index: usize) -> usize {
    index = index.min(text.len());
    while index < text.len() && !text.is_char_boundary(index) {
        index += 1;
    }
    index
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn short_output_is_unchanged() {
        assert_eq!(truncate_model_output("hello", 10), "hello");
        assert_eq!(truncate_model_output("hello", 5), "hello");
    }

    #[test]
    fn long_output_keeps_head_and_tail_within_limit() {
        let head = "H".repeat(300);
        let middle = "M".repeat(5_000);
        let tail = "T".repeat(300);
        let content = format!("{head}{middle}{tail}");
        let truncated = truncate_model_output(&content, 1_000);
        assert!(truncated.len() <= 1_000, "len={}", truncated.len());
        assert!(truncated.starts_with("HHHH"), "head missing");
        assert!(truncated.ends_with("TTTT"), "tail missing");
        let marker = truncated
            .lines()
            .find(|line| line.contains("bytes omitted"))
            .expect("omission marker should be present");
        assert!(marker.starts_with("... [") && marker.ends_with("bytes omitted] ..."));
        let omitted: usize = marker
            .trim_start_matches("... [")
            .split_whitespace()
            .next()
            .expect("omitted byte count")
            .parse()
            .expect("integer omitted byte count");
        assert!(omitted > 0 && omitted < 5_000, "omitted={omitted}");
    }

    #[test]
    fn truncation_respects_utf8_boundaries() {
        let content = "你".repeat(2_000);
        for limit in [130, 131, 132, 133, 999, 1_000] {
            let truncated = truncate_model_output(&content, limit);
            assert!(
                truncated.len() <= limit,
                "limit={limit} len={}",
                truncated.len()
            );
            assert!(std::str::from_utf8(truncated.as_bytes()).is_ok());
        }
    }

    #[test]
    fn tiny_limits_never_panic_or_exceed_limit() {
        let content = "abcdefghij";
        for limit in 0..=80 {
            let truncated = truncate_model_output(content, limit);
            assert!(truncated.len() <= limit, "limit={limit}");
        }
        assert_eq!(truncate_model_output(content, 0), "");
        assert_eq!(truncate_model_output(content, 4), "abcd");
    }

    #[test]
    fn marker_is_ascii_and_bounded() {
        let content = format!("{}{}", "a".repeat(1_000), "z".repeat(1_000));
        let truncated = truncate_model_output(&content, 200);
        assert!(truncated.len() <= 200);
        assert!(truncated.contains("bytes omitted"));
    }
}
