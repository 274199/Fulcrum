//! `write` tool: create or overwrite a complete text file.

use super::{ToolContext, ToolError, invalid_arguments, parse_args};
use serde::Deserialize;
use serde_json::{Value, json};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

pub(crate) const NAME: &str = "write";
pub(crate) const DESCRIPTION: &str = "Create a file or replace its entire content, creating missing parent directories. \
Returns whether the file was created or overwritten and the line count. Use edit for focused changes to an existing file.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct WriteArgs {
    path: String,
    content: String,
}

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "File path to create or overwrite. Relative paths resolve against the project root; absolute paths and '..' are allowed."
            },
            "content": {
                "type": "string",
                "description": "Complete file content. Empty content creates or truncates to an empty file."
            }
        },
        "required": ["path", "content"],
        "additionalProperties": false
    })
}

pub(crate) fn execute(arguments: Value, ctx: &ToolContext) -> Result<String, ToolError> {
    let args: WriteArgs = parse_args(NAME, arguments)?;
    if args.path.is_empty() {
        return Err(invalid_arguments(NAME, "path must not be empty"));
    }

    ctx.check_cancelled()?;
    let resolved = ctx.resolve_path(&args.path);
    let existing = read_existing(&resolved, &args.path)?;

    let (bytes, line_count) = match &existing {
        Some(raw) => {
            let has_bom = raw.starts_with(&[0xEF, 0xBB, 0xBF]);
            let style = detect_newline_style(raw);
            let normalized = normalize_newlines(&args.content);
            let normalized = if has_bom {
                normalized.strip_prefix('\u{feff}').unwrap_or(&normalized)
            } else {
                &normalized
            };
            let converted = match style {
                NewlineStyle::Lf => normalized.to_owned(),
                NewlineStyle::Crlf => normalized.replace('\n', "\r\n"),
            };
            let line_count = count_lines(normalized);
            let mut bytes = Vec::with_capacity(converted.len() + usize::from(has_bom) * 3);
            if has_bom {
                bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
            }
            bytes.extend_from_slice(converted.as_bytes());
            (bytes, line_count)
        }
        None => {
            let normalized = normalize_newlines(&args.content);
            (args.content.as_bytes().to_vec(), count_lines(&normalized))
        }
    };

    if let Some(parent) = resolved.parent() {
        if !parent.as_os_str().is_empty() {
            fs::create_dir_all(parent).map_err(|error| {
                ToolError::failed(format!(
                    "cannot create parent directory for {}: {error}",
                    args.path
                ))
            })?;
        }
    }

    ctx.check_cancelled()?;
    fs::write(&resolved, &bytes)
        .map_err(|error| ToolError::failed(format!("cannot write {}: {error}", args.path)))?;

    let status = if existing.is_some() {
        "overwritten"
    } else {
        "created"
    };
    Ok(format!("{status} {} ({line_count} lines)", args.path))
}

fn read_existing(resolved: &Path, display: &str) -> Result<Option<Vec<u8>>, ToolError> {
    match fs::metadata(resolved) {
        Ok(metadata) if metadata.is_dir() => Err(ToolError::failed(format!(
            "cannot write {display}: path is a directory"
        ))),
        Ok(metadata) if metadata.is_file() => fs::read(resolved)
            .map(Some)
            .map_err(|error| ToolError::failed(format!("cannot read {display}: {error}"))),
        Ok(_) => Err(ToolError::failed(format!(
            "cannot write {display}: path is not a regular file"
        ))),
        Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
        Err(error) => Err(ToolError::failed(format!(
            "cannot write {display}: {error}"
        ))),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NewlineStyle {
    Lf,
    Crlf,
}

fn detect_newline_style(bytes: &[u8]) -> NewlineStyle {
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'\r' if bytes.get(index + 1) == Some(&b'\n') => return NewlineStyle::Crlf,
            b'\n' => return NewlineStyle::Lf,
            _ => index += 1,
        }
    }
    NewlineStyle::Lf
}

fn normalize_newlines(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn count_lines(text: &str) -> usize {
    if text.is_empty() {
        0
    } else {
        text.lines().count()
    }
}
