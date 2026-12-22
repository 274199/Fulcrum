//! Git-aware recursive path search.
use super::{ToolContext, ToolError, invalid_arguments, parse_args};
use ignore::WalkBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

pub(crate) const NAME: &str = "glob";
pub(crate) const DESCRIPTION: &str =
    "Find files matching a glob pattern, respecting ignore files and including hidden files.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    limit: Option<usize>,
    #[serde(default)]
    hidden: Option<bool>,
}

pub(crate) fn schema() -> Value {
    json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"limit":{"type":"integer","minimum":1},"hidden":{"type":"boolean"}},"required":["pattern"],"additionalProperties":false})
}

pub(crate) fn execute(value: Value, ctx: &ToolContext) -> Result<String, ToolError> {
    let args: Args = parse_args(NAME, value)?;
    if args.pattern.is_empty() {
        return Err(invalid_arguments(NAME, "pattern must not be empty"));
    }
    let root = args
        .path
        .as_deref()
        .map(|p| ctx.resolve_path(p))
        .unwrap_or_else(|| ctx.resolve_path("."));
    if !root.is_dir() {
        return Err(ToolError::failed(format!(
            "search path is not a directory: {}",
            root.display()
        )));
    }
    let limit = args
        .limit
        .unwrap_or(ctx.tools.search_limit)
        .min(ctx.tools.search_limit)
        .max(1);
    let timeout = Duration::from_secs(ctx.tools.search_timeout_seconds.max(1));
    let start = Instant::now();
    let matcher = globset::Glob::new(&args.pattern)
        .map_err(|e| invalid_arguments(NAME, format!("invalid pattern: {e}")))?
        .compile_matcher();
    let mut found = Vec::new();
    let mut timed_out = false;
    let mut builder = WalkBuilder::new(&root);
    builder
        .hidden(!args.hidden.unwrap_or(false))
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .follow_links(false);
    for entry in builder.build() {
        ctx.check_cancelled()?;
        if start.elapsed() >= timeout {
            timed_out = true;
            break;
        }
        let entry = match entry {
            Ok(v) => v,
            Err(_) => continue,
        };
        if entry.file_type().is_some_and(|kind| kind.is_file())
            && matcher.is_match(entry.path().strip_prefix(&root).unwrap_or(entry.path()))
        {
            found.push(entry.path().to_string_lossy().into_owned());
            if found.len() >= limit {
                break;
            }
        }
    }
    found.sort();
    let mut output = if found.is_empty() {
        "No files found".to_owned()
    } else {
        found.join("\n")
    };
    if timed_out {
        output.push_str("\n[search timed out; results are partial]");
    } else if found.len() == limit {
        output.push_str("\n[results limited]");
    }
    Ok(output)
}
