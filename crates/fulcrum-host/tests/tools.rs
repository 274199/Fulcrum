use fulcrum_host::config::ToolsConfig;
use fulcrum_host::tools::{ToolContext, ToolRegistry, ToolResult, ToolStatus};
use serde_json::{Value, json};
use std::fs;
use std::path::Path;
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

fn context(root: &Path) -> ToolContext {
    ToolContext::new(
        root.to_path_buf(),
        tools_config(),
        65_536,
        CancellationToken::new(),
    )
}

fn context_with(
    root: &Path,
    tools: ToolsConfig,
    max_bytes: usize,
    cancel: CancellationToken,
) -> ToolContext {
    ToolContext::new(root.to_path_buf(), tools, max_bytes, cancel)
}

async fn execute(ctx: &ToolContext, name: &str, arguments: Value) -> ToolResult {
    ToolRegistry::new().execute(name, arguments, ctx).await
}

fn success(result: ToolResult) -> String {
    assert_eq!(
        result.status,
        ToolStatus::Success,
        "unexpected tool error: {}",
        result.content
    );
    result.content
}

fn error(result: ToolResult) -> String {
    assert_eq!(
        result.status,
        ToolStatus::Error,
        "expected tool error, got success: {}",
        result.content
    );
    result.content
}

fn write_bytes(path: &Path, bytes: &[u8]) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent");
    }
    fs::write(path, bytes).expect("write fixture");
}

#[tokio::test]
async fn glob_and_grep_respect_gitignore_and_find_text() {
    let temp = tempfile::tempdir().unwrap();
    fs::create_dir(temp.path().join(".git")).unwrap();
    write_bytes(&temp.path().join(".gitignore"), b"ignored/\n");
    write_bytes(
        &temp.path().join("src/main.rs"),
        b"fn main() {}\nsecond line\n",
    );
    write_bytes(&temp.path().join("ignored/no.rs"), b"fn main() {}\n");
    let ctx = context(temp.path());
    let paths = success(execute(&ctx, "glob", json!({"pattern":"**/*.rs"})).await);
    assert!(paths.contains("main.rs"));
    assert!(!paths.contains("no.rs"));
    let matches = success(
        execute(
            &ctx,
            "grep",
            json!({"pattern":"main","literal":true,"include":"*.rs"}),
        )
        .await,
    );
    assert!(matches.contains("main.rs:1: fn main() {}"));
    assert!(!matches.contains("no.rs"));
}

#[tokio::test]
async fn glob_supports_path_hidden_limit_outside_root_and_errors() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path().join("project");
    fs::create_dir_all(root.join(".git")).unwrap();
    write_bytes(&root.join(".gitignore"), b"ignored/\n");
    write_bytes(&root.join("src/a.rs"), b"a");
    write_bytes(&root.join("src/b.rs"), b"b");
    write_bytes(&root.join("src/.hidden.rs"), b"h");
    write_bytes(&root.join("other/c.rs"), b"c");
    write_bytes(&root.join("ignored/d.rs"), b"d");
    write_bytes(&temp.path().join("outside/e.rs"), b"e");
    let ctx = context(&root);

    let output = success(execute(&ctx, "glob", json!({"pattern":"**/*.rs"})).await);
    assert!(
        output.contains("a.rs") && output.contains("b.rs") && output.contains("c.rs"),
        "{output}"
    );
    assert!(!output.contains("hidden.rs"), "{output}");
    assert!(!output.contains("d.rs"), "{output}");

    let output = success(execute(&ctx, "glob", json!({"pattern":"*.rs","path":"src"})).await);
    assert!(
        output.contains("a.rs") && output.contains("b.rs"),
        "{output}"
    );
    assert!(
        !output.contains("c.rs") && !output.contains("hidden.rs"),
        "{output}"
    );

    let output = success(execute(&ctx, "glob", json!({"pattern":"**/*.rs","hidden":true})).await);
    assert!(output.contains("hidden.rs"), "{output}");

    let output = success(execute(&ctx, "glob", json!({"pattern":"**/*.rs","limit":1})).await);
    assert!(output.ends_with("[results limited]"), "{output}");
    assert_eq!(output.lines().count(), 2, "{output}");

    assert_eq!(
        success(execute(&ctx, "glob", json!({"pattern":"*.zzz"})).await),
        "No files found"
    );

    let output =
        success(execute(&ctx, "glob", json!({"pattern":"*.rs","path":"../outside"})).await);
    assert!(output.contains("e.rs"), "{output}");

    let message = error(execute(&ctx, "glob", json!({"pattern":"["})).await);
    assert!(message.contains("invalid pattern"), "{message}");
    let message = error(execute(&ctx, "glob", json!({"pattern":"*.rs","path":"src/a.rs"})).await);
    assert!(message.contains("not a directory"), "{message}");
    let message = error(execute(&ctx, "glob", json!({"pattern":"*.rs","path":"missing"})).await);
    assert!(message.contains("not a directory"), "{message}");
}

#[tokio::test]
async fn grep_supports_literal_case_include_file_path_and_long_line_windows() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    fs::create_dir(root.join(".git")).unwrap();
    write_bytes(
        &root.join("src/main.rs"),
        b"Alpha\nbeta ALPHA\nlower alpha\n",
    );
    write_bytes(
        &root.join("notes.txt"),
        b"alpha in notes\na.b literal\naxb regex\n",
    );
    write_bytes(&root.join("binary.bin"), b"alpha\x00hidden");
    write_bytes(
        &root.join("invalid.txt"),
        &[0xff, 0xfe, b'a', b'l', b'p', b'h', b'a'],
    );
    let ctx = context(root);

    let output = success(
        execute(
            &ctx,
            "grep",
            json!({"pattern":"a.b","literal":true,"include":"*.txt"}),
        )
        .await,
    );
    assert!(output.contains("notes.txt:2: a.b literal"), "{output}");
    assert!(!output.contains("axb"), "{output}");

    let output = success(
        execute(
            &ctx,
            "grep",
            json!({"pattern":"alpha","caseSensitive":true}),
        )
        .await,
    );
    assert!(output.contains("main.rs:3: lower alpha"), "{output}");
    assert!(!output.contains("Alpha"), "{output}");
    assert!(!output.contains("ALPHA"), "{output}");
    assert!(!output.contains("binary.bin"), "{output}");
    assert!(!output.contains("invalid.txt"), "{output}");

    let output = success(execute(&ctx, "grep", json!({"pattern":"ALPHA","include":"*.rs"})).await);
    assert!(output.contains("main.rs:2: beta ALPHA"), "{output}");
    assert!(!output.contains("main.rs:1"), "{output}");
    assert!(!output.contains("notes.txt"), "{output}");

    let output = success(
        execute(
            &ctx,
            "grep",
            json!({"pattern":"Alpha","path":"src/main.rs"}),
        )
        .await,
    );
    assert!(output.contains("main.rs:1: Alpha"), "{output}");
    assert!(!output.contains("main.rs:2"), "{output}");
    assert!(!output.contains("src/main.rs"), "{output}");

    let output = success(execute(&ctx, "grep", json!({"pattern":"alpha","limit":1})).await);
    assert!(output.ends_with("[results limited]"), "{output}");

    let message = error(execute(&ctx, "grep", json!({"pattern":"["})).await);
    assert!(message.contains("invalid regular expression"), "{message}");
    let message = error(execute(&ctx, "grep", json!({"pattern":""})).await);
    assert!(message.contains("pattern must not be empty"), "{message}");
    let message = error(execute(&ctx, "grep", json!({"pattern":"alpha","include":"["})).await);
    assert!(message.contains("invalid include pattern"), "{message}");
    let message = error(execute(&ctx, "grep", json!({"pattern":"alpha","path":"missing"})).await);
    assert!(message.contains("does not exist"), "{message}");

    let long = format!("{}needle{}", "x".repeat(700), "y".repeat(700));
    write_bytes(&root.join("long.txt"), long.as_bytes());
    let output =
        success(execute(&ctx, "grep", json!({"pattern":"needle","path":"long.txt"})).await);
    let preview = output
        .lines()
        .next()
        .and_then(|line| line.split_once(": "))
        .map(|(_, preview)| preview)
        .expect("preview line");
    assert!(
        preview.chars().count() <= 400,
        "chars={}",
        preview.chars().count()
    );
    assert!(preview.contains("needle"), "{preview}");
    assert!(
        preview.starts_with('…') && preview.ends_with('…'),
        "{preview}"
    );
}

#[tokio::test]
async fn patch_validates_and_applies_multiple_file_changes() {
    let temp = tempfile::tempdir().unwrap();
    write_bytes(&temp.path().join("a.txt"), b"before\nafter\n");
    let ctx = context(temp.path());
    let invalid = "*** Begin Patch\n*** Update File: a.txt\n@@\n-before\n+changed\n*** Update File: missing.txt\n@@\n-x\n+y\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":invalid})).await).contains("cannot read")
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "before\nafter\n"
    );
    let valid = "*** Begin Patch\n*** Update File: a.txt\n@@\n-before\n+changed\n*** Add File: b.txt\n+created\n*** End Patch";
    let result = success(execute(&ctx, "patch", json!({"patchText":valid})).await);
    assert!(result.contains("patched 2"));
    assert_eq!(
        fs::read_to_string(temp.path().join("a.txt")).unwrap(),
        "changed\nafter\n"
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("b.txt")).unwrap(),
        "created\n"
    );
}

#[tokio::test]
async fn patch_rejects_conflicts_and_preserves_files_on_any_failure() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_bytes(&root.join("a.txt"), b"before\nafter\n");
    write_bytes(&root.join("b.txt"), b"other\n");
    write_bytes(&root.join("dup.txt"), b"dup\ndup\n");
    let ctx = context(root);

    let duplicate = "*** Begin Patch\n*** Update File: a.txt\n@@\n-before\n+one\n*** Update File: a.txt\n@@\n-after\n+two\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":duplicate})).await)
            .contains("duplicate patch path")
    );
    let add_existing = "*** Begin Patch\n*** Add File: a.txt\n+new\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":add_existing})).await)
            .contains("add target already exists")
    );
    let move_existing = "*** Begin Patch\n*** Update File: a.txt\n*** Move to: b.txt\n@@\n-before\n+moved\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":move_existing})).await)
            .contains("move target already exists")
    );
    let syntax = "*** Begin Patch\n*** Update File: a.txt\n@@\n-before\n+changed\n";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":syntax})).await).contains("*** End Patch")
    );
    let invalid_hunk = "*** Begin Patch\n*** Update File: a.txt\nnot-a-header\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":invalid_hunk})).await)
            .contains("expected @@ hunk header")
    );
    let ambiguous = "*** Begin Patch\n*** Update File: dup.txt\n@@\n-dup\n+changed\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":ambiguous})).await)
            .contains("matched 2 locations")
    );
    let later_failure = "*** Begin Patch\n*** Update File: a.txt\n@@\n-before\n+changed\n*** Update File: b.txt\n@@\n-missing\n+value\n*** End Patch";
    assert!(
        error(execute(&ctx, "patch", json!({"patchText":later_failure})).await)
            .contains("matched 0 locations")
    );

    assert_eq!(
        fs::read_to_string(root.join("a.txt")).unwrap(),
        "before\nafter\n"
    );
    assert_eq!(fs::read_to_string(root.join("b.txt")).unwrap(), "other\n");
    assert_eq!(
        fs::read_to_string(root.join("dup.txt")).unwrap(),
        "dup\ndup\n"
    );
}

#[tokio::test]
async fn patch_supports_context_hunks_moves_and_deletes() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    let mut numbered = String::new();
    for line in 1..=20 {
        numbered.push_str(&format!("line {line}\n"));
    }
    write_bytes(&root.join("lines.txt"), numbered.as_bytes());
    write_bytes(&root.join("a.txt"), b"a\n");
    write_bytes(&root.join("gone.txt"), b"gone\n");
    let ctx = context(root);

    let context_hunk = "*** Begin Patch\n*** Update File: lines.txt\n@@ -10,3 +10,3 @@\n line 11\n-line 12\n+line twelve\n line 13\n*** End Patch";
    success(execute(&ctx, "patch", json!({"patchText":context_hunk})).await);
    let updated = fs::read_to_string(root.join("lines.txt")).unwrap();
    assert!(
        updated.contains("line 11\nline twelve\nline 13\n"),
        "{updated}"
    );
    assert!(updated.starts_with("line 1\nline 2\n"), "{updated}");

    let combined = "*** Begin Patch\n*** Update File: a.txt\n*** Move to: moved.txt\n@@\n-a\n+renamed\n*** Delete File: gone.txt\n*** Add File: new.txt\n+new\n*** End Patch";
    let result = success(execute(&ctx, "patch", json!({"patchText":combined})).await);
    assert!(result.contains("patched 3"), "{result}");
    assert!(!root.join("a.txt").exists());
    assert_eq!(
        fs::read_to_string(root.join("moved.txt")).unwrap(),
        "renamed\n"
    );
    assert!(!root.join("gone.txt").exists());
    assert_eq!(fs::read_to_string(root.join("new.txt")).unwrap(), "new\n");
}

#[tokio::test]
async fn patch_rolls_back_moves_and_deletes_when_commit_fails() {
    let temp = tempfile::tempdir().unwrap();
    let root = temp.path();
    write_bytes(&root.join("a.txt"), b"a\n");
    write_bytes(&root.join("gone.txt"), b"gone\n");
    write_bytes(&root.join("blocked"), b"not a directory\n");
    let ctx = context(root);

    let patch = "*** Begin Patch\n*** Update File: a.txt\n*** Move to: moved.txt\n@@\n-a\n+renamed\n*** Delete File: gone.txt\n*** Add File: blocked/new.txt\n+new\n*** End Patch";
    let message = error(execute(&ctx, "patch", json!({"patchText":patch})).await);
    assert!(
        message.contains("patch commit failed and rollback was attempted"),
        "{message}"
    );
    assert_eq!(fs::read_to_string(root.join("a.txt")).unwrap(), "a\n");
    assert_eq!(fs::read_to_string(root.join("gone.txt")).unwrap(), "gone\n");
    assert!(!root.join("moved.txt").exists());
    assert!(!root.join("blocked/new.txt").exists());
    assert_eq!(
        fs::read_to_string(root.join("blocked")).unwrap(),
        "not a directory\n"
    );
}

#[test]
fn registry_exposes_current_model_definitions() {
    let registry = ToolRegistry::new();
    let definitions = registry.definitions();
    let names: Vec<&str> = definitions
        .iter()
        .map(|definition| definition.function.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec!["read", "glob", "grep", "edit", "write", "patch", "shell"]
    );

    for definition in &definitions {
        assert!(!definition.function.description.is_empty());
        assert_eq!(definition.function.parameters["type"], "object");
        assert!(
            definition.function.parameters["required"]
                .as_array()
                .is_some_and(|required| !required.is_empty()),
            "{} must declare required fields",
            definition.function.name
        );
    }

    let shell = definitions
        .iter()
        .find(|definition| definition.function.name == "shell")
        .expect("shell definition");
    let shell_schema = shell.function.parameters.to_string();
    assert!(shell_schema.contains("workdir"));
    assert!(shell_schema.contains("timeout"));
    assert!(shell_schema.contains("additionalProperties\":false"));

    let edit = definitions
        .iter()
        .find(|definition| definition.function.name == "edit")
        .expect("edit definition");
    assert_eq!(
        edit.function.parameters["required"],
        json!(["path", "oldString", "newString"])
    );
    let schema_text = edit.function.parameters.to_string();
    assert!(schema_text.contains("replaceAll"));
    assert!(schema_text.contains("additionalProperties\":false"));
}

#[tokio::test]
async fn unknown_tools_and_invalid_arguments_are_tool_errors() {
    let temp = tempfile::tempdir().expect("tempdir");
    let ctx = context(temp.path());

    let message = error(execute(&ctx, "todowrite", json!({"todos": []})).await);
    assert!(message.contains("unknown tool"), "{message}");

    let message = error(execute(&ctx, "read", json!({})).await);
    assert!(
        message.starts_with("invalid arguments for tool \"read\""),
        "{message}"
    );

    let message = error(execute(&ctx, "read", json!({"path": "x", "surprise": 1})).await);
    assert!(
        message.contains("invalid arguments for tool \"read\""),
        "{message}"
    );

    let message = error(execute(&ctx, "read", json!({"path": "x", "offset": 0})).await);
    assert!(
        message.contains("offset must be greater than or equal to 1"),
        "{message}"
    );

    let message = error(execute(&ctx, "read", json!({"path": "x", "limit": 0})).await);
    assert!(
        message.contains("limit must be greater than or equal to 1"),
        "{message}"
    );

    let message = error(execute(&ctx, "read", json!({"path": ""})).await);
    assert!(message.contains("path must not be empty"), "{message}");

    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "x", "oldString": "", "newString": "y"}),
        )
        .await,
    );
    assert!(message.contains("oldString must not be empty"), "{message}");

    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "x", "oldString": "same", "newString": "same"}),
        )
        .await,
    );
    assert!(
        message.contains("newString must differ from oldString"),
        "{message}"
    );

    let message = error(
        execute(
            &ctx,
            "write",
            json!({"path": "x", "content": "y", "mode": "append"}),
        )
        .await,
    );
    assert!(
        message.contains("invalid arguments for tool \"write\""),
        "{message}"
    );
}

#[tokio::test]
async fn cancelled_context_returns_cancelled_before_work() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let cancel = CancellationToken::new();
    cancel.cancel();
    let ctx = context_with(root, tools_config(), 65_536, cancel);

    let target = root.join("should-not-exist.txt");
    let result = execute(
        &ctx,
        "write",
        json!({"path": "should-not-exist.txt", "content": "x"}),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Cancelled);
    assert!(!target.exists());

    let existing = root.join("existing.txt");
    write_bytes(&existing, b"old");
    let result = execute(
        &ctx,
        "edit",
        json!({"path": "existing.txt", "oldString": "old", "newString": "new"}),
    )
    .await;
    assert_eq!(result.status, ToolStatus::Cancelled);
    assert_eq!(fs::read(&existing).expect("read existing"), b"old");

    let result = execute(&ctx, "read", json!({"path": "existing.txt"})).await;
    assert_eq!(result.status, ToolStatus::Cancelled);

    let patch = "*** Begin Patch\n*** Update File: existing.txt\n@@\n-old\n+new\n*** End Patch";
    let result = execute(&ctx, "patch", json!({"patchText": patch})).await;
    assert_eq!(result.status, ToolStatus::Cancelled);
    assert_eq!(fs::read(&existing).expect("read existing"), b"old");
}

#[tokio::test]
async fn read_numbers_lines_handles_crlf_and_pages_with_offset_and_limit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_bytes(&root.join("notes.txt"), b"alpha\r\nbeta\r\n\r\ngamma");

    let ctx = context(root);
    assert_eq!(
        success(execute(&ctx, "read", json!({"path": "notes.txt"})).await),
        "1: alpha\n2: beta\n3: \n4: gamma"
    );
    assert_eq!(
        success(
            execute(
                &ctx,
                "read",
                json!({"path": "notes.txt", "offset": 2, "limit": 2})
            )
            .await
        ),
        "2: beta\n3: "
    );
    assert_eq!(
        success(execute(&ctx, "read", json!({"path": "notes.txt", "offset": 10})).await),
        ""
    );
}

#[tokio::test]
async fn read_respects_line_and_byte_page_limits() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_bytes(&root.join("many.txt"), b"1\n2\n3\n4\n5\n");

    let mut tools = tools_config();
    tools.read_max_lines = 2;
    let ctx = context_with(root, tools.clone(), 65_536, CancellationToken::new());
    assert_eq!(
        success(execute(&ctx, "read", json!({"path": "many.txt"})).await),
        "1: 1\n2: 2"
    );
    assert_eq!(
        success(execute(&ctx, "read", json!({"path": "many.txt", "limit": 99})).await),
        "1: 1\n2: 2",
        "limit must be capped by read_max_lines"
    );

    tools.read_max_lines = 2_000;
    tools.read_max_bytes = 20;
    let ctx = context_with(root, tools.clone(), 65_536, CancellationToken::new());
    let output = success(execute(&ctx, "read", json!({"path": "many.txt"})).await);
    assert!(output.len() <= 20, "len={}", output.len());
    assert_eq!(
        output, "1: 1\n2: 2\n3: 3\n4: 4",
        "whole lines must fit under byte cap"
    );

    tools.read_max_bytes = 5;
    let ctx = context_with(root, tools, 65_536, CancellationToken::new());
    let output = success(execute(&ctx, "read", json!({"path": "many.txt"})).await);
    assert!(output.len() <= 5, "len={}", output.len());
    assert_eq!(output, "1: 1");
}

#[tokio::test]
async fn read_truncates_long_lines_by_character_count_and_marks_them() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_bytes(
        &root.join("long.txt"),
        "0123456789abcdefghijklmnopqrstuvwxyz\n一二三四五六七八九十\n".as_bytes(),
    );

    let mut tools = tools_config();
    tools.read_max_line_chars = 5;
    let ctx = context_with(root, tools, 65_536, CancellationToken::new());
    let output = success(execute(&ctx, "read", json!({"path": "long.txt"})).await);
    let lines: Vec<&str> = output.lines().collect();
    assert_eq!(lines.len(), 2);
    assert_eq!(lines[0], "1: 01234… [truncated]");
    assert_eq!(lines[1], "2: 一二三四五… [truncated]");
}

#[tokio::test]
async fn read_lists_directories_non_recursively_sorted_and_paged() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let dir = root.join("tree");
    write_bytes(&dir.join("b.txt"), b"b");
    write_bytes(&dir.join("a.txt"), b"a");
    write_bytes(&dir.join("sub").join("inside.txt"), b"inside");

    let ctx = context(root);
    assert_eq!(
        success(execute(&ctx, "read", json!({"path": "tree"})).await),
        "a.txt\nb.txt\nsub/"
    );
    assert_eq!(
        success(
            execute(
                &ctx,
                "read",
                json!({"path": "tree", "offset": 2, "limit": 1})
            )
            .await
        ),
        "b.txt"
    );
}

#[tokio::test]
async fn read_errors_on_missing_binary_invalid_utf8_and_lists_bom_cleanly() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_bytes(&root.join("binary.bin"), &[0x61, 0x00, 0x62]);
    write_bytes(&root.join("invalid.txt"), &[0xff, 0xfe, 0xfd]);
    write_bytes(&root.join("bom.txt"), b"\xEF\xBB\xBFline1\nline2\n");

    let ctx = context(root);
    let message = error(execute(&ctx, "read", json!({"path": "binary.bin"})).await);
    assert!(
        message.contains("binary file is not supported"),
        "{message}"
    );
    let message = error(execute(&ctx, "read", json!({"path": "invalid.txt"})).await);
    assert!(message.contains("not valid UTF-8"), "{message}");
    let message = error(execute(&ctx, "read", json!({"path": "missing.txt"})).await);
    assert!(message.contains("not found"), "{message}");

    let output = success(execute(&ctx, "read", json!({"path": "bom.txt"})).await);
    assert_eq!(output, "1: line1\n2: line2");
}

#[tokio::test]
async fn write_creates_missing_parent_directories_and_reports_line_count() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let ctx = context(root);

    let output = success(
        execute(
            &ctx,
            "write",
            json!({"path": "nested/deep/new.txt", "content": "hello\nworld\n"}),
        )
        .await,
    );
    assert!(output.starts_with("created "), "{output}");
    assert!(output.ends_with("(2 lines)"), "{output}");
    assert_eq!(
        fs::read_to_string(root.join("nested/deep/new.txt")).expect("read written"),
        "hello\nworld\n"
    );

    let output = success(execute(&ctx, "write", json!({"path": "empty.txt", "content": ""})).await);
    assert!(output.starts_with("created "), "{output}");
    assert!(output.ends_with("(0 lines)"), "{output}");
    assert_eq!(fs::read(root.join("empty.txt")).expect("read empty"), b"");
}

#[tokio::test]
async fn write_overwrites_while_preserving_existing_newline_style_and_bom() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let ctx = context(root);

    let crlf_bom = root.join("crlf_bom.txt");
    write_bytes(&crlf_bom, b"\xEF\xBB\xBFold\r\nline\r\n");
    let output = success(
        execute(
            &ctx,
            "write",
            json!({"path": "crlf_bom.txt", "content": "new\nline\nlast\n"}),
        )
        .await,
    );
    assert!(output.starts_with("overwritten "), "{output}");
    assert!(output.ends_with("(3 lines)"), "{output}");
    assert_eq!(
        fs::read(&crlf_bom).expect("read overwritten"),
        b"\xEF\xBB\xBFnew\r\nline\r\nlast\r\n"
    );

    let lf = root.join("lf.txt");
    write_bytes(&lf, b"a\nb\n");
    success(
        execute(
            &ctx,
            "write",
            json!({"path": "lf.txt", "content": "x\r\ny\r\n"}),
        )
        .await,
    );
    assert_eq!(fs::read(&lf).expect("read lf"), b"x\ny\n");

    let new_crlf = root.join("new_crlf.txt");
    success(
        execute(
            &ctx,
            "write",
            json!({"path": "new_crlf.txt", "content": "x\r\ny"}),
        )
        .await,
    );
    assert_eq!(
        fs::read(&new_crlf).expect("read new file"),
        b"x\r\ny",
        "new files keep the supplied content as-is"
    );
}

#[tokio::test]
async fn write_rejects_directory_targets() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("adir")).expect("create dir");
    let message = error(
        execute(
            &context(root),
            "write",
            json!({"path": "adir", "content": "x"}),
        )
        .await,
    );
    assert!(message.contains("is a directory"), "{message}");
}

#[tokio::test]
async fn write_failure_returns_tool_error_without_modifying_existing_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_bytes(&root.join("blocked"), b"not a directory\n");
    let ctx = context(root);
    let message = error(
        execute(
            &ctx,
            "write",
            json!({"path": "blocked/child.txt", "content": "x"}),
        )
        .await,
    );
    assert!(
        message.contains("cannot create parent directory"),
        "{message}"
    );
    assert_eq!(
        fs::read_to_string(root.join("blocked")).expect("blocked file intact"),
        "not a directory\n"
    );
}

#[tokio::test]
async fn edit_replaces_unique_text_and_returns_unified_diff_with_counts() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    write_bytes(&root.join("src/main.rs"), b"fn main() {\n    old();\n}\n");
    let ctx = context(root);

    let output = success(
        execute(
            &ctx,
            "edit",
            json!({
                "path": "src/main.rs",
                "oldString": "    old();",
                "newString": "    new();"
            }),
        )
        .await,
    );
    assert!(
        output.starts_with("edited src/main.rs (+1 -1 lines)\n"),
        "{output}"
    );
    assert!(output.contains("-    old();"), "{output}");
    assert!(output.contains("+    new();"), "{output}");
    assert!(output.contains("@@"), "{output}");
    assert_eq!(
        fs::read_to_string(root.join("src/main.rs")).expect("read edited"),
        "fn main() {\n    new();\n}\n"
    );

    let output = success(
        execute(
            &ctx,
            "edit",
            json!({
                "path": "src/main.rs",
                "oldString": "fn main() {\n    new();\n}",
                "newString": "fn main() {\n    first();\n    second();\n    third();\n}"
            }),
        )
        .await,
    );
    assert!(
        output.starts_with("edited src/main.rs (+3 -1 lines)\n"),
        "{output}"
    );
}

#[tokio::test]
async fn edit_requires_unique_match_unless_replace_all() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let file = root.join("repeat.txt");
    write_bytes(&file, b"foo foo foo\n");
    let ctx = context(root);

    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "repeat.txt", "oldString": "foo", "newString": "bar"}),
        )
        .await,
    );
    assert!(message.contains("matched 3 times"), "{message}");
    assert_eq!(fs::read(&file).expect("unchanged"), b"foo foo foo\n");

    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "repeat.txt", "oldString": "missing", "newString": "bar", "replaceAll": true}),
        )
        .await,
    );
    assert!(message.contains("not found"), "{message}");
    assert_eq!(fs::read(&file).expect("unchanged"), b"foo foo foo\n");

    let output = success(
        execute(
            &ctx,
            "edit",
            json!({"path": "repeat.txt", "oldString": "foo", "newString": "bar", "replaceAll": true}),
        )
        .await,
    );
    assert!(
        output.starts_with("edited repeat.txt (+1 -1 lines)\n"),
        "{output}"
    );
    assert_eq!(fs::read(&file).expect("replaced"), b"bar bar bar\n");
}

#[tokio::test]
async fn edit_preserves_crlf_and_bom_and_normalizes_newlines_while_matching() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let file = root.join("crlf.txt");
    write_bytes(&file, b"\xEF\xBB\xBFline1\r\nold\r\nline3\r\n");
    let ctx = context(root);

    let output = success(
        execute(
            &ctx,
            "edit",
            json!({
                "path": "crlf.txt",
                "oldString": "line1\nold\nline3",
                "newString": "line1\nnew1\nnew2\nline3"
            }),
        )
        .await,
    );
    assert!(
        output.starts_with("edited crlf.txt (+2 -1 lines)\n"),
        "{output}"
    );
    assert_eq!(
        fs::read(&file).expect("read crlf file"),
        b"\xEF\xBB\xBFline1\r\nnew1\r\nnew2\r\nline3\r\n"
    );

    let lf_file = root.join("lf.txt");
    write_bytes(&lf_file, b"a\nb\nc\n");
    success(
        execute(
            &ctx,
            "edit",
            json!({"path": "lf.txt", "oldString": "a\r\nb", "newString": "x\r\ny"}),
        )
        .await,
    );
    assert_eq!(fs::read(&lf_file).expect("read lf file"), b"x\ny\nc\n");
}

#[tokio::test]
async fn edit_errors_on_missing_directory_binary_and_invalid_utf8_files() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    fs::create_dir_all(root.join("adir")).expect("create dir");
    write_bytes(&root.join("binary.bin"), &[0x61, 0x00, 0x62]);
    write_bytes(&root.join("invalid.txt"), &[0xff, 0xfe]);
    let ctx = context(root);

    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "missing.txt", "oldString": "a", "newString": "b"}),
        )
        .await,
    );
    assert!(message.contains("file not found"), "{message}");
    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "adir", "oldString": "a", "newString": "b"}),
        )
        .await,
    );
    assert!(message.contains("is a directory"), "{message}");
    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "binary.bin", "oldString": "a", "newString": "b"}),
        )
        .await,
    );
    assert!(
        message.contains("binary file is not supported"),
        "{message}"
    );
    let message = error(
        execute(
            &ctx,
            "edit",
            json!({"path": "invalid.txt", "oldString": "a", "newString": "b"}),
        )
        .await,
    );
    assert!(message.contains("not valid UTF-8"), "{message}");
    assert_eq!(
        fs::read(root.join("binary.bin")).expect("binary unchanged"),
        [0x61, 0x00, 0x62]
    );
    assert_eq!(
        fs::read(root.join("invalid.txt")).expect("invalid unchanged"),
        [0xff, 0xfe]
    );
}

#[tokio::test]
async fn tools_allow_paths_outside_the_project_root() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    fs::create_dir_all(&root).expect("create project");
    let outside = temp.path().join("outside.txt");
    write_bytes(&outside, b"outside\n");

    let ctx = context(&root);
    assert_eq!(
        success(execute(&ctx, "read", json!({"path": "../outside.txt"})).await),
        "1: outside"
    );
    assert_eq!(
        success(
            execute(
                &ctx,
                "read",
                json!({"path": outside.to_str().expect("utf8 path")})
            )
            .await
        ),
        "1: outside"
    );

    success(
        execute(
            &ctx,
            "write",
            json!({"path": "../written-outside.txt", "content": "one\ntwo\n"}),
        )
        .await,
    );
    assert_eq!(
        fs::read_to_string(temp.path().join("written-outside.txt")).expect("written outside"),
        "one\ntwo\n"
    );

    success(
        execute(
            &ctx,
            "edit",
            json!({"path": "../outside.txt", "oldString": "outside", "newString": "changed"}),
        )
        .await,
    );
    assert_eq!(
        fs::read_to_string(&outside).expect("edited outside"),
        "changed\n"
    );
}

#[tokio::test]
async fn oversized_tool_output_is_truncated_to_the_model_limit() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path();
    let mut content = String::new();
    for line in 1..=200 {
        content.push_str(&format!("line {line:03} {}\n", "x".repeat(60)));
    }
    content.push_str("LAST_LINE_MARKER\n");
    write_bytes(&root.join("big.txt"), content.as_bytes());
    let ctx = context_with(root, tools_config(), 300, CancellationToken::new());

    let output = success(execute(&ctx, "read", json!({"path": "big.txt"})).await);
    assert!(output.len() <= 300, "len={}", output.len());
    assert!(output.contains("bytes omitted"), "{output}");
    assert!(output.starts_with("1: line 001"), "head missing: {output}");
    assert!(
        output.contains("201: LAST_LINE_MARKER"),
        "tail missing: {output}"
    );
}
