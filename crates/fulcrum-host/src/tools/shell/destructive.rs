//! Centralized heuristic rules for obviously destructive shell commands.
//!
//! These rules are intentionally conservative heuristics, not a security boundary. A match only
//! triggers a single user confirmation request; everything else runs with the user's full
//! permissions.

use std::path::Path;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DestructiveMatch {
    pub rule: &'static str,
    pub reason: String,
}

/// Returns the first destructive rule matched by any command segment.
pub fn detect_destructive(command: &str, project_root: &Path) -> Option<DestructiveMatch> {
    for segment in split_command_segments(command) {
        let Some((program, args)) = strip_wrappers(&segment) else {
            continue;
        };

        if let Some(found) = check_rm(&program, args, project_root) {
            return Some(found);
        }
        if let Some(found) = check_mkfs(&program) {
            return Some(found);
        }
        if let Some(found) = check_dd(&program, args) {
            return Some(found);
        }
        if let Some(found) = check_git_push(&program, args) {
            return Some(found);
        }
    }
    None
}

fn check_rm(program: &str, args: &[String], project_root: &Path) -> Option<DestructiveMatch> {
    if program != "rm" {
        return None;
    }

    let mut recursive = false;
    let mut force = false;
    let mut options_ended = false;
    let mut targets = Vec::new();

    for arg in args {
        if !options_ended {
            if arg == "--" {
                options_ended = true;
                continue;
            }
            if let Some(long) = arg.strip_prefix("--") {
                match long {
                    "recursive" => recursive = true,
                    "force" => force = true,
                    _ => {}
                }
                continue;
            }
            if arg.starts_with('-') && arg.len() > 1 {
                for flag in arg[1..].chars() {
                    match flag {
                        'r' | 'R' => recursive = true,
                        'f' => force = true,
                        _ => {}
                    }
                }
                continue;
            }
        }
        targets.push(arg.as_str());
    }

    if !(recursive && force) {
        return None;
    }
    if targets
        .iter()
        .any(|target| is_dangerous_rm_target(target, project_root))
    {
        return Some(DestructiveMatch {
            rule: "rm_recursive_force_high_impact",
            reason: "recursive forced delete targeting a root, home, drive, or workspace path"
                .to_owned(),
        });
    }
    None
}

fn check_mkfs(program: &str) -> Option<DestructiveMatch> {
    if program == "mkfs" || program.starts_with("mkfs.") || program == "mke2fs" {
        return Some(DestructiveMatch {
            rule: "mkfs",
            reason: "filesystem creation can irreversibly erase a device".to_owned(),
        });
    }
    None
}

fn check_dd(program: &str, args: &[String]) -> Option<DestructiveMatch> {
    if program != "dd" {
        return None;
    }
    let dangerous_target = args.iter().any(|arg| {
        let Some(target) = arg.strip_prefix("of=") else {
            return false;
        };
        let target = target.replace('\\', "/").to_ascii_lowercase();
        target.starts_with("/dev/")
            && !matches!(
                target.as_str(),
                "/dev/null"
                    | "/dev/zero"
                    | "/dev/random"
                    | "/dev/urandom"
                    | "/dev/stdout"
                    | "/dev/stderr"
            )
    });
    dangerous_target.then(|| DestructiveMatch {
        rule: "dd_block_device",
        reason: "direct write to a device path via dd can destroy data".to_owned(),
    })
}

fn check_git_push(program: &str, args: &[String]) -> Option<DestructiveMatch> {
    if program != "git" {
        return None;
    }
    let push_index = args.iter().position(|arg| arg == "push")?;
    let forced = args[push_index + 1..].iter().any(|arg| {
        if arg == "--force" || arg == "-f" || arg.starts_with("--force-with-lease") {
            return true;
        }
        // Combined short flags such as `-uf` or `-fu`, but not long options like `--follow-tags`.
        arg.strip_prefix('-')
            .filter(|flags| !flags.starts_with('-') && !flags.is_empty())
            .is_some_and(|flags| {
                flags.chars().all(|flag| flag.is_ascii_alphabetic()) && flags.contains('f')
            })
    });
    forced.then(|| DestructiveMatch {
        rule: "git_push_force",
        reason: "force-pushing rewrites remote history and may discard remote commits".to_owned(),
    })
}

fn is_dangerous_rm_target(target: &str, project_root: &Path) -> bool {
    let mut lower = target.replace('\\', "/").to_ascii_lowercase();
    if let Some(stripped) = lower.strip_prefix("//?/") {
        lower = stripped.to_owned();
    }
    let trimmed = lower.trim_end_matches('/');
    let base = trimmed.strip_suffix("/*").unwrap_or(trimmed);

    if lower == "/" || lower == "//" || lower == "/*" || lower == "//*" {
        return true;
    }
    if base == "*" {
        return true;
    }
    if base.is_empty() && trimmed.chars().all(|ch| ch == '/') {
        return true;
    }
    if is_drive_root(base) || is_drive_root(trimmed) {
        return true;
    }

    if matches!(
        base,
        "~" | "$home"
            | "${home}"
            | "."
            | ".."
            | "/home"
            | "/home/*"
            | "/users"
            | "/users/*"
            | "/c/users"
            | "/c/users/*"
    ) {
        return true;
    }
    // A user's home directory itself (not a subdirectory inside it).
    if let Some(rest) = base.strip_prefix("/c/users/") {
        if !rest.is_empty() && !rest.contains('/') {
            return true;
        }
    }
    if let Some(rest) = base.strip_prefix("/users/") {
        if !rest.is_empty() && !rest.contains('/') {
            return true;
        }
    }
    if let Some(rest) = base.strip_prefix("/home/") {
        if !rest.is_empty() && !rest.contains('/') {
            return true;
        }
    }

    project_root_forms(project_root)
        .iter()
        .any(|form| base == form || trimmed == form)
}

fn is_drive_root(value: &str) -> bool {
    let bytes = value.as_bytes();
    bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

fn project_root_forms(project_root: &Path) -> Vec<String> {
    let raw = project_root
        .to_string_lossy()
        .replace('\\', "/")
        .to_ascii_lowercase();
    let raw = raw
        .strip_prefix("//?/")
        .unwrap_or(&raw)
        .trim_end_matches('/')
        .to_owned();
    let mut forms = vec![raw.clone()];
    let bytes = raw.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        let drive = (bytes[0] as char).to_ascii_lowercase();
        forms.push(format!("/{drive}{}", &raw[2..]));
    }
    forms
}

/// Splits a command line into pipelines/segments and tokens, honoring single/double quotes.
fn split_command_segments(command: &str) -> Vec<Vec<String>> {
    let mut segments = Vec::new();
    let mut tokens = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut chars = command.chars().peekable();

    while let Some(ch) = chars.next() {
        if let Some(active_quote) = quote {
            if ch == active_quote {
                quote = None;
            } else if active_quote == '"' && ch == '\\' {
                match chars.peek().copied() {
                    Some(next @ ('"' | '\\' | '$' | '`')) => {
                        chars.next();
                        current.push(next);
                    }
                    _ => current.push('\\'),
                }
            } else {
                current.push(ch);
            }
            continue;
        }

        match ch {
            '\'' | '"' => quote = Some(ch),
            ';' | '\n' | '\r' => {
                finish_token(&mut tokens, &mut current);
                finish_segment(&mut segments, &mut tokens);
            }
            '&' | '|' => {
                finish_token(&mut tokens, &mut current);
                finish_segment(&mut segments, &mut tokens);
                if chars.peek() == Some(&ch) {
                    chars.next();
                }
            }
            ch if ch.is_whitespace() => finish_token(&mut tokens, &mut current),
            _ => current.push(ch),
        }
    }
    finish_token(&mut tokens, &mut current);
    finish_segment(&mut segments, &mut tokens);
    segments
}

fn finish_token(tokens: &mut Vec<String>, current: &mut String) {
    if !current.is_empty() {
        tokens.push(std::mem::take(current));
    }
}

fn finish_segment(segments: &mut Vec<Vec<String>>, tokens: &mut Vec<String>) {
    if !tokens.is_empty() {
        segments.push(std::mem::take(tokens));
    }
}

fn strip_wrappers(tokens: &[String]) -> Option<(String, &[String])> {
    let mut index = 0;
    loop {
        while index < tokens.len() && is_env_assignment(&tokens[index]) {
            index += 1;
        }
        if index >= tokens.len() {
            return None;
        }
        let program = command_basename(&tokens[index]);
        match program.as_str() {
            "sudo" => {
                index += 1;
                while index < tokens.len() && tokens[index].starts_with('-') {
                    let flag = tokens[index].as_str();
                    index += 1;
                    if matches!(
                        flag,
                        "-u" | "-g"
                            | "-h"
                            | "-p"
                            | "-C"
                            | "-D"
                            | "-r"
                            | "-t"
                            | "-T"
                            | "--user"
                            | "--group"
                            | "--host"
                            | "--prompt"
                            | "--chdir"
                    ) && index < tokens.len()
                    {
                        index += 1;
                    }
                }
            }
            "command" | "env" | "nohup" => index += 1,
            _ => return Some((program, &tokens[index + 1..])),
        }
    }
}

fn is_env_assignment(token: &str) -> bool {
    let Some((name, _)) = token.split_once('=') else {
        return false;
    };
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_alphabetic() || first == '_')
        && chars.all(|ch| ch.is_ascii_alphanumeric() || ch == '_')
}

fn command_basename(token: &str) -> String {
    let name = token.rsplit(['/', '\\']).next().unwrap_or(token);
    let lower = name.to_ascii_lowercase();
    lower.strip_suffix(".exe").unwrap_or(&lower).to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn root() -> PathBuf {
        PathBuf::from(r"C:\work\project")
    }

    fn assert_detected(command: &str) -> DestructiveMatch {
        detect_destructive(command, &root())
            .unwrap_or_else(|| panic!("expected destructive match for {command:?}"))
    }

    fn assert_allowed(command: &str) {
        if let Some(found) = detect_destructive(command, &root()) {
            panic!("unexpected match for {command:?}: {found:?}");
        }
    }

    #[test]
    fn detects_recursive_forced_deletes_of_high_impact_targets() {
        for command in [
            "rm -rf /",
            "rm -rf /*",
            "rm -fr ~",
            "rm -r -f $HOME",
            "rm -rf --no-preserve-root /",
            "rm -rf .",
            "rm -rf ..",
            "rm -rf *",
            "rm -rf ./",
            "rm -rf /home/*",
            "rm -rf /c/Users/alice",
            "rm -rf C:/",
            "sudo rm -rf /",
            "echo ok && rm -rf /",
            "rm --recursive --force /",
            "/bin/rm -rf /",
            "rm.exe -rf /",
            r"rm -rf 'C:\work\project'",
            r#"rm -rf "C:\work\project""#,
            "rm -rf /c/work/project",
            "rm -rf /c/work/project/",
            "rm -rf /c/work/project/*",
        ] {
            let found = assert_detected(command);
            assert_eq!(found.rule, "rm_recursive_force_high_impact", "{command}");
        }
    }

    #[test]
    fn allows_rm_when_not_forced_recursive_or_not_high_impact() {
        for command in [
            "rm file.txt",
            "rm -r build",
            "rm -f temp.log",
            "rm -rf target",
            "rm -rf C:/work/project/target",
            "rm -rf /tmp/scratch",
            "echo rm -rf /",
            "rm -rf -- target/",
            "echo \"rm -rf /\"",
        ] {
            assert_allowed(command);
        }
    }

    #[test]
    fn strict_project_root_matching_for_relative_roots() {
        let temp = tempfile::tempdir().expect("tempdir");
        let root = temp.path().join("project");
        let root_slash = root.to_string_lossy().replace('\\', "/");
        assert!(detect_destructive(&format!("rm -rf '{root_slash}'"), &root).is_some());
        assert!(detect_destructive(&format!("rm -rf '{root_slash}/'"), &root).is_some());
        assert!(detect_destructive(&format!("rm -rf '{root_slash}/*'"), &root).is_some());
        assert!(detect_destructive(&format!("rm -rf '{root_slash}/target'"), &root).is_none());
    }

    #[test]
    fn detects_mkfs_variants_but_not_mentions_in_other_commands() {
        for command in [
            "mkfs /dev/sdb1",
            "mkfs.ext4 /dev/sdb1",
            "sudo mke2fs /dev/sdc",
        ] {
            assert_eq!(assert_detected(command).rule, "mkfs");
        }
        for command in ["echo mkfs /dev/sdb1", "ls mkfs.ext4"] {
            assert_allowed(command);
        }
    }

    #[test]
    fn detects_dd_writes_to_devices_but_allows_regular_files_and_safe_devices() {
        for command in [
            "dd if=/dev/zero of=/dev/sda bs=1M",
            "sudo dd if=image.iso of=/dev/nvme0n1",
            "dd of=/dev/disk2 if=image.img",
        ] {
            assert_eq!(assert_detected(command).rule, "dd_block_device");
        }
        for command in [
            "dd if=/dev/zero of=image.img bs=1M count=1",
            "dd if=/dev/zero of=/dev/null bs=1M count=1",
            "dd if=in of=/dev/zero",
            "echo dd of=/dev/sda",
        ] {
            assert_allowed(command);
        }
    }

    #[test]
    fn detects_force_push_variants() {
        for command in [
            "git push --force",
            "git push origin main -f",
            "git push -uf origin main",
            "git push origin main --force-with-lease",
            "git -C repo push --force origin main",
            "echo ok && git push --force",
        ] {
            assert_eq!(assert_detected(command).rule, "git_push_force");
        }
        for command in [
            "git push origin main",
            "git push -u origin feature",
            "git push --follow-tags",
            "git status",
            "echo git push --force",
        ] {
            assert_allowed(command);
        }
    }
}
