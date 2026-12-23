//! Bounded `@` file path completion for UI clients.

use agent_protocol::{FileCompletionItem, LineRange};
use ignore::WalkBuilder;
use std::path::Path;
use std::time::{Duration, Instant};

pub(crate) struct CompletionResult {
    pub candidates: Vec<FileCompletionItem>,
    pub truncated: bool,
}

pub(crate) fn complete_files(
    root: &Path,
    query: &str,
    limit: usize,
    timeout: Duration,
) -> CompletionResult {
    if !root.is_dir() {
        return CompletionResult {
            candidates: Vec::new(),
            truncated: false,
        };
    }
    let normalized = query.trim().trim_start_matches('@').replace('\\', "/");
    let (path_query, line_range) = parse_line_range(&normalized);
    let needle = path_query.to_lowercase();
    let limit = limit.max(1);
    let collect_limit = limit.saturating_mul(4).max(limit);
    let deadline = Instant::now() + timeout;
    let mut found = Vec::new();
    let mut truncated = false;

    let mut builder = WalkBuilder::new(root);
    builder
        .hidden(true)
        .git_ignore(true)
        .git_global(true)
        .git_exclude(true)
        .require_git(false)
        .parents(true)
        .follow_links(false);

    for entry in builder.build() {
        if Instant::now() >= deadline {
            truncated = true;
            break;
        }
        let entry = match entry {
            Ok(entry) => entry,
            Err(_) => continue,
        };
        if !entry.file_type().is_some_and(|kind| kind.is_file()) {
            continue;
        }
        let relative = match entry.path().strip_prefix(root) {
            Ok(relative) => relative.to_string_lossy().replace('\\', "/"),
            Err(_) => continue,
        };
        if !matches_fuzzy(&relative.to_lowercase(), &needle) {
            continue;
        }
        found.push(relative);
        if found.len() > collect_limit {
            truncated = true;
            break;
        }
    }

    found.sort_by(|left, right| {
        left.to_lowercase()
            .cmp(&right.to_lowercase())
            .then_with(|| left.cmp(right))
    });
    found.dedup();
    if found.len() > limit {
        found.truncate(limit);
        truncated = true;
    }

    CompletionResult {
        candidates: found
            .into_iter()
            .map(|path| FileCompletionItem { path, line_range })
            .collect(),
        truncated,
    }
}

fn matches_fuzzy(haystack: &str, needle: &str) -> bool {
    if needle.is_empty() {
        return true;
    }
    let mut chars = needle.chars();
    let mut next = chars.next();
    for ch in haystack.chars() {
        if Some(ch) == next {
            next = chars.next();
            if next.is_none() {
                return true;
            }
        }
    }
    next.is_none()
}

fn parse_line_range(query: &str) -> (String, Option<LineRange>) {
    let Some((path, range)) = query.rsplit_once('#') else {
        return (query.to_owned(), None);
    };
    if path.is_empty() {
        return (query.to_owned(), None);
    }
    let Some(line_range) = parse_range(range) else {
        return (query.to_owned(), None);
    };
    (path.to_owned(), Some(line_range))
}

fn parse_range(raw: &str) -> Option<LineRange> {
    let raw = raw.trim();
    if raw.is_empty() {
        return None;
    }
    let (start, end) = match raw.split_once('-') {
        Some((start, end)) => (start, end),
        None => (raw, raw),
    };
    let start: u32 = start.parse().ok()?;
    let end: u32 = end.parse().ok()?;
    if start == 0 || end < start {
        return None;
    }
    Some(LineRange { start, end })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_optional_line_ranges() {
        assert_eq!(
            parse_line_range("src/main.rs#20-45"),
            (
                "src/main.rs".to_owned(),
                Some(LineRange { start: 20, end: 45 })
            )
        );
        assert_eq!(
            parse_line_range("src/main.rs#7"),
            (
                "src/main.rs".to_owned(),
                Some(LineRange { start: 7, end: 7 })
            )
        );
        assert_eq!(
            parse_line_range("src/main.rs#bad"),
            ("src/main.rs#bad".to_owned(), None)
        );
    }

    #[test]
    fn fuzzy_matching_is_case_insensitive_and_ordered() {
        assert!(matches_fuzzy("src/main.rs", "smr"));
        assert!(matches_fuzzy("src/main.rs", ""));
        assert!(!matches_fuzzy("src/main.rs", "msr"));
    }
}
