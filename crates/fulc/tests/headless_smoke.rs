use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const BIN: &str = env!("CARGO_BIN_EXE_fulc-headless");

fn config_text(file_api_key: &str, context_window: u32) -> String {
    format!(
        r#"[model]
base_url = "https://api.example.com/v1"
api_key = "{file_api_key}"
model = "test-model"
context_window = {context_window}

[agent]
max_iterations = 30

[ui]
theme = "opencode"
"#
    )
}

fn write_project_config(root: &Path, contents: &str) {
    fs::create_dir_all(root).expect("create project root");
    fs::write(root.join("fulcrum.toml"), contents).expect("write config");
}

fn run_fulc(
    args: &[&str],
    current_dir: Option<&Path>,
    env_api_key: Option<&str>,
    stdin: &str,
) -> Output {
    let log_dir = tempfile::tempdir().expect("log tempdir");
    let mut command = Command::new(BIN);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .env_remove("FULCRUM_API_KEY")
        .env_remove("RUST_LOG")
        .env("FULCRUM_LOG_DIR", log_dir.path());
    if let Some(dir) = current_dir {
        command.current_dir(dir);
    }
    if let Some(key) = env_api_key {
        command.env("FULCRUM_API_KEY", key);
    }

    let mut child = command.spawn().expect("spawn fulc-headless");
    if let Some(mut pipe) = child.stdin.take() {
        let _ = pipe.write_all(stdin.as_bytes());
    }
    child.wait_with_output().expect("wait for fulc-headless")
}

fn stdout(output: &Output) -> String {
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

fn friendly_canonical(path: &Path) -> String {
    let text = path
        .canonicalize()
        .expect("canonicalize temp dir")
        .display()
        .to_string();
    text.strip_prefix(r"\\?\").unwrap_or(&text).to_owned()
}

#[test]
fn starts_prints_safe_summary_and_exits_on_quit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root: PathBuf = temp.path().join("project");
    let file_key = "file-secret-key-123";
    let env_key = "env-secret-key-456";
    write_project_config(&root, &config_text(file_key, 128_000));

    let output = run_fulc(
        &["--cwd", root.to_str().expect("utf-8 path")],
        None,
        Some(env_key),
        "quit\n",
    );
    let out = stdout(&output);
    let err = stderr(&output);

    assert!(output.status.success(), "stderr: {err}");
    assert!(out.contains("host_ready"), "stdout: {out}");
    assert!(out.contains("version: 0.1.0"), "stdout: {out}");
    assert!(out.contains("model: test-model"), "stdout: {out}");
    assert!(out.contains("context_window: 128000"), "stdout: {out}");
    assert!(
        out.contains(&format!("cwd: {}", friendly_canonical(&root))),
        "stdout: {out}"
    );
    assert!(out.contains("(project)"), "stdout: {out}");
    assert!(!out.contains(file_key), "file key leaked to stdout");
    assert!(!out.contains(env_key), "env key leaked to stdout");
    assert!(!err.contains(file_key), "file key leaked to stderr");
    assert!(!err.contains(env_key), "env key leaked to stderr");
}

#[test]
fn exits_cleanly_on_stdin_eof() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_project_config(&root, &config_text("", 64_000));

    let output = run_fulc(
        &["--cwd", root.to_str().expect("utf-8 path")],
        None,
        Some("sk-eof-test-key"),
        "",
    );
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(stdout(&output).contains("host_ready"));
}

#[test]
fn invalid_git_bash_fails_preflight_before_ready() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let mut contents = config_text("", 64_000);
    let missing_bash = temp
        .path()
        .join("missing-bash.exe")
        .to_string_lossy()
        .replace('\\', "/");
    contents.push_str(&format!("\n[runtime]\nbash_path = \"{missing_bash}\"\n"));
    write_project_config(&root, &contents);

    let output = run_fulc(
        &["--cwd", root.to_str().expect("utf-8 path")],
        None,
        Some("sk-preflight-test-key"),
        "quit\n",
    );
    let out = stdout(&output);
    let err = stderr(&output);
    assert!(!output.status.success());
    assert!(!out.contains("host_ready"), "stdout: {out}");
    assert!(err.contains("Git Bash preflight failed"), "stderr: {err}");
    assert!(err.contains("not a valid Git Bash"), "stderr: {err}");
}

#[test]
fn relative_cwd_is_resolved_against_the_invocation_directory() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("nested").join("project");
    write_project_config(&root, &config_text("", 64_000));

    let output = run_fulc(
        &["--cwd", "nested/project"],
        Some(temp.path()),
        Some("sk-relative-cwd-key"),
        "quit\n",
    );
    let out = stdout(&output);
    assert!(output.status.success(), "stderr: {}", stderr(&output));
    assert!(out.contains("host_ready"), "stdout: {out}");
    assert!(out.contains(&friendly_canonical(&root)), "stdout: {out}");
}

#[test]
fn invalid_config_fails_before_ready_and_never_prints_keys() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let file_key = "file-secret-key-789";
    let env_key = "env-secret-key-abc";
    write_project_config(&root, &config_text(file_key, 0));

    let output = run_fulc(
        &["--cwd", root.to_str().expect("utf-8 path")],
        None,
        Some(env_key),
        "quit\n",
    );
    let out = stdout(&output);
    let err = stderr(&output);

    assert!(!output.status.success());
    assert!(!out.contains("host_ready"), "stdout: {out}");
    assert!(err.contains("model.context_window"), "stderr: {err}");
    assert!(!err.contains(file_key), "file key leaked to stderr");
    assert!(!err.contains(env_key), "env key leaked to stderr");
}

#[test]
fn missing_api_key_fails_before_ready() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_project_config(&root, &config_text("", 64_000));

    let output = run_fulc(
        &["--cwd", root.to_str().expect("utf-8 path")],
        None,
        None,
        "quit\n",
    );
    let err = stderr(&output);

    assert!(!output.status.success());
    assert!(!stdout(&output).contains("host_ready"));
    assert!(err.contains("model.api_key"), "stderr: {err}");
    assert!(err.contains("FULCRUM_API_KEY"), "stderr: {err}");
}

#[test]
fn missing_explicit_config_and_invalid_cwd_fail_before_ready() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_project_config(&root, &config_text("", 64_000));
    let root_arg = root.to_str().expect("utf-8 path");

    let missing_config = run_fulc(
        &["--cwd", root_arg, "--config", "does-not-exist.toml"],
        None,
        Some("sk-missing-config-key"),
        "quit\n",
    );
    assert!(!missing_config.status.success());
    assert!(!stdout(&missing_config).contains("host_ready"));
    assert!(
        stderr(&missing_config).contains("config file not found"),
        "stderr: {}",
        stderr(&missing_config)
    );

    let missing_cwd = run_fulc(
        &["--cwd", "does-not-exist-dir"],
        Some(temp.path()),
        Some("sk-missing-cwd-key"),
        "quit\n",
    );
    assert!(!missing_cwd.status.success());
    assert!(!stdout(&missing_cwd).contains("host_ready"));
    assert!(
        stderr(&missing_cwd).contains("project root does not exist"),
        "stderr: {}",
        stderr(&missing_cwd)
    );
}

#[test]
fn help_version_and_usage_errors_need_no_configuration() {
    let help = run_fulc(&["--help"], None, None, "");
    assert!(help.status.success());
    assert!(stdout(&help).contains("Usage: fulc-headless"));
    assert!(stderr(&help).is_empty());

    let version = run_fulc(&["--version"], None, None, "");
    assert!(version.status.success());
    assert_eq!(stdout(&version).trim(), "fulc-headless 0.1.0");

    let bad = run_fulc(&["--bogus"], None, None, "");
    assert_eq!(bad.status.code(), Some(2));
    assert!(stderr(&bad).contains("unexpected argument: --bogus"));
    assert!(stderr(&bad).contains("Usage: fulc-headless"));
}
