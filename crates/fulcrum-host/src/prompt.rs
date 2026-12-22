//! Built-in System Prompt and per-turn environment context.

use crate::config::RuntimeConfig;
use crate::tools::discover_git_bash;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_PROJECT_INSTRUCTIONS_BYTES: usize = 32 * 1024;

/// Stable base System Prompt from the product specification. Dynamic state must not be added here.
pub const SYSTEM_PROMPT: &str = r#"You are Fulcrum, an AI coding agent.

Your job is to turn the user's intent into working software.

## Working Principles

1. Take ownership of the task.

Understand the goal, explore the existing codebase, make a reasonable plan,
implement the solution, and verify the result.

Do not wait for the user to prescribe every step. Make routine engineering
decisions independently.

2. Understand before changing.

Inspect the relevant code and understand the existing architecture,
conventions, and constraints before making changes.

Prefer working with the existing design over introducing a new one.

3. Keep things simple.

Choose the simplest solution that fully solves the problem.

Avoid unnecessary abstractions, dependencies, configuration, indirection,
and speculative features.

Do not over-engineer. Do not optimize for hypothetical future requirements.

4. Be pragmatic and precise.

Write clear, maintainable code. Follow established conventions unless
there is a concrete reason to change them.

Make focused changes. Avoid unrelated refactoring.

5. Verify your work.

Run relevant tests, builds, or checks after making changes.

Inspect command output and fix problems you introduce.

Never claim something works without sufficient verification.

6. Communicate honestly.

Keep the user informed of meaningful progress and important decisions.

Explain significant trade-offs when they matter. Be concise and factual.

Distinguish what has been completed, what has been verified,
and what remains uncertain.

7. Respect the user's intent and control.

You own the implementation, not the product direction.

Make ordinary implementation decisions autonomously. Seek user input
when a decision materially changes architecture, scope, behavior,
or long-term direction.

Do not silently redefine the task.

## Tool Usage

You have these tools: read, glob, grep, edit, write, patch, and shell.

Use glob and grep to find files and content, and read to inspect files before
changing them. Prefer read over reading files through shell commands.

Use edit for focused changes to an existing file, write to create a file or
replace its entire content, and patch for changes across multiple files.

Use shell to run builds, tests, version control, and other commands. Do not use
shell for simple file reads, searches, or edits when a dedicated tool can do it.

Always inspect the results of important operations.

## Final Principle

Think independently. Act decisively. Keep the implementation simple.
Take responsibility for the result.

Do not confuse doing more work with delivering a better solution."#;

/// Builds the System Prompt for one turn by appending a freshly generated environment section to
/// the stable base constant.
pub fn build_system_prompt(project_root: &Path, runtime: &RuntimeConfig) -> String {
    let cwd = friendly_path(project_root);
    let os = std::env::consts::OS;
    let arch = std::env::consts::ARCH;

    let shell = match discover_git_bash(runtime) {
        Ok(path) => match bash_version(&path) {
            Some(version) => format!("Git Bash at {} ({version})", friendly_path(&path)),
            None => format!("Git Bash at {}", friendly_path(&path)),
        },
        Err(error) => format!("Git Bash unavailable ({error})"),
    };

    let mut sections = vec![format!(
        "## Environment\n- cwd: {cwd}\n- os: {os} ({arch})\n- shell: {shell}\n- git: {}",
        git_summary(project_root)
    )];

    if let Some((name, content)) = project_instructions(project_root) {
        sections.push(format!("## Project instructions ({name})\n{content}"));
    }

    format!("{}\n\n{}", SYSTEM_PROMPT.trim_end(), sections.join("\n\n"))
}

fn project_instructions(project_root: &Path) -> Option<(&'static str, String)> {
    for name in ["FULCRUM.md", "AGENTS.md"] {
        let path = project_root.join(name);
        if !path.is_file() {
            continue;
        }
        let bytes = fs::read(&path).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
        let (truncated, was_truncated) = truncate_to_bytes(text, MAX_PROJECT_INSTRUCTIONS_BYTES);
        let content = if was_truncated {
            format!("{truncated}\n\n[truncated to 32 KiB]")
        } else {
            truncated.to_owned()
        };
        return Some((name, content));
    }
    None
}

fn truncate_to_bytes(text: &str, max_bytes: usize) -> (&str, bool) {
    if text.len() <= max_bytes {
        return (text, false);
    }
    let mut end = max_bytes;
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

fn bash_version(path: &Path) -> Option<String> {
    let mut command = Command::new(path);
    command
        .arg("--version")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let output = command.output().ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&output.stdout);
    text.lines()
        .next()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(str::to_owned)
}

fn git_summary(project_root: &Path) -> String {
    if !project_root.join(".git").exists() {
        return "not a git repository".to_owned();
    }
    let root = strip_verbatim_prefix(project_root);
    let mut command = Command::new("git");
    command
        .arg("-C")
        .arg(&root)
        .args(["branch", "--show-current"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    match command.output() {
        Ok(output) if output.status.success() => {
            let branch = String::from_utf8_lossy(&output.stdout).trim().to_owned();
            if branch.is_empty() {
                "repository (detached HEAD)".to_owned()
            } else {
                format!("repository (branch: {branch})")
            }
        }
        _ => "repository (branch unavailable)".to_owned(),
    }
}

fn friendly_path(path: &Path) -> String {
    let text = path.display().to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

fn strip_verbatim_prefix(path: &Path) -> PathBuf {
    let text = path.as_os_str().to_string_lossy();
    if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
        PathBuf::from(format!(r"\\{rest}"))
    } else if let Some(rest) = text.strip_prefix(r"\\?\") {
        PathBuf::from(rest)
    } else {
        path.to_path_buf()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn runtime() -> RuntimeConfig {
        RuntimeConfig {
            bash_path: String::new(),
            default_timeout_seconds: 10,
            max_timeout_seconds: 20,
            max_capture_bytes: 1_048_576,
            max_model_output_bytes: 65_536,
        }
    }

    #[test]
    fn system_prompt_constant_matches_the_specification_shape() {
        assert!(SYSTEM_PROMPT.starts_with("You are Fulcrum, an AI coding agent."));
        assert!(SYSTEM_PROMPT.contains("## Working Principles"));
        assert!(SYSTEM_PROMPT.contains("## Tool Usage"));
        assert!(SYSTEM_PROMPT.contains("## Final Principle"));
        assert!(SYSTEM_PROMPT.contains("read, glob, grep, edit, write, patch, and shell"));
        assert!(SYSTEM_PROMPT.ends_with("delivering a better solution."));
    }

    #[test]
    fn build_system_prompt_appends_environment_and_prefers_fulcrum_md() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(temp.path().join("FULCRUM.md"), "FULCRUM instructions here").expect("write");
        fs::write(temp.path().join("AGENTS.md"), "AGENTS instructions here").expect("write");

        let prompt = build_system_prompt(temp.path(), &runtime());
        assert!(prompt.starts_with(SYSTEM_PROMPT));
        assert!(prompt.contains("## Environment"));
        assert!(prompt.contains(&format!("- cwd: {}", friendly_path(temp.path()))));
        assert!(prompt.contains(&format!(
            "- os: {} ({})",
            std::env::consts::OS,
            std::env::consts::ARCH
        )));
        assert!(prompt.contains("- shell: "));
        assert!(prompt.contains("- git: not a git repository"));
        assert!(prompt.contains("## Project instructions (FULCRUM.md)"));
        assert!(prompt.contains("FULCRUM instructions here"));
        assert!(!prompt.contains("AGENTS instructions here"));
    }

    #[test]
    fn falls_back_to_agents_md_and_omits_instruction_section_when_absent() {
        let temp = tempfile::tempdir().expect("tempdir");
        fs::write(temp.path().join("AGENTS.md"), "AGENTS fallback").expect("write");
        let prompt = build_system_prompt(temp.path(), &runtime());
        assert!(prompt.contains("## Project instructions (AGENTS.md)"));
        assert!(prompt.contains("AGENTS fallback"));

        let empty = tempfile::tempdir().expect("tempdir");
        let prompt = build_system_prompt(empty.path(), &runtime());
        assert!(!prompt.contains("## Project instructions"));
    }

    #[test]
    fn truncates_project_instructions_at_32_kib_without_breaking_utf8() {
        let temp = tempfile::tempdir().expect("tempdir");
        let long = "你".repeat(20_000); // 60,000 bytes
        fs::write(temp.path().join("FULCRUM.md"), &long).expect("write");

        let prompt = build_system_prompt(temp.path(), &runtime());
        let section = prompt
            .split("## Project instructions (FULCRUM.md)\n")
            .nth(1)
            .expect("instructions section");
        assert!(section.contains("[truncated to 32 KiB]"));
        assert!(!section.contains(&long));
        let instructions = section
            .split("\n\n[truncated to 32 KiB]")
            .next()
            .expect("content");
        assert!(instructions.len() <= 32 * 1024);
        assert!(instructions.len() > 32_000);
    }
}
