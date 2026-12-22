//! Bounded recursive text search.
use super::{ToolContext, ToolError, invalid_arguments, parse_args};
use ignore::WalkBuilder;
use regex::RegexBuilder;
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    fs,
    time::{Duration, Instant},
};

pub(crate) const NAME: &str = "grep";
pub(crate) const DESCRIPTION: &str =
    "Search UTF-8 text files recursively using a regular expression or literal text.";

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    pattern: String,
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    include: Option<String>,
    #[serde(default)]
    literal: Option<bool>,
    #[serde(default, rename = "caseSensitive")]
    case_sensitive: Option<bool>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(crate) fn schema() -> Value {
    json!({"type":"object","properties":{"pattern":{"type":"string"},"path":{"type":"string"},"include":{"type":"string","description":"Glob filter for file names"},"literal":{"type":"boolean"},"caseSensitive":{"type":"boolean"},"limit":{"type":"integer","minimum":1}},"required":["pattern"],"additionalProperties":false})
}

pub(crate) fn execute(value: Value, ctx: &ToolContext) -> Result<String, ToolError> {
    let args: Args = parse_args(NAME, value)?;
    if args.pattern.is_empty() {
        return Err(invalid_arguments(NAME, "pattern must not be empty"));
    }
    let source = if args.literal.unwrap_or(false) {
        regex::escape(&args.pattern)
    } else {
        args.pattern.clone()
    };
    let regex = RegexBuilder::new(&source)
        .case_insensitive(!args.case_sensitive.unwrap_or(true))
        .build()
        .map_err(|e| invalid_arguments(NAME, format!("invalid regular expression: {e}")))?;
    let include = match &args.include {
        Some(pattern) => Some(
            globset::Glob::new(pattern)
                .map_err(|e| invalid_arguments(NAME, format!("invalid include pattern: {e}")))?
                .compile_matcher(),
        ),
        None => None,
    };
    let root = args
        .path
        .as_deref()
        .map(|p| ctx.resolve_path(p))
        .unwrap_or_else(|| ctx.resolve_path("."));
    if !root.exists() {
        return Err(ToolError::failed(format!(
            "search path does not exist: {}",
            root.display()
        )));
    }
    let root_is_file = root.is_file();
    let limit = args
        .limit
        .unwrap_or(ctx.tools.search_limit)
        .min(ctx.tools.search_limit)
        .max(1);
    let timeout = Duration::from_secs(ctx.tools.search_timeout_seconds.max(1));
    let start = Instant::now();
    let mut output = Vec::new();
    let mut timed_out = false;
    let mut builder = WalkBuilder::new(&root);
    builder
        .hidden(false)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .parents(true)
        .follow_links(false);
    'walk: for entry in builder.build() {
        ctx.check_cancelled()?;
        if start.elapsed() >= timeout {
            timed_out = true;
            break;
        }
        let entry = match entry {
            Ok(v) if v.file_type().is_some_and(|t| t.is_file()) => v,
            _ => continue,
        };
        if let Some(matcher) = &include {
            if !matcher.is_match(entry.path().file_name().unwrap_or_default()) {
                continue;
            }
        }
        let bytes = match fs::read(entry.path()) {
            Ok(v) if !v.contains(&0) => v,
            _ => continue,
        };
        let text = match std::str::from_utf8(&bytes) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let relative = if root_is_file {
            entry
                .path()
                .file_name()
                .map(|name| name.to_string_lossy().into_owned())
                .unwrap_or_else(|| entry.path().to_string_lossy().into_owned())
        } else {
            entry
                .path()
                .strip_prefix(&root)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .into_owned()
        };
        for (line_no, line) in text.lines().enumerate() {
            if let Some(matched) = regex.find(line) {
                let preview = preview_line(line, &matched);
                output.push(format!("{relative}:{}: {preview}", line_no + 1));
                if output.len() >= limit {
                    break 'walk;
                }
            }
        }
    }
    let mut result = output.join("\n");
    if timed_out {
        result.push_str("\n[search timed out; results are partial]");
    } else if output.len() >= limit {
        result.push_str("\n[results limited]");
    }
    Ok(result)
}

/// Returns at most 400 characters, centered around the first match for long lines.
fn preview_line(line: &str, matched: &regex::Match<'_>) -> String {
    const MAX_CHARS: usize = 400;
    let total = line.chars().count();
    if total <= MAX_CHARS {
        return line.to_owned();
    }
    let chars: Vec<char> = line.chars().collect();
    let match_start = line[..matched.start()].chars().count();
    let match_end = line[..matched.end()].chars().count();
    let match_len = match_end.saturating_sub(match_start).min(MAX_CHARS);
    let context = (MAX_CHARS - match_len) / 2;
    let mut start = match_start.saturating_sub(context);
    if start + MAX_CHARS > total {
        start = total - MAX_CHARS;
    }
    let mut end = (start + MAX_CHARS).min(total);
    loop {
        let prefix = usize::from(start > 0);
        let suffix = usize::from(end < total);
        if end - start + prefix + suffix <= MAX_CHARS {
            break;
        }
        end -= 1;
    }
    let mut preview = String::new();
    if start > 0 {
        preview.push('…');
    }
    preview.extend(&chars[start..end]);
    if end < total {
        preview.push('…');
    }
    preview
}
