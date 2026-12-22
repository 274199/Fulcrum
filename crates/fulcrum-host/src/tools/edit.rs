//! `edit` tool: exact string replacement in a UTF-8 text file.

use super::{ToolContext, ToolError, invalid_arguments, parse_args};
use serde::Deserialize;
use serde_json::{Value, json};
use similar::{ChangeTag, TextDiff};
use std::fs;
use std::io::ErrorKind;
use std::path::Path;

pub(crate) const NAME: &str = "edit";
pub(crate) const DESCRIPTION: &str = "Replace an exact string in an existing UTF-8 text file and return a unified diff summary. \
By default oldString must match exactly once; set replaceAll to true to replace every occurrence. Preserves the file's newline style and BOM.";

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct EditArgs {
    path: String,
    #[serde(rename = "oldString")]
    old_string: String,
    #[serde(rename = "newString")]
    new_string: String,
    #[serde(rename = "replaceAll", default)]
    replace_all: Option<bool>,
}

pub(crate) fn schema() -> Value {
    json!({
        "type": "object",
        "properties": {
            "path": {
                "type": "string",
                "description": "Path to an existing UTF-8 text file. Relative paths resolve against the project root; absolute paths and '..' are allowed."
            },
            "oldString": {
                "type": "string",
                "description": "Exact text to replace. Must be non-empty and match exactly once unless replaceAll is true."
            },
            "newString": {
                "type": "string",
                "description": "Replacement text. Must differ from oldString."
            },
            "replaceAll": {
                "type": "boolean",
                "description": "Replace every occurrence instead of requiring a unique match. Defaults to false."
            }
        },
        "required": ["path", "oldString", "newString"],
        "additionalProperties": false
    })
}

pub(crate) fn execute(arguments: Value, ctx: &ToolContext) -> Result<String, ToolError> {
    let args: EditArgs = parse_args(NAME, arguments)?;
    if args.path.is_empty() {
        return Err(invalid_arguments(NAME, "path must not be empty"));
    }
    if args.old_string.is_empty() {
        return Err(invalid_arguments(NAME, "oldString must not be empty"));
    }
    if args.new_string == args.old_string {
        return Err(invalid_arguments(
            NAME,
            "newString must differ from oldString",
        ));
    }

    ctx.check_cancelled()?;
    let resolved = ctx.resolve_path(&args.path);
    let existing = read_existing(&resolved, &args.path)?;
    let has_bom = existing.starts_with(&[0xEF, 0xBB, 0xBF]);
    if existing.contains(&0) {
        return Err(ToolError::failed(format!(
            "cannot edit {}: binary file is not supported",
            args.path
        )));
    }
    let original_text = std::str::from_utf8(&existing).map_err(|_| {
        ToolError::failed(format!(
            "cannot edit {}: file is not valid UTF-8",
            args.path
        ))
    })?;
    let original_text = original_text
        .strip_prefix('\u{feff}')
        .unwrap_or(original_text);
    let newline_style = detect_newline_style(&existing);

    let normalized_content = normalize_newlines(original_text);
    let old_normalized = normalize_newlines(&args.old_string);
    let new_normalized = normalize_newlines(&args.new_string);
    if old_normalized == new_normalized {
        return Err(invalid_arguments(
            NAME,
            "newString must differ from oldString after newline normalization",
        ));
    }

    let match_count = normalized_content.matches(&old_normalized).count();
    if match_count == 0 {
        return Err(ToolError::failed(format!(
            "oldString was not found in {}",
            args.path
        )));
    }
    let replace_all = args.replace_all.unwrap_or(false);
    if !replace_all && match_count > 1 {
        return Err(ToolError::failed(format!(
            "oldString matched {match_count} times in {}; provide more context or set replaceAll=true",
            args.path
        )));
    }

    let updated_content = if replace_all {
        normalized_content.replace(&old_normalized, &new_normalized)
    } else {
        normalized_content.replacen(&old_normalized, &new_normalized, 1)
    };

    let diff = TextDiff::from_lines(&normalized_content, &updated_content);
    let mut added = 0usize;
    let mut removed = 0usize;
    for change in diff.iter_all_changes() {
        match change.tag() {
            ChangeTag::Insert => added += 1,
            ChangeTag::Delete => removed += 1,
            ChangeTag::Equal => {}
        }
    }
    let unified = diff
        .unified_diff()
        .context_radius(3)
        .header(&args.path, &args.path)
        .to_string();

    let restored = match newline_style {
        NewlineStyle::Lf => updated_content,
        NewlineStyle::Crlf => updated_content.replace('\n', "\r\n"),
    };
    let mut bytes = Vec::with_capacity(restored.len() + usize::from(has_bom) * 3);
    if has_bom {
        bytes.extend_from_slice(&[0xEF, 0xBB, 0xBF]);
    }
    bytes.extend_from_slice(restored.as_bytes());

    ctx.check_cancelled()?;
    fs::write(&resolved, &bytes)
        .map_err(|error| ToolError::failed(format!("cannot write {}: {error}", args.path)))?;

    Ok(format!(
        "edited {} (+{added} -{removed} lines)\n{unified}",
        args.path
    ))
}

fn read_existing(resolved: &Path, display: &str) -> Result<Vec<u8>, ToolError> {
    match fs::metadata(resolved) {
        Ok(metadata) if metadata.is_file() => fs::read(resolved)
            .map_err(|error| ToolError::failed(format!("cannot read {display}: {error}"))),
        Ok(metadata) if metadata.is_dir() => Err(ToolError::failed(format!(
            "cannot edit {display}: path is a directory"
        ))),
        Ok(_) => Err(ToolError::failed(format!(
            "cannot edit {display}: path is not a regular file"
        ))),
        Err(error) if error.kind() == ErrorKind::NotFound => Err(ToolError::failed(format!(
            "cannot edit {display}: file not found"
        ))),
        Err(error) => Err(ToolError::failed(format!("cannot read {display}: {error}"))),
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
