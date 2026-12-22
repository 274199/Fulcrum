use std::io::{BufRead, BufReader, Read, Write};
use std::process::{Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

const BIN: &str = env!("CARGO_BIN_EXE_fulc-headless");

fn recv_line_until(
    rx: &Receiver<String>,
    collected: &mut Vec<String>,
    timeout: Duration,
    predicate: impl Fn(&str) -> bool,
) -> String {
    let deadline = Instant::now() + timeout;
    loop {
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            panic!("timed out waiting for output; collected: {collected:#?}");
        }
        match rx.recv_timeout(remaining) {
            Ok(line) => {
                collected.push(line.clone());
                if predicate(&line) {
                    return line;
                }
            }
            Err(error) => panic!("output ended before match ({error}); collected: {collected:#?}"),
        }
    }
}

#[test]
fn prompt_round_trip_through_mock_model_server_and_quit() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("test runtime");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        let body = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Hello from mock\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: {\"choices\":[],\"usage\":{\"prompt_tokens\":10,\"completion_tokens\":4,\"total_tokens\":14}}\n\n",
            "data: [DONE]\n\n"
        );
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(body),
            )
            .mount(&server)
            .await;
        server
    });

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    std::fs::create_dir_all(&root).expect("create project");
    std::fs::write(
        root.join("fulcrum.toml"),
        format!(
            "[model]\nbase_url = \"{}/v1\"\napi_key = \"\"\nmodel = \"test-model\"\ncontext_window = 128000\n\n[agent]\nmax_iterations = 5\n",
            server.uri()
        ),
    )
    .expect("write config");

    let mut child = Command::new(BIN)
        .args(["--cwd", root.to_str().expect("utf8 path")])
        .env_remove("FULCRUM_API_KEY")
        .env_remove("RUST_LOG")
        .env("FULCRUM_API_KEY", "sk-headless-e2e-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fulc-headless");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let (tx, rx) = mpsc::channel::<String>();
    let stdout_thread = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_thread = thread::spawn(move || {
        let mut text = String::new();
        let mut stderr = stderr;
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let mut collected = Vec::new();
    recv_line_until(&rx, &mut collected, Duration::from_secs(10), |line| {
        line.contains("Headless developer client")
    });

    stdin.write_all(b"Say hello\n").expect("write prompt");
    stdin.flush().expect("flush prompt");

    let completed = recv_line_until(&rx, &mut collected, Duration::from_secs(10), |line| {
        line.starts_with("[completed:")
    });
    assert_eq!(completed, "[completed: completed]");
    assert!(
        collected.iter().any(|line| line == "Hello from mock"),
        "streamed assistant text missing: {collected:#?}"
    );
    assert!(
        collected
            .iter()
            .any(|line| line.contains("[context] 14 tokens (0.0% used)")),
        "context line missing: {collected:#?}"
    );
    assert!(
        collected
            .iter()
            .all(|line| !line.contains("sk-headless-e2e-secret")),
        "API key leaked in stdout"
    );

    stdin.write_all(b"quit\n").expect("write quit");
    stdin.flush().expect("flush quit");
    drop(stdin);

    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("fulc-headless did not exit after quit; collected: {collected:#?}");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let stderr_text = stderr_thread.join().expect("stderr thread");
    assert!(status.success(), "stderr: {stderr_text}");
    stdout_thread.join().expect("stdout thread");
    assert!(!stderr_text.contains("sk-headless-e2e-secret"));
}

#[test]
fn destructive_shell_approval_prompt_accepts_y_and_continues() {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .expect("test runtime");
    let server = runtime.block_on(async {
        let server = MockServer::start().await;
        let first = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"tool_calls\":[{\"index\":0,\"id\":\"call_force\",\"type\":\"function\",\"function\":{\"name\":\"shell\",\"arguments\":\"{\\\"command\\\":\\\"git push --force\\\",\\\"timeout\\\":5000}\"}}]},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"tool_calls\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        let second = concat!(
            "data: {\"choices\":[{\"index\":0,\"delta\":{\"content\":\"Approval handled.\"},\"finish_reason\":null}]}\n\n",
            "data: {\"choices\":[{\"index\":0,\"delta\":{},\"finish_reason\":\"stop\"}]}\n\n",
            "data: [DONE]\n\n"
        );
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(first),
            )
            .up_to_n_times(1)
            .with_priority(1)
            .mount(&server)
            .await;
        Mock::given(method("POST"))
            .and(path("/v1/chat/completions"))
            .respond_with(
                ResponseTemplate::new(200)
                    .insert_header("content-type", "text/event-stream")
                    .set_body_string(second),
            )
            .with_priority(2)
            .mount(&server)
            .await;
        server
    });

    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    std::fs::create_dir_all(&root).expect("create project");
    std::fs::write(
        root.join("fulcrum.toml"),
        format!(
            "[model]\nbase_url = \"{}/v1\"\napi_key = \"\"\nmodel = \"test-model\"\ncontext_window = 128000\n\n[agent]\nmax_iterations = 5\n",
            server.uri()
        ),
    )
    .expect("write config");

    let mut child = Command::new(BIN)
        .args(["--cwd", root.to_str().expect("utf8 path")])
        .env_remove("FULCRUM_API_KEY")
        .env_remove("RUST_LOG")
        .env("FULCRUM_API_KEY", "sk-headless-approval-secret")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("spawn fulc-headless");

    let mut stdin = child.stdin.take().expect("stdin");
    let stdout = child.stdout.take().expect("stdout");
    let stderr = child.stderr.take().expect("stderr");
    let (tx, rx) = mpsc::channel::<String>();
    let stdout_thread = thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let stderr_thread = thread::spawn(move || {
        let mut text = String::new();
        let mut stderr = stderr;
        let _ = stderr.read_to_string(&mut text);
        text
    });

    let mut collected = Vec::new();
    recv_line_until(&rx, &mut collected, Duration::from_secs(10), |line| {
        line.contains("Headless developer client")
    });
    stdin
        .write_all(b"please force push\n")
        .expect("write prompt");
    stdin.flush().expect("flush prompt");

    recv_line_until(&rx, &mut collected, Duration::from_secs(10), |line| {
        line.starts_with("Type 'y'")
    });
    assert!(
        collected
            .iter()
            .any(|line| line == "command: git push --force"),
        "approval prompt missing command: {collected:#?}"
    );
    stdin.write_all(b"y\n").expect("write approval");
    stdin.flush().expect("flush approval");

    let completed = recv_line_until(&rx, &mut collected, Duration::from_secs(10), |line| {
        line.starts_with("[completed:")
    });
    assert_eq!(completed, "[completed: completed]");
    assert!(
        collected.iter().any(|line| line == "[approval] confirmed"),
        "approval resolution missing: {collected:#?}"
    );
    assert!(
        collected
            .iter()
            .any(|line| line.starts_with("[tool done] shell: success")),
        "shell completion missing: {collected:#?}"
    );
    assert!(
        collected.iter().any(|line| line == "Approval handled."),
        "follow-up assistant answer missing: {collected:#?}"
    );

    stdin.write_all(b"quit\n").expect("write quit");
    stdin.flush().expect("flush quit");
    drop(stdin);
    let deadline = Instant::now() + Duration::from_secs(5);
    let status = loop {
        if let Some(status) = child.try_wait().expect("try_wait") {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            panic!("fulc-headless did not exit after quit; collected: {collected:#?}");
        }
        thread::sleep(Duration::from_millis(20));
    };
    let stderr_text = stderr_thread.join().expect("stderr thread");
    assert!(status.success(), "stderr: {stderr_text}");
    stdout_thread.join().expect("stdout thread");
}
