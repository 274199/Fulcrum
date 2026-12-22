//! Transactional application of the OpenCode-style patch format.
use super::{ToolContext, ToolError, invalid_arguments, parse_args};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{collections::BTreeMap, fs, path::PathBuf};

pub(crate) const NAME: &str = "patch";
pub(crate) const DESCRIPTION: &str =
    "Apply a multi-file patch with Add, Update, Move, and Delete operations.";
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Args {
    #[serde(rename = "patchText")]
    patch_text: String,
}
pub(crate) fn schema() -> Value {
    json!({"type":"object","properties":{"patchText":{"type":"string","description":"Patch delimited by *** Begin Patch and *** End Patch"}},"required":["patchText"],"additionalProperties":false})
}

enum Op {
    Add(PathBuf, String),
    Update(PathBuf, PathBuf, String),
    Delete(PathBuf),
}
pub(crate) fn execute(value: Value, ctx: &ToolContext) -> Result<String, ToolError> {
    let args: Args = parse_args(NAME, value)?;
    let lines: Vec<&str> = args.patch_text.lines().collect();
    if lines.first() != Some(&"*** Begin Patch") || lines.last() != Some(&"*** End Patch") {
        return Err(invalid_arguments(
            NAME,
            "patchText must start with *** Begin Patch and end with *** End Patch",
        ));
    }
    let mut ops = Vec::new();
    let mut i = 1;
    while i + 1 < lines.len() {
        ctx.check_cancelled()?;
        let line = lines[i];
        if let Some(raw) = line.strip_prefix("*** Add File: ") {
            i += 1;
            let mut content = String::new();
            while i + 1 < lines.len() && !lines[i].starts_with("*** ") {
                if let Some(s) = lines[i].strip_prefix('+') {
                    content.push_str(s);
                    content.push('\n');
                } else {
                    return Err(invalid_arguments(
                        NAME,
                        "added file lines must start with +",
                    ));
                }
                i += 1;
            }
            ops.push(Op::Add(ctx.resolve_path(raw), content));
            continue;
        }
        if let Some(raw) = line.strip_prefix("*** Delete File: ") {
            ops.push(Op::Delete(ctx.resolve_path(raw)));
            i += 1;
            continue;
        }
        if let Some(raw) = line.strip_prefix("*** Update File: ") {
            let source = ctx.resolve_path(raw);
            i += 1;
            let target = if i < lines.len() {
                if let Some(to) = lines[i].strip_prefix("*** Move to: ") {
                    i += 1;
                    ctx.resolve_path(to)
                } else {
                    source.clone()
                }
            } else {
                source.clone()
            };
            let bytes = fs::read(&source)
                .map_err(|e| ToolError::failed(format!("cannot read {}: {e}", source.display())))?;
            if bytes.contains(&0) {
                return Err(ToolError::failed(format!(
                    "cannot patch binary file {}",
                    source.display()
                )));
            }
            let mut text = String::from_utf8(bytes).map_err(|_| {
                ToolError::failed(format!("cannot patch non-UTF-8 file {}", source.display()))
            })?;
            while i + 1 < lines.len() && !lines[i].starts_with("*** ") {
                if !lines[i].starts_with("@@") {
                    return Err(invalid_arguments(
                        NAME,
                        format!("expected @@ hunk header, got {}", lines[i]),
                    ));
                }
                i += 1;
                let mut old = String::new();
                let mut new = String::new();
                while i + 1 < lines.len()
                    && !lines[i].starts_with("@@")
                    && !lines[i].starts_with("*** ")
                {
                    let h = lines[i];
                    match h.as_bytes().first().copied() {
                        Some(b' ') => {
                            old.push_str(&h[1..]);
                            old.push('\n');
                            new.push_str(&h[1..]);
                            new.push('\n');
                        }
                        Some(b'-') => {
                            old.push_str(&h[1..]);
                            old.push('\n');
                        }
                        Some(b'+') => {
                            new.push_str(&h[1..]);
                            new.push('\n');
                        }
                        Some(b'\\') => {}
                        _ => return Err(invalid_arguments(NAME, "invalid patch hunk line")),
                    }
                    i += 1;
                }
                if old.is_empty() {
                    return Err(invalid_arguments(NAME, "empty patch hunk"));
                }
                let count = text.matches(&old).count();
                if count != 1 {
                    return Err(ToolError::failed(format!(
                        "patch hunk for {} matched {count} locations",
                        source.display()
                    )));
                }
                text = text.replacen(&old, &new, 1);
            }
            ops.push(Op::Update(source, target, text));
            continue;
        }
        return Err(invalid_arguments(
            NAME,
            format!("unknown patch directive: {line}"),
        ));
    }
    let mut touched = BTreeMap::<PathBuf, ()>::new();
    for op in &ops {
        let paths = match op {
            Op::Add(p, _) | Op::Delete(p) => vec![p],
            Op::Update(a, b, _) if a == b => vec![a],
            Op::Update(a, b, _) => vec![a, b],
        };
        for p in paths {
            if !touched.insert(p.clone(), ()).is_none() {
                return Err(ToolError::failed(format!(
                    "duplicate patch path: {}",
                    p.display()
                )));
            }
        }
    }
    // Preflight every operation before the first mutation.
    for op in &ops {
        match op {
            Op::Add(p, _) if p.exists() => {
                return Err(ToolError::failed(format!(
                    "add target already exists: {}",
                    p.display()
                )));
            }
            Op::Delete(p) | Op::Update(p, _, _) if !p.is_file() => {
                return Err(ToolError::failed(format!(
                    "patch source does not exist: {}",
                    p.display()
                )));
            }
            Op::Update(src, dst, _) if src != dst && dst.exists() => {
                return Err(ToolError::failed(format!(
                    "move target already exists: {}",
                    dst.display()
                )));
            }
            _ => {}
        }
    }
    let mut backups = Vec::new();
    let mut changed = Vec::new();
    for (n, op) in ops.iter().enumerate() {
        let (path, content, move_from) = match op {
            Op::Add(p, s) => (p, Some(s.as_bytes()), None),
            Op::Update(src, dst, s) => (dst, Some(s.as_bytes()), (src != dst).then_some(src)),
            Op::Delete(p) => (p, None, None),
        };
        if ctx.is_cancelled() {
            for (p, b) in backups.iter().rev() {
                match b {
                    Some(bytes) => {
                        let _ = fs::write(p, bytes);
                    }
                    None => {
                        let _ = fs::remove_file(p);
                    }
                }
            }
            return Err(ToolError::Cancelled);
        }
        let backup = path.exists().then(|| fs::read(path).ok()).flatten();
        backups.push((path.clone(), backup));
        if let Some(source) = move_from {
            backups.push((source.clone(), fs::read(source).ok()));
        }
        let result: std::io::Result<()> = if let Some(content) = content {
            (|| {
                if let Some(parent) = path.parent() {
                    fs::create_dir_all(parent)?;
                }
                let tmp = path.with_extension(format!("fulcrum-patch-{n}.tmp"));
                let write_result = (|| {
                    fs::write(&tmp, content)?;
                    fs::rename(&tmp, path).or_else(|_| {
                        fs::remove_file(path).ok();
                        fs::rename(&tmp, path)
                    })
                })();
                if let Err(error) = write_result {
                    let _ = fs::remove_file(&tmp);
                    return Err(error);
                }
                if let Some(source) = move_from {
                    fs::remove_file(source)?;
                }
                Ok(())
            })()
        } else {
            fs::remove_file(path)
        };
        if let Err(error) = result {
            for (p, b) in backups.iter().rev() {
                match b {
                    Some(bytes) => {
                        let _ = fs::write(p, bytes);
                    }
                    None => {
                        let _ = fs::remove_file(p);
                    }
                }
            }
            return Err(ToolError::failed(format!(
                "patch commit failed and rollback was attempted: {error}"
            )));
        }
        changed.push(path.display().to_string());
    }
    Ok(format!(
        "patched {} file(s):\n{}",
        changed.len(),
        changed.join("\n")
    ))
}
