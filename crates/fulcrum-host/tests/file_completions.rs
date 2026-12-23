use agent_protocol::{HostCommand, HostEvent, LineRange, RequestId};
use fulcrum_host::config::{AgentConfig, RuntimeConfig, ToolsConfig};
use fulcrum_host::host::{HostHandle, HostSettings, spawn_host};
use fulcrum_host::model::ModelClient;
use fulcrum_host::redact::SecretString;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

const EVENT_TIMEOUT: Duration = Duration::from_secs(5);

fn settings(root: &Path, search_limit: usize) -> HostSettings {
    let client = ModelClient::new(
        "http://127.0.0.1:1/v1",
        SecretString::new("sk-test-secret"),
        "test-model",
        Default::default(),
    )
    .expect("client");
    HostSettings {
        project_root: root.to_path_buf(),
        version: "0.1.0-test".to_owned(),
        model_name: "test-model".to_owned(),
        context_window: 128_000,
        model_client: Arc::new(client),
        agent: AgentConfig { max_iterations: 3 },
        runtime: RuntimeConfig {
            bash_path: String::new(),
            default_timeout_seconds: 10,
            max_timeout_seconds: 20,
            max_capture_bytes: 1_048_576,
            max_model_output_bytes: 65_536,
        },
        tools: ToolsConfig {
            search_limit,
            search_timeout_seconds: 30,
            read_max_lines: 2_000,
            read_max_bytes: 51_200,
            read_max_line_chars: 2_000,
        },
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

async fn complete(
    host: &mut HostHandle,
    request_id: &str,
    query: &str,
) -> (Vec<agent_protocol::FileCompletionItem>, bool) {
    let request_id = RequestId::from(request_id);
    host.send(HostCommand::RequestFileCompletions {
        request_id: request_id.clone(),
        query: query.to_owned(),
    })
    .await
    .expect("send completion request");
    loop {
        let event = tokio::time::timeout(EVENT_TIMEOUT, host.recv())
            .await
            .expect("completion event timeout")
            .expect("host closed");
        if let HostEvent::FileCompletionsUpdated {
            request_id: id,
            candidates,
            truncated,
        } = event
        {
            if id == request_id {
                return (candidates, truncated);
            }
        }
    }
}

#[tokio::test]
async fn file_completions_filter_respect_ignores_and_apply_line_ranges() {
    let temp = tempfile::tempdir().expect("tempdir");
    for file in [
        "src/main.rs",
        "src/mail.rs",
        "src/lib.rs",
        "notes.txt",
        ".hidden/secret.txt",
        "ignored.log",
        "target/generated.rs",
    ] {
        let path = temp.path().join(file);
        std::fs::create_dir_all(path.parent().expect("parent")).expect("mkdir");
        std::fs::write(path, "content").expect("write");
    }
    std::fs::write(temp.path().join(".gitignore"), "ignored.log\ntarget/\n").expect("gitignore");
    let mut host = start_host(settings(temp.path(), 100)).await;

    let (candidates, truncated) = complete(&mut host, "req-1", "src/ma").await;
    let paths: Vec<&str> = candidates.iter().map(|item| item.path.as_str()).collect();
    assert_eq!(paths, vec!["src/mail.rs", "src/main.rs"]);
    assert!(candidates.iter().all(|item| item.line_range.is_none()));
    assert!(!truncated);

    let (candidates, truncated) = complete(&mut host, "req-2", "@src/main.rs#20-45").await;
    assert_eq!(candidates.len(), 1);
    assert_eq!(candidates[0].path, "src/main.rs");
    assert_eq!(
        candidates[0].line_range,
        Some(LineRange { start: 20, end: 45 })
    );
    assert!(!truncated);

    let (all, _) = complete(&mut host, "req-3", "").await;
    let all_paths: Vec<&str> = all.iter().map(|item| item.path.as_str()).collect();
    assert!(all_paths.contains(&"src/main.rs"));
    assert!(!all_paths.contains(&"ignored.log"));
    assert!(!all_paths.contains(&".hidden/secret.txt"));
    assert!(!all_paths.contains(&"target/generated.rs"));

    let (none, truncated) = complete(&mut host, "req-4", "does-not-exist").await;
    assert!(none.is_empty());
    assert!(!truncated);
    assert!(host.shutdown().await.is_ok());
}

#[tokio::test]
async fn file_completions_are_bounded_and_report_truncation() {
    let temp = tempfile::tempdir().expect("tempdir");
    for index in 0..6 {
        std::fs::write(temp.path().join(format!("file-{index}.txt")), "x").expect("write");
    }
    let mut host = start_host(settings(temp.path(), 2)).await;
    let (candidates, truncated) = complete(&mut host, "req-cap", "").await;
    assert_eq!(candidates.len(), 2);
    assert!(truncated);
    assert_eq!(candidates[0].path, "file-0.txt");
    assert_eq!(candidates[1].path, "file-1.txt");
    assert!(host.shutdown().await.is_ok());
}
