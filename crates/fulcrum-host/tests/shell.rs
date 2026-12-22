use fulcrum_host::config::{RuntimeConfig, ToolsConfig};
use fulcrum_host::tools::{
    ApprovalHandler, ApprovalOutcome, ApprovalPrompt, ToolContext, ToolRegistry, ToolResult,
    ToolStatus,
};
use serde_json::{Value, json};
use std::future::Future;
use std::path::Path;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio_util::sync::CancellationToken;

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

fn context(root: &Path, runtime: &RuntimeConfig) -> ToolContext {
    ToolContext::new(
        root.to_path_buf(),
        tools_config(),
        runtime.max_model_output_bytes,
        CancellationToken::new(),
    )
    .with_runtime(runtime.clone())
}

fn context_with_cancel(
    root: &Path,
    runtime: &RuntimeConfig,
    cancel: CancellationToken,
) -> ToolContext {
    ToolContext::new(
        root.to_path_buf(),
        tools_config(),
        runtime.max_model_output_bytes,
        cancel,
    )
    .with_runtime(runtime.clone())
}

async fn run(ctx: &ToolContext, arguments: Value) -> ToolResult {
    ToolRegistry::new().execute("shell", arguments, ctx).await
}

fn parse(result: &ToolResult) -> Value {
    serde_json::from_str(&result.content)
        .unwrap_or_else(|error| panic!("result is not JSON: {error}: {}", result.content))
}

fn write_file(path: &Path, content: &str) {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).expect("create parent");
    }
    std::fs::write(path, content).expect("write file");
}

struct RecordingApproval {
    outcome: ApprovalOutcome,
    prompts: Mutex<Vec<ApprovalPrompt>>,
}

impl RecordingApproval {
    fn new(outcome: ApprovalOutcome) -> Arc<Self> {
        Arc::new(Self {
            outcome,
            prompts: Mutex::new(Vec::new()),
        })
    }

    fn prompts(&self) -> Vec<ApprovalPrompt> {
        self.prompts.lock().expect("prompts lock").clone()
    }
}

impl ApprovalHandler for RecordingApproval {
    fn request_approval<'a>(
        &'a self,
        prompt: ApprovalPrompt,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>> {
        self.prompts.lock().expect("prompts lock").push(prompt);
        let outcome = self.outcome;
        Box::pin(async move { outcome })
    }
}

struct PendingApproval;

impl ApprovalHandler for PendingApproval {
    fn request_approval<'a>(
        &'a self,
        _prompt: ApprovalPrompt,
    ) -> Pin<Box<dyn Future<Output = ApprovalOutcome> + Send + 'a>> {
        Box::pin(std::future::pending())
    }
}

fn disposable_root(temp: &tempfile::TempDir) -> std::path::PathBuf {
    let root = temp.path().join("disposable-project");
    std::fs::create_dir_all(&root).expect("create disposable project");
    std::fs::write(root.join("marker.txt"), "keep me").expect("write marker");
    root
}

fn posix_path(path: &Path) -> String {
    path.to_string_lossy().replace('\\', "/")
}

#[tokio::test]
async fn runs_simple_command_and_returns_structured_json() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    let result = run(
        &ctx,
        json!({"command": "printf 'hello\\n'", "timeout": 5_000}),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);

    let value = parse(&result);
    assert_eq!(value["exitCode"], 0);
    assert_eq!(value["output"], "hello\n");
    assert_eq!(value["timedOut"], false);
    assert_eq!(value["truncated"], false);
    assert!(value["wallTimeSeconds"].as_f64().expect("wall time") >= 0.0);
    assert!(value.get("timeoutClamped").is_none());
    assert!(value.get("error").is_none());
}

#[tokio::test]
async fn workdir_defaults_to_project_root_and_supports_relative_absolute_and_outside_paths() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_file(&root.join("marker.txt"), "root\n");
    write_file(&root.join("sub").join("marker.txt"), "sub\n");
    write_file(&temp.path().join("outside").join("marker.txt"), "outside\n");
    let runtime = runtime_config();
    let ctx = context(&root, &runtime);

    let value = parse(&run(&ctx, json!({"command": "cat marker.txt"})).await);
    assert_eq!(value["output"], "root\n");

    let value = parse(&run(&ctx, json!({"command": "cat marker.txt", "workdir": "sub"})).await);
    assert_eq!(value["output"], "sub\n");

    let outside = temp.path().join("outside");
    let value = parse(
        &run(
            &ctx,
            json!({"command": "cat marker.txt", "workdir": outside.to_str().expect("utf8 path")}),
        )
        .await,
    );
    assert_eq!(value["output"], "outside\n");

    let value = parse(
        &run(
            &ctx,
            json!({"command": "cat marker.txt", "workdir": "../outside"}),
        )
        .await,
    );
    assert_eq!(value["output"], "outside\n");
}

#[tokio::test]
async fn merges_stdout_and_stderr_in_order_and_reports_nonzero_exit_code() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    let result = run(
        &ctx,
        json!({
            "command": "printf 'out1\\n'; printf 'err1\\n' >&2; printf 'out2\\n'; exit 7",
            "timeout": 5_000
        }),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);

    let value = parse(&result);
    assert_eq!(value["exitCode"], 7);
    assert_eq!(value["output"], "out1\nerr1\nout2\n");
    assert_eq!(value["timedOut"], false);
    assert!(value.get("error").is_none());
}

#[tokio::test]
async fn handles_unicode_quotes_and_paths_with_spaces() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_file(&root.join("空 格").join("文件 名.txt"), "你好 世界\n");
    let runtime = runtime_config();
    let ctx = context(root, &runtime);

    let result = run(
        &ctx,
        json!({
            "command": "printf '%s\\n' \"hello world\"; cat \"空 格/文件 名.txt\"",
            "timeout": 5_000
        }),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["exitCode"], 0);
    assert_eq!(value["output"], "hello world\n你好 世界\n");
}

#[tokio::test]
async fn stdin_is_closed_so_cat_and_read_do_not_hang() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    let started = Instant::now();
    let result = run(
        &ctx,
        json!({"command": "cat; read -r line; echo \"read_status=$?\"", "timeout": 5_000}),
    )
    .await;
    assert!(started.elapsed() < Duration::from_secs(4));
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["exitCode"], 0);
    assert_eq!(value["output"], "read_status=1\n");
}

#[tokio::test]
async fn timeout_terminates_command_and_reports_timed_out() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    let started = Instant::now();
    let result = run(
        &ctx,
        json!({"command": "printf 'before\\n'; sleep 10; printf 'after\\n'", "timeout": 250}),
    )
    .await;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(3), "elapsed={elapsed:?}");
    assert_eq!(result.status, ToolStatus::TimedOut, "{}", result.content);

    let value = parse(&result);
    assert_eq!(value["timedOut"], true);
    assert_eq!(value["exitCode"], Value::Null);
    assert_eq!(value["output"], "before\n");
    assert!(value.get("error").is_none(), "{value}");
}

#[tokio::test]
async fn timeout_kills_child_process_tree() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    let result = run(
        &ctx,
        json!({
            "command": "sleep 0.8; echo late > late.txt",
            "timeout": 200
        }),
    )
    .await;
    assert_eq!(result.status, ToolStatus::TimedOut, "{}", result.content);

    tokio::time::sleep(Duration::from_millis(1_200)).await;
    assert!(
        !temp.path().join("late.txt").exists(),
        "timed-out child process tree kept running and wrote late.txt"
    );
}

#[tokio::test]
async fn requested_timeout_is_clamped_to_runtime_maximum_and_flagged() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut runtime = runtime_config();
    runtime.default_timeout_seconds = 1;
    runtime.max_timeout_seconds = 1;
    let ctx = context(temp.path(), &runtime);

    let result = run(&ctx, json!({"command": "printf ok", "timeout": 5_000})).await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["exitCode"], 0);
    assert_eq!(value["timeoutClamped"], true);

    let started = Instant::now();
    let result = run(&ctx, json!({"command": "sleep 5"})).await;
    let elapsed = started.elapsed();
    assert_eq!(result.status, ToolStatus::TimedOut, "{}", result.content);
    assert!(elapsed >= Duration::from_millis(800), "elapsed={elapsed:?}");
    assert!(elapsed < Duration::from_secs(3), "elapsed={elapsed:?}");
    let value = parse(&result);
    assert_eq!(value["timedOut"], true);
    assert!(value.get("timeoutClamped").is_none());
}

#[tokio::test]
async fn cancel_terminates_running_command_promptly() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let cancel = CancellationToken::new();
    let ctx = context_with_cancel(temp.path(), &runtime, cancel.clone());

    let cancel_later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(150)).await;
        cancel_later.cancel();
    });

    let started = Instant::now();
    let result = run(
        &ctx,
        json!({"command": "printf 'start\\n'; sleep 10", "timeout": 10_000}),
    )
    .await;
    let elapsed = started.elapsed();
    assert!(elapsed < Duration::from_secs(2), "elapsed={elapsed:?}");
    assert_eq!(result.status, ToolStatus::Cancelled, "{}", result.content);

    let value = parse(&result);
    assert_eq!(value["exitCode"], Value::Null);
    assert_eq!(value["timedOut"], false);
    assert_eq!(value["error"], "cancelled");
}

#[tokio::test]
async fn repeated_cancellation_leaves_no_lingering_child_processes() {
    for iteration in 0..3 {
        let temp = tempfile::tempdir().expect("tempdir");
        let runtime = runtime_config();
        let cancel = CancellationToken::new();
        let ctx = context_with_cancel(temp.path(), &runtime, cancel.clone());
        let cancel_later = cancel.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(120)).await;
            cancel_later.cancel();
        });
        let started = Instant::now();
        let result = run(
            &ctx,
            json!({
                "command": "sleep 0.7; echo late > late.txt",
                "timeout": 10_000
            }),
        )
        .await;
        let elapsed = started.elapsed();
        assert!(
            elapsed < Duration::from_secs(2),
            "iteration {iteration} elapsed={elapsed:?}"
        );
        assert_eq!(
            result.status,
            ToolStatus::Cancelled,
            "iteration {iteration}: {}",
            result.content
        );
        tokio::time::sleep(Duration::from_millis(800)).await;
        assert!(
            !temp.path().join("late.txt").exists(),
            "iteration {iteration}: cancelled process tree kept running"
        );
    }
}

#[tokio::test]
async fn large_output_is_drained_and_truncated_to_the_model_limit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut runtime = runtime_config();
    runtime.max_model_output_bytes = 1_024;
    let ctx = context(temp.path(), &runtime);

    let result = run(
        &ctx,
        json!({
            "command": "i=1; while [ $i -le 5000 ]; do echo \"line-$i-abcdefghijklmnopqrstuvwxyz\"; i=$((i+1)); done",
            "timeout": 10_000
        }),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);
    assert!(
        result.content.len() <= 1_024,
        "len={}",
        result.content.len()
    );

    let value = parse(&result);
    assert_eq!(value["exitCode"], 0);
    assert_eq!(value["truncated"], true);
    let output = value["output"].as_str().expect("output text");
    assert!(output.starts_with("line-1-"), "{output}");
    assert!(output.contains("bytes omitted"), "{output}");
}

#[tokio::test]
async fn capture_limit_discards_excess_output_while_draining_the_pipe() {
    let temp = tempfile::tempdir().expect("tempdir");
    let mut runtime = runtime_config();
    runtime.max_capture_bytes = 256;
    let ctx = context(temp.path(), &runtime);

    let result = run(
        &ctx,
        json!({
            "command": "i=1; while [ $i -le 5000 ]; do echo \"big-line-$i-abcdefghijklmnopqrstuvwxyz\"; i=$((i+1)); done; echo finished",
            "timeout": 10_000
        }),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);

    let value = parse(&result);
    assert_eq!(value["exitCode"], 0);
    assert_eq!(value["truncated"], true);
    let output = value["output"].as_str().expect("output text");
    assert!(output.len() <= 256, "len={}", output.len());
    assert!(output.starts_with("big-line-1-"), "{output}");
    assert!(
        !output.contains("finished"),
        "output beyond capture limit must be dropped"
    );
}

#[tokio::test]
async fn invalid_workdir_and_invalid_git_bash_return_structured_errors() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    let result = run(
        &ctx,
        json!({"command": "echo hi", "workdir": "missing-dir"}),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Error, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["exitCode"], Value::Null);
    assert!(
        value["error"]
            .as_str()
            .is_some_and(|error| error.contains("invalid workdir")),
        "{value}"
    );

    let mut bad_runtime = runtime_config();
    bad_runtime.bash_path = temp
        .path()
        .join("missing-bash.exe")
        .to_str()
        .expect("utf8 path")
        .to_owned();
    let bad_ctx = context(temp.path(), &bad_runtime);
    let result = run(&bad_ctx, json!({"command": "echo hi"})).await;
    assert_eq!(result.status, ToolStatus::Error, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["exitCode"], Value::Null);
    let error = value["error"].as_str().expect("error text");
    assert!(error.contains("failed to locate Git Bash"), "{error}");
    assert!(error.contains("runtime.bash_path"), "{error}");
}

#[tokio::test]
async fn shell_rejects_invalid_arguments_as_tool_errors() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let ctx = context(temp.path(), &runtime);

    for arguments in [
        json!({"command": ""}),
        json!({"command": "   "}),
        json!({"command": "echo hi", "timeout": 0}),
        json!({"command": "echo hi", "timeout": -1}),
        json!({"command": "echo hi", "timeout": "soon"}),
        json!({"command": "echo hi", "workdir": ""}),
        json!({"command": "echo hi", "background": true}),
        json!({"workdir": "."}),
    ] {
        let result = run(&ctx, arguments.clone()).await;
        assert_eq!(
            result.status,
            ToolStatus::Error,
            "{arguments}: {}",
            result.content
        );
        assert!(
            result
                .content
                .starts_with("invalid arguments for tool \"shell\""),
            "{arguments}: {}",
            result.content
        );
    }
}

#[tokio::test]
async fn destructive_command_without_handler_is_denied_and_not_executed() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = disposable_root(&temp);
    let runtime = runtime_config();
    let ctx = context(&root, &runtime);
    let command = format!("rm -rf '{}'", posix_path(&root));

    let result = run(&ctx, json!({"command": command, "timeout": 5_000})).await;
    assert_eq!(result.status, ToolStatus::Error, "{}", result.content);
    assert!(
        root.join("marker.txt").exists(),
        "destructive command executed without approval"
    );

    let value = parse(&result);
    assert_eq!(value["exitCode"], Value::Null);
    assert_eq!(value["error"], "permission denied by user");
}

#[tokio::test]
async fn destructive_command_with_denied_handler_records_prompt_and_does_not_execute() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = disposable_root(&temp);
    let runtime = runtime_config();
    let approval = RecordingApproval::new(ApprovalOutcome::Denied);
    let ctx = context(&root, &runtime).with_approval_handler(approval.clone());
    let command = format!("rm -rf '{}'", posix_path(&root));

    let result = run(&ctx, json!({"command": command.clone(), "timeout": 5_000})).await;
    assert_eq!(result.status, ToolStatus::Error, "{}", result.content);
    assert!(
        root.join("marker.txt").exists(),
        "denied command modified the project"
    );
    let value = parse(&result);
    assert_eq!(value["error"], "permission denied by user");

    let prompts = approval.prompts();
    assert_eq!(prompts.len(), 1);
    assert_eq!(prompts[0].rule, "rm_recursive_force_high_impact");
    assert_eq!(prompts[0].command, command);
    assert!(prompts[0].reason.contains("recursive forced delete"));
}

#[tokio::test]
async fn destructive_command_with_confirming_handler_runs_in_separate_workdir() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = disposable_root(&temp);
    let workdir = temp.path().join("workdir-outside");
    std::fs::create_dir_all(&workdir).expect("create outside workdir");
    let runtime = runtime_config();
    let approval = RecordingApproval::new(ApprovalOutcome::Confirmed);
    let ctx = context(&root, &runtime).with_approval_handler(approval.clone());
    let command = format!("rm -rf '{}'", posix_path(&root));

    let result = run(
        &ctx,
        json!({
            "command": command,
            "workdir": workdir.to_str().expect("utf8 path"),
            "timeout": 5_000
        }),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["exitCode"], 0, "{value}");
    assert!(
        !root.exists(),
        "confirmed rm command should remove the disposable root"
    );
    assert_eq!(approval.prompts().len(), 1);
}

#[tokio::test]
async fn safe_command_never_requests_approval() {
    let temp = tempfile::tempdir().expect("tempdir");
    let runtime = runtime_config();
    let approval = RecordingApproval::new(ApprovalOutcome::Denied);
    let ctx = context(temp.path(), &runtime).with_approval_handler(approval.clone());

    let result = run(&ctx, json!({"command": "printf safe"})).await;
    assert_eq!(result.status, ToolStatus::Success, "{}", result.content);
    assert!(approval.prompts().is_empty());
}

#[tokio::test]
async fn cancelling_while_waiting_for_approval_returns_cancelled_and_does_not_execute() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = disposable_root(&temp);
    let runtime = runtime_config();
    let cancel = CancellationToken::new();
    let ctx = context_with_cancel(&root, &runtime, cancel.clone())
        .with_approval_handler(Arc::new(PendingApproval));
    let command = format!("rm -rf '{}'", posix_path(&root));

    let cancel_later = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(100)).await;
        cancel_later.cancel();
    });

    let started = Instant::now();
    let result = run(&ctx, json!({"command": command, "timeout": 5_000})).await;
    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(result.status, ToolStatus::Cancelled, "{}", result.content);
    let value = parse(&result);
    assert_eq!(value["error"], "cancelled");
    assert!(root.join("marker.txt").exists());
}
