use agent_protocol::{
    CompletionStatus, DiffLineKind, DiffRequestId, DiffScope, FileChangeStatus, HostCommand,
    HostEvent, RequestId, SubmitMode,
};
use fulcrum_host::config::{AgentConfig, RuntimeConfig, ToolsConfig};
use fulcrum_host::host::{HostHandle, HostSettings, spawn_host};
use fulcrum_host::model::{ModelClient, ModelClientOptions, ModelTimeouts, RetryPolicy};
use fulcrum_host::redact::SecretString;
use fulcrum_host::tracker::{FileTracker, TrackerError};
use serde_json::{Value, json};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const ENDPOINT: &str = "/v1/chat/completions";
const EVENT_TIMEOUT: Duration = Duration::from_secs(10);

fn git(root: &Path, args: &[&str]) -> String {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .expect("run git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).into_owned()
}

fn init_repo(root: &Path) {
    fs::create_dir_all(root).expect("create repo root");
    git(root, &["init", "-q"]);
    git(root, &["config", "user.email", "test@example.com"]);
    git(root, &["config", "user.name", "Test User"]);
    git(root, &["config", "core.autocrlf", "false"]);
}

fn commit_all(root: &Path, message: &str) {
    git(root, &["add", "-A"]);
    git(root, &["commit", "-qm", message]);
}

fn write_file(root: &Path, relative: &str, content: &[u8]) {
    let path = root.join(relative);
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, content).expect("write fixture");
}

fn object_files(root: &Path) -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out);
            } else {
                out.push(path);
            }
        }
    }
    let mut out = Vec::new();
    walk(&root.join(".git").join("objects"), &mut out);
    out.sort();
    out
}

#[test]
fn git_tracker_tracks_session_changes_without_touching_user_state() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("repo");
    init_repo(&root);
    write_file(&root, "a.txt", b"one\ntwo\n");
    write_file(&root, "keep.txt", b"same\n");
    commit_all(&root, "initial");
    // Pre-existing unstaged and staged changes must be part of the baseline.
    write_file(&root, "keep.txt", b"same\nuser change\n");
    write_file(&root, "staged.txt", b"staged\n");
    git(&root, &["add", "staged.txt"]);
    let staged_before = git(&root, &["diff", "--cached", "--name-only"]);
    let objects_before = object_files(&root);

    let mut tracker = FileTracker::new(&root).expect("tracker");
    assert_eq!(tracker.refresh().expect("refresh"), None);
    tracker.begin_turn().expect("begin turn");

    write_file(&root, "a.txt", b"one\nchanged\nthree\n");
    write_file(&root, "new.txt", b"new\n");
    fs::remove_file(root.join("keep.txt")).expect("remove keep");
    // Pre-existing staged file was not changed by this session.
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        staged_before
    );

    let changes = tracker.refresh().expect("refresh").expect("changes");
    assert_eq!(
        changes
            .iter()
            .map(|change| (
                change.path.as_str(),
                change.status,
                change.added_lines,
                change.removed_lines
            ))
            .collect::<Vec<_>>(),
        vec![
            ("a.txt", FileChangeStatus::Modified, 2, 1),
            ("keep.txt", FileChangeStatus::Deleted, 0, 2),
            ("new.txt", FileChangeStatus::Added, 1, 0),
        ]
    );
    assert_eq!(tracker.refresh().expect("refresh"), None);

    let modified = tracker
        .diff(DiffScope::SessionBaseline, Some("a.txt"))
        .expect("diff a.txt");
    assert_eq!(modified.status, FileChangeStatus::Modified);
    assert_eq!(modified.added_lines, 2);
    assert_eq!(modified.removed_lines, 1);
    assert!(!modified.binary && !modified.too_large);
    assert_eq!(modified.hunks.len(), 1);
    assert_eq!(modified.hunks[0].header, "@@ -1,2 +1,3 @@");
    let kinds: Vec<(DiffLineKind, Option<u32>, Option<u32>, &str)> = modified.hunks[0]
        .lines
        .iter()
        .map(|line| {
            (
                line.kind,
                line.old_line,
                line.new_line,
                line.content.as_str(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            (DiffLineKind::Context, Some(1), Some(1), "one"),
            (DiffLineKind::Removed, Some(2), None, "two"),
            (DiffLineKind::Added, None, Some(2), "changed"),
            (DiffLineKind::Added, None, Some(3), "three"),
        ]
    );

    let added = tracker
        .diff(DiffScope::SessionBaseline, Some("new.txt"))
        .expect("diff new.txt");
    assert_eq!(added.status, FileChangeStatus::Added);
    assert_eq!(added.added_lines, 1);
    assert_eq!(added.hunks[0].old_start, 0);
    assert_eq!(added.hunks[0].old_lines, 0);
    let deleted = tracker
        .diff(DiffScope::SessionBaseline, Some("keep.txt"))
        .expect("diff keep.txt");
    assert_eq!(deleted.status, FileChangeStatus::Deleted);
    assert_eq!(deleted.removed_lines, 2);
    assert!(matches!(
        tracker.diff(DiffScope::SessionBaseline, Some("missing.txt")),
        Err(TrackerError::FileNotFound(_))
    ));

    // LastTurn compares against the turn start, while SessionBaseline keeps the session start.
    tracker.begin_turn().expect("second turn baseline");
    write_file(&root, "new.txt", b"new\nmore\n");
    let last_turn = tracker
        .diff(DiffScope::LastTurn, Some("new.txt"))
        .expect("last turn diff");
    assert_eq!(last_turn.added_lines, 1);
    let session = tracker
        .diff(DiffScope::SessionBaseline, Some("new.txt"))
        .expect("session diff");
    assert_eq!(session.added_lines, 2);

    drop(tracker);
    assert_eq!(
        git(&root, &["diff", "--cached", "--name-only"]),
        staged_before
    );
    assert_eq!(object_files(&root), objects_before);
}

#[test]
fn git_tracker_handles_rename_filters_binary_and_large_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("repo");
    init_repo(&root);
    write_file(&root, ".gitignore", b"ignored/\n*.log\n");
    write_file(&root, "old.txt", b"renamed content\n");
    commit_all(&root, "initial");
    let mut tracker = FileTracker::new(&root).expect("tracker");

    write_file(&root, "ignored/skip.txt", b"skip\n");
    write_file(&root, "debug.log", b"skip\n");
    write_file(&root, "node_modules/pkg/index.js", b"skip\n");
    write_file(&root, "target/debug/out", b"skip\n");
    write_file(&root, "build/generated.txt", b"skip\n");
    fs::rename(root.join("old.txt"), root.join("new.txt")).expect("rename");
    write_file(&root, "bin.dat", b"abc\x00def");
    let large = "a\n".repeat(600_000);
    write_file(&root, "big.txt", large.as_bytes());
    let many_lines = "x\n".repeat(20_001);
    write_file(&root, "lines.txt", many_lines.as_bytes());

    let changes = tracker.refresh().expect("refresh").expect("changes");
    let paths: Vec<&str> = changes.iter().map(|change| change.path.as_str()).collect();
    assert_eq!(paths, vec!["big.txt", "bin.dat", "lines.txt", "new.txt"]);
    let renamed = changes
        .iter()
        .find(|change| change.path == "new.txt")
        .expect("rename entry");
    assert_eq!(renamed.status, FileChangeStatus::Modified);
    assert_eq!(renamed.added_lines, 0);
    assert_eq!(renamed.removed_lines, 0);

    let rename_diff = tracker
        .diff(DiffScope::SessionBaseline, Some("new.txt"))
        .expect("rename diff");
    assert_eq!(rename_diff.old_path.as_deref(), Some("old.txt"));
    assert_eq!(rename_diff.status, FileChangeStatus::Modified);
    assert!(rename_diff.hunks.is_empty());
    // The old path can also be used to request the same diff.
    let via_old = tracker
        .diff(DiffScope::SessionBaseline, Some("old.txt"))
        .expect("rename diff by old path");
    assert_eq!(via_old.path, "new.txt");

    let binary = tracker
        .diff(DiffScope::SessionBaseline, Some("bin.dat"))
        .expect("binary diff");
    assert!(binary.binary);
    assert!(!binary.too_large);
    assert!(binary.hunks.is_empty());
    assert!(
        binary
            .notice
            .as_deref()
            .is_some_and(|notice| notice.contains("binary"))
    );

    let big = tracker
        .diff(DiffScope::SessionBaseline, Some("big.txt"))
        .expect("large diff");
    assert!(big.too_large);
    assert!(big.hunks.is_empty());
    assert!(
        big.notice
            .as_deref()
            .is_some_and(|notice| notice.contains("large file"))
    );

    let lines = tracker
        .diff(DiffScope::SessionBaseline, Some("lines.txt"))
        .expect("many lines diff");
    assert!(lines.too_large);
    assert!(lines.hunks.is_empty());
    assert_eq!(lines.added_lines, 20_001);
}

#[test]
fn plain_tracker_tracks_changes_ignores_mtime_only_and_resets() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_file(&root, "a.txt", b"one\ntwo\n");
    write_file(&root, "keep.txt", b"same\n");
    write_file(&root, "node_modules/pkg/index.js", b"skip\n");
    let mut tracker = FileTracker::new(&root).expect("tracker");
    assert_eq!(tracker.refresh().expect("refresh"), None);

    tracker.begin_turn().expect("begin turn");
    write_file(&root, "a.txt", b"one\nchanged\nthree\n");
    write_file(&root, "new.txt", b"new\n");
    fs::remove_file(root.join("keep.txt")).expect("remove");
    write_file(&root, "bin.dat", b"abc\x00def");
    write_file(&root, "node_modules/pkg/other.js", b"skip\n");

    let changes = tracker.refresh().expect("refresh").expect("changes");
    assert_eq!(
        changes
            .iter()
            .map(|change| (
                change.path.as_str(),
                change.status,
                change.added_lines,
                change.removed_lines
            ))
            .collect::<Vec<_>>(),
        vec![
            ("a.txt", FileChangeStatus::Modified, 2, 1),
            ("bin.dat", FileChangeStatus::Added, 0, 0),
            ("keep.txt", FileChangeStatus::Deleted, 0, 1),
            ("new.txt", FileChangeStatus::Added, 1, 0),
        ]
    );

    let diff = tracker
        .diff(DiffScope::SessionBaseline, Some("a.txt"))
        .expect("plain diff");
    assert_eq!(diff.added_lines, 2);
    assert_eq!(diff.removed_lines, 1);
    assert_eq!(diff.hunks[0].header, "@@ -1,2 +1,3 @@");
    let deleted = tracker
        .diff(DiffScope::SessionBaseline, Some("keep.txt"))
        .expect("deleted diff");
    assert_eq!(deleted.status, FileChangeStatus::Deleted);
    assert_eq!(deleted.removed_lines, 1);
    let binary = tracker
        .diff(DiffScope::SessionBaseline, Some("bin.dat"))
        .expect("binary diff");
    assert!(binary.binary);
    assert!(binary.hunks.is_empty());

    // Rewriting the same content updates mtime but not the content hash.
    std::thread::sleep(Duration::from_millis(20));
    write_file(&root, "a.txt", b"one\nchanged\nthree\n");
    assert_eq!(tracker.refresh().expect("refresh"), None);

    tracker.begin_turn().expect("second turn");
    write_file(&root, "new.txt", b"new\nmore\n");
    let last_turn = tracker
        .diff(DiffScope::LastTurn, Some("new.txt"))
        .expect("last turn diff");
    assert_eq!(last_turn.added_lines, 1);
    let session = tracker
        .diff(DiffScope::SessionBaseline, Some("new.txt"))
        .expect("session diff");
    assert_eq!(session.added_lines, 2);

    tracker.reset_session().expect("reset");
    assert_eq!(tracker.refresh().expect("refresh"), None);
    assert!(matches!(
        tracker.diff(DiffScope::LastTurn, Some("new.txt")),
        Err(TrackerError::NoBaseline)
    ));
    assert!(matches!(
        tracker.diff(DiffScope::SessionBaseline, None),
        Err(TrackerError::NoChanges)
    ));
}

#[test]
fn plain_tracker_handles_deleted_project_root_without_crashing() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_file(&root, "a.txt", b"one\ntwo\n");
    let mut tracker = FileTracker::new(&root).expect("tracker");
    fs::remove_dir_all(&root).expect("delete project root");
    let changes = tracker.refresh().expect("refresh").expect("changes");
    assert_eq!(changes.len(), 1);
    assert_eq!(changes[0].path, "a.txt");
    assert_eq!(changes[0].status, FileChangeStatus::Deleted);
    let diff = tracker
        .diff(DiffScope::SessionBaseline, Some("a.txt"))
        .expect("deleted diff");
    assert_eq!(diff.status, FileChangeStatus::Deleted);
    assert_eq!(diff.removed_lines, 2);
}

fn tools_config() -> ToolsConfig {
    ToolsConfig {
        search_limit: 100,
        search_timeout_seconds: 30,
        read_max_lines: 2_000,
        read_max_bytes: 51_200,
        read_max_line_chars: 2_000,
    }
}

fn runtime_config() -> RuntimeConfig {
    RuntimeConfig {
        bash_path: String::new(),
        default_timeout_seconds: 10,
        max_timeout_seconds: 20,
        max_capture_bytes: 1_048_576,
        max_model_output_bytes: 65_536,
    }
}

fn settings(server: &MockServer, root: &Path) -> HostSettings {
    let client = ModelClient::new(
        &format!("{}/v1", server.uri()),
        SecretString::new("sk-test-secret-key"),
        "test-model",
        ModelClientOptions {
            timeouts: ModelTimeouts {
                connect: Duration::from_secs(2),
                idle: Duration::from_secs(2),
            },
            retry: RetryPolicy {
                max_retries: 0,
                base_delay: Duration::from_millis(1),
            },
        },
    )
    .expect("model client");
    HostSettings {
        project_root: root.to_path_buf(),
        version: "0.1.0-test".to_owned(),
        model_name: "test-model".to_owned(),
        context_window: 128_000,
        model_client: Arc::new(client),
        agent: AgentConfig { max_iterations: 5 },
        runtime: runtime_config(),
        tools: tools_config(),
    }
}

fn text_sse(text: &str) -> String {
    let chunks = vec![
        json!({"choices": [{"index": 0, "delta": {"content": text}, "finish_reason": null}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]}),
    ];
    sse_from_chunks(&chunks)
}

fn tool_call_sse(calls: &[(&str, &str, &str)]) -> String {
    let tool_calls: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, (id, name, arguments))| {
            json!({
                "index": index,
                "id": id,
                "type": "function",
                "function": {"name": name, "arguments": arguments}
            })
        })
        .collect();
    let chunks = vec![
        json!({"choices": [{"index": 0, "delta": {"tool_calls": tool_calls}, "finish_reason": null}]}),
        json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "tool_calls"}]}),
    ];
    sse_from_chunks(&chunks)
}

fn sse_from_chunks(chunks: &[Value]) -> String {
    let mut body = String::new();
    for chunk in chunks {
        body.push_str("data: ");
        body.push_str(&chunk.to_string());
        body.push_str("\n\n");
    }
    body.push_str("data: [DONE]\n\n");
    body
}

fn sse_response(body: String) -> ResponseTemplate {
    ResponseTemplate::new(200)
        .insert_header("content-type", "text/event-stream")
        .set_body_string(body)
}

async fn mount_sse_script(server: &MockServer, bodies: Vec<String>) {
    for (index, body) in bodies.into_iter().enumerate() {
        Mock::given(method("POST"))
            .and(path(ENDPOINT))
            .respond_with(sse_response(body))
            .up_to_n_times(1)
            .with_priority((index + 1) as u8)
            .mount(server)
            .await;
    }
}

async fn start_host(settings: HostSettings) -> HostHandle {
    let mut host = spawn_host(settings);
    let first = tokio::time::timeout(EVENT_TIMEOUT, host.recv())
        .await
        .expect("host ready timeout")
        .expect("host ready event");
    assert!(matches!(first, HostEvent::HostReady { .. }), "{first:?}");
    host
}

async fn wait_for(
    host: &mut HostHandle,
    events: &mut Vec<HostEvent>,
    predicate: impl Fn(&HostEvent) -> bool,
) -> HostEvent {
    let deadline = Instant::now() + EVENT_TIMEOUT;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        assert!(
            !remaining.is_zero(),
            "timed out waiting for event; got {events:?}"
        );
        let event = tokio::time::timeout(remaining, host.recv())
            .await
            .expect("timed out waiting for event")
            .expect("host closed before expected event");
        let matched = predicate(&event);
        events.push(event.clone());
        if matched {
            return event;
        }
    }
}

#[tokio::test]
async fn host_reports_tracker_failure_and_stays_responsive_when_project_is_deleted() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("first")).set_delay(Duration::from_millis(500)))
        .up_to_n_times(1)
        .with_priority(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(ENDPOINT))
        .respond_with(sse_response(text_sse("second")))
        .with_priority(2)
        .mount(&server)
        .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("repo");
    init_repo(&root);
    write_file(&root, "a.txt", b"a\n");
    commit_all(&root, "initial");
    let mut host = start_host(settings(&server, &root)).await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-1"),
        text: "first".to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .expect("submit");
    let mut events = Vec::new();
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::TurnStarted { .. })
    })
    .await;
    fs::remove_dir_all(&root).expect("delete project root");
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::Completed { .. })
    })
    .await;
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::Error { error } if error.message.contains("file tracker refresh failed"))
    })
    .await;

    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-2"),
        text: "second".to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .expect("submit second");
    let completed = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::Completed { .. })
    })
    .await;
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    ));
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn host_refreshes_changes_and_serves_diffs_and_reset() {
    let server = MockServer::start().await;
    mount_sse_script(
        &server,
        vec![
            tool_call_sse(&[(
                "call_write",
                "write",
                "{\"path\":\"out.txt\",\"content\":\"hello\\n\"}",
            )]),
            text_sse("written"),
        ],
    )
    .await;
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    fs::create_dir_all(&root).expect("project dir");
    let mut host = start_host(settings(&server, &root)).await;
    host.send(HostCommand::SubmitInput {
        request_id: RequestId::from("req-1"),
        text: "write out.txt".to_owned(),
        mode: SubmitMode::SendOrSteer,
    })
    .await
    .expect("submit");

    let mut events = Vec::new();
    let completed = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::Completed { .. })
    })
    .await;
    assert!(matches!(
        completed,
        HostEvent::Completed {
            status: CompletionStatus::Completed,
            ..
        }
    ));
    let changes_event = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::FileChangesUpdated { .. })
    })
    .await;
    let HostEvent::FileChangesUpdated { files } = changes_event else {
        unreachable!()
    };
    assert_eq!(files.len(), 1);
    assert_eq!(files[0].path, "out.txt");
    assert_eq!(files[0].status, FileChangeStatus::Added);
    assert_eq!(files[0].added_lines, 1);

    host.send(HostCommand::RequestDiff {
        request_id: DiffRequestId::from("diff-1"),
        scope: DiffScope::SessionBaseline,
        file: Some("out.txt".to_owned()),
    })
    .await
    .expect("request diff");
    let diff_event = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::FileDiffReady { .. })
    })
    .await;
    let HostEvent::FileDiffReady { request_id, diff } = diff_event else {
        unreachable!()
    };
    assert_eq!(request_id.as_str(), "diff-1");
    assert_eq!(diff.path, "out.txt");
    assert_eq!(diff.added_lines, 1);
    assert!(!diff.hunks.is_empty());

    host.send(HostCommand::RequestDiff {
        request_id: DiffRequestId::from("diff-missing"),
        scope: DiffScope::LastTurn,
        file: Some("missing.txt".to_owned()),
    })
    .await
    .expect("request missing diff");
    let failed = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::FileDiffFailed { .. })
    })
    .await;
    assert!(matches!(
        failed,
        HostEvent::FileDiffFailed { error, .. }
            if error.message.contains("file not found")
    ));

    host.send(HostCommand::NewSession {
        request_id: RequestId::from("reset-1"),
    })
    .await
    .expect("new session");
    wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::SessionReset { .. })
    })
    .await;
    wait_for(
        &mut host,
        &mut events,
        |event| matches!(event, HostEvent::FileChangesUpdated { files } if files.is_empty()),
    )
    .await;

    host.send(HostCommand::RequestDiff {
        request_id: DiffRequestId::from("diff-empty"),
        scope: DiffScope::SessionBaseline,
        file: None,
    })
    .await
    .expect("request empty diff");
    let failed = wait_for(&mut host, &mut events, |event| {
        matches!(event, HostEvent::FileDiffFailed { .. })
    })
    .await;
    assert!(matches!(
        failed,
        HostEvent::FileDiffFailed { error, .. } if error.message.contains("no changes")
    ));
    assert!(host.shutdown().await.is_ok());
}
