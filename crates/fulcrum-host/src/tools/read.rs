//! `read` tool: page through text files or list directories non-recursively.

use super::{ToolContext, ToolError, floor_char_boundary, invalid_arguments, parse_args};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

pub(crate) const NAME: &str = "read";
pub(crate) const DESCRIPTION: &str = "Read a UTF-8 text file with line numbers, or list a directory non-recursively. \
Use offset and limit to page through large files. Binary or non-UTF-8 files return an error.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct ReadArgs {
    path: String,
    #[serde(default)]
    offset: Option<usize>,
    #[serde(default)]
    limit: Option<usize>,
}

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Path to a text file or directory. Relative paths resolve against the project root; absolute paths and '..' are allowed."
            },
            "offset": {
                "type": "integer",
                "minimum": 1,
                "description": "1-based line number or directory entry to start from. Defaults to 1."
            },
            "limit": {
                "type": "integer",
                "minimum": 1,
                "description": "Maximum number of lines or directory entries to return. Defaults to the configured limit (2000)."
            }
        },
        "required": ["path"],
        "additionalProperties": false
    })
}

pub(crate) fn execute(arguments: Value, ctx: &ToolContext) -> Result<String, ToolError> {
    let args: ReadArgs = parse_args(NAME, arguments)?;
    if args.path.is_empty() {
        return Err(invalid_arguments(NAME, "path must not be empty"));
    }

    let offset = args.offset.unwrap_or(1);
    if offset == 0 {
        return Err(invalid_arguments(
            NAME,
            "offset must be greater than or equal to 1",
        ));
    }
    if args.limit == Some(0) {
        return Err(invalid_arguments(
            NAME,
            "limit must be greater than or equal to 1",
        ));
    }
    let max_lines = ctx.tools().read_max_lines;
    let limit = args.limit.unwrap_or(max_lines).min(max_lines);

    ctx.check_cancelled()?;
    let resolved = ctx.resolve_path(&args.path);
    let metadata = fs::metadata(&resolved)
        .map_err(|error| ToolError::failed(path_error("cannot read", &args.path, &error)))?;

    if metadata.is_dir() {
        read_directory(&resolved, &args.path, offset, limit, ctx)
    } else if metadata.is_file() {
        read_file(&resolved, &args.path, offset, limit, ctx)
    } else {
        Err(ToolError::failed(format!(
            "cannot read {}: not a regular file or directory",
            args.path
        )))
    }
}

fn read_file(
    resolved: &Path,
    display: &str,
    offset: usize,
    limit: usize,
    ctx: &ToolContext,
) -> Result<String, ToolError> {
    ctx.check_cancelled()?;
    let bytes = fs::read(resolved)
        .map_err(|error| ToolError::failed(path_error("cannot read", display, &error)))?;
    if bytes.contains(&0) {
        return Err(ToolError::failed(format!(
            "cannot read {display}: binary file is not supported"
        )));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| {
        ToolError::failed(format!(
            "cannot read {display}: file is not valid UTF-8 (binary files are not supported)"
        ))
    })?;
    let text = text.strip_prefix('\u{feff}').unwrap_or(text);
    let normalized = text.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = normalized.lines().collect();

    let max_line_chars = ctx.tools().read_max_line_chars;
    let max_bytes = ctx.tools().read_max_bytes;
    let mut output = String::new();

    for (index, line) in lines.iter().enumerate().skip(offset - 1).take(limit) {
        if (index - (offset - 1)) % 256 == 0 {
            ctx.check_cancelled()?;
        }
        let truncated_line = truncate_line(line, max_line_chars);
        let rendered = format!("{}: {}", index + 1, truncated_line);
        if !append_line(&mut output, &rendered, max_bytes) {
            break;
        }
    }

    ctx.check_cancelled()?;
    Ok(output)
}

fn read_directory(
    resolved: &Path,
    display: &str,
    offset: usize,
    limit: usize,
    ctx: &ToolContext,
) -> Result<String, ToolError> {
    ctx.check_cancelled()?;
    let entries = fs::read_dir(resolved)
        .map_err(|error| ToolError::failed(path_error("cannot list", display, &error)))?;

    let mut names = Vec::new();
    for entry in entries {
        let entry =
            entry.map_err(|error| ToolError::failed(format!("cannot list {display}: {error}")))?;
        let mut name = entry.file_name().to_string_lossy().into_owned();
        let is_dir = entry
            .file_type()
            .map(|file_type| file_type.is_dir())
            .unwrap_or(false);
        if is_dir {
            name.push('/');
        }
        names.push(name);
    }
    names.sort();

    let max_bytes = ctx.tools().read_max_bytes;
    let mut output = String::new();
    for name in names.iter().skip(offset - 1).take(limit) {
        if !append_line(&mut output, name, max_bytes) {
            break;
        }
    }

    ctx.check_cancelled()?;
    Ok(output)
}

fn truncate_line(line: &str, max_chars: usize) -> String {
    if line.chars().count() <= max_chars {
        return line.to_owned();
    }
    let mut truncated: String = line.chars().take(max_chars).collect();
    truncated.push_str("… [truncated]");
    truncated
}

/// Appends `line` to `output`, respecting `max_bytes` without splitting UTF-8 characters.
/// Returns `false` when the line did not fit and no further lines should be attempted.
fn append_line(output: &mut String, line: &str, max_bytes: usize) -> bool {
    let separator = usize::from(!output.is_empty());
    if output.len() + separator + line.len() <= max_bytes {
        if separator == 1 {
            output.push('\n');
        }
        output.push_str(line);
        return true;
    }

    if output.is_empty() {
        let end = floor_char_boundary(line, max_bytes);
        output.push_str(&line[..end]);
    }
    false
}

fn path_error(prefix: &str, display: &str, error: &std::io::Error) -> String {
    match error.kind() {
        ErrorKind::NotFound => format!("{prefix} {display}: file or directory not found"),
        ErrorKind::PermissionDenied => format!("{prefix} {display}: permission denied"),
        _ => format!("{prefix} {display}: {error}"),
    }
}
