use fulcrum_host::config::{Config, ConfigError, ConfigSource, LoadOptions, LoadedConfig};
use std::fs;
use std::path::{Path, PathBuf};

fn base_config() -> String {
    r#"[model]
base_url = "https://api.example.com/v1"
api_key = "file-secret-key"
model = "test-model"
context_window = 64000
"#
    .to_owned()
}

fn write_file(path: &Path, contents: &str) {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).expect("create parent directory");
    }
    fs::write(path, contents).expect("write file");
}

fn options_for(invocation_dir: &Path, root: &Path) -> LoadOptions {
    LoadOptions {
        invocation_dir: invocation_dir.to_path_buf(),
        cwd: Some(root.to_path_buf()),
        config: None,
        env_api_key: None,
        user_config_dir: Some(invocation_dir.join("user-config")),
    }
}

fn load_with(
    root: &Path,
    contents: &str,
    env_api_key: Option<&str>,
) -> Result<LoadedConfig, ConfigError> {
    let temp = tempfile::tempdir().expect("tempdir");
    write_file(&root.join("fulcrum.toml"), contents);
    let mut options = options_for(temp.path(), root);
    options.env_api_key = env_api_key.map(str::to_owned);
    Config::load(&options)
}

#[test]
fn loads_project_config_with_defaults_and_redacted_debug() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_file(&root.join("fulcrum.toml"), &base_config());

    let loaded = Config::load(&options_for(temp.path(), &root)).expect("config should load");
    assert_eq!(
        loaded.project_root,
        root.canonicalize().expect("canonical root")
    );
    assert!(matches!(loaded.source, ConfigSource::Project(_)));
    assert_eq!(loaded.source.kind(), "project");
    assert!(loaded.source.path().ends_with("fulcrum.toml"));

    let debug = format!("{:?}", loaded.config);
    let config = loaded.config;
    assert_eq!(config.model.base_url, "https://api.example.com/v1");
    assert_eq!(config.model.model, "test-model");
    assert_eq!(config.model.api_key.expose_secret(), "file-secret-key");
    assert_eq!(config.model.context_window, 64_000);
    assert_eq!(config.agent.max_iterations, 30);
    assert_eq!(config.runtime.bash_path, "");
    assert_eq!(config.runtime.default_timeout_seconds, 120);
    assert_eq!(config.runtime.max_timeout_seconds, 600);
    assert_eq!(config.runtime.max_capture_bytes, 1_048_576);
    assert_eq!(config.runtime.max_model_output_bytes, 65_536);
    assert_eq!(config.tools.search_limit, 100);
    assert_eq!(config.tools.search_timeout_seconds, 30);
    assert_eq!(config.tools.read_max_lines, 2_000);
    assert_eq!(config.tools.read_max_bytes, 51_200);
    assert_eq!(config.tools.read_max_line_chars, 2_000);
    assert!(config.ui.is_empty());
    assert!(config.keybinds.is_empty());

    assert!(debug.contains("[REDACTED]"), "{debug}");
    assert!(!debug.contains("file-secret-key"), "{debug}");
}

#[test]
fn preserves_raw_ui_and_keybind_tables_for_the_tui() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let contents = format!(
        "{}\n[ui]\ntheme = \"opencode\"\n\n[keybinds]\n\"session.new\" = \"<leader>n\"\n",
        base_config()
    );
    write_file(&root.join("fulcrum.toml"), &contents);

    let loaded = Config::load(&options_for(temp.path(), &root)).expect("config should load");
    assert_eq!(
        loaded.config.ui.get("theme"),
        Some(&toml::Value::String("opencode".to_owned()))
    );
    assert_eq!(
        loaded.config.keybinds.get("session.new"),
        Some(&toml::Value::String("<leader>n".to_owned()))
    );
}

#[test]
fn config_precedence_is_explicit_then_project_then_user_without_merging() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let user_config = temp.path().join("user-config").join("config.toml");
    let explicit = temp.path().join("explicit.toml");

    write_file(
        &root.join("fulcrum.toml"),
        &base_config().replace("test-model", "project-model"),
    );
    write_file(
        &user_config,
        &base_config().replace("test-model", "user-model"),
    );
    write_file(
        &explicit,
        &base_config().replace("test-model", "explicit-model"),
    );

    let mut options = options_for(temp.path(), &root);
    options.config = Some(explicit.clone());
    let loaded = Config::load(&options).expect("explicit config should load");
    assert_eq!(loaded.config.model.model, "explicit-model");
    assert!(matches!(loaded.source, ConfigSource::Explicit(_)));

    let mut options = options_for(temp.path(), &root);
    options.config = None;
    let loaded = Config::load(&options).expect("project config should load");
    assert_eq!(loaded.config.model.model, "project-model");
    assert!(matches!(loaded.source, ConfigSource::Project(_)));

    fs::remove_file(root.join("fulcrum.toml")).expect("remove project config");
    let loaded = Config::load(&options).expect("user config should load");
    assert_eq!(loaded.config.model.model, "user-model");
    assert!(matches!(loaded.source, ConfigSource::User(_)));

    // A higher-precedence file is used as a whole; missing fields never come from lower files.
    write_file(
        &explicit,
        &base_config().replace("context_window = 64000\n", ""),
    );
    let mut options = options_for(temp.path(), &root);
    options.config = Some(explicit);
    let error =
        Config::load(&options).expect_err("partial explicit file must not merge with user config");
    assert!(
        error.to_string().contains("model.context_window"),
        "{error}"
    );
}

#[test]
fn relative_cwd_and_relative_explicit_config_use_distinct_bases() {
    let temp = tempfile::tempdir().expect("tempdir");
    let nested = temp.path().join("nested").join("project");
    write_file(
        &nested.join("fulcrum.toml"),
        &base_config().replace("test-model", "project-model"),
    );
    let explicit = temp.path().join("explicit.toml");
    write_file(
        &explicit,
        &base_config().replace("test-model", "explicit-model"),
    );

    let mut options = LoadOptions {
        invocation_dir: temp.path().to_path_buf(),
        cwd: Some(PathBuf::from("nested/project")),
        config: None,
        env_api_key: None,
        user_config_dir: None,
    };
    let loaded = Config::load(&options).expect("relative cwd should load project config");
    assert_eq!(loaded.config.model.model, "project-model");
    assert_eq!(
        loaded.project_root,
        nested.canonicalize().expect("canonical nested")
    );

    options.config = Some(PathBuf::from("explicit.toml"));
    let loaded = Config::load(&options).expect("relative --config resolves from invocation dir");
    assert_eq!(loaded.config.model.model, "explicit-model");
    assert!(matches!(loaded.source, ConfigSource::Explicit(_)));
}

#[test]
fn env_api_key_overrides_file_and_empty_env_never_falls_back() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let loaded = load_with(&root, &base_config(), Some("env-secret-key")).expect("should load");
    assert_eq!(
        loaded.config.model.api_key.expose_secret(),
        "env-secret-key"
    );
    assert!(!format!("{:?}", loaded).contains("env-secret-key"));
    assert!(!format!("{:?}", loaded).contains("file-secret-key"));

    let error = load_with(&root, &base_config(), Some("   ")).expect_err("blank env key must fail");
    let text = error.to_string();
    assert!(text.contains("model.api_key"), "{text}");
    assert!(text.contains("FULCRUM_API_KEY is set but empty"), "{text}");
    assert!(!text.contains("file-secret-key"), "{text}");
}

#[test]
fn missing_api_key_reports_configuration_error() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let contents = base_config().replace("file-secret-key", "");
    let error = load_with(&root, &contents, None).expect_err("missing API key must fail");
    let text = error.to_string();
    assert!(text.contains("model.api_key"), "{text}");
    assert!(text.contains("FULCRUM_API_KEY"), "{text}");
}

#[test]
fn validation_errors_name_the_field() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let base = base_config();

    let cases: Vec<(String, &str)> = vec![
        ("[agent]\nmax_iterations = 1\n".to_owned(), "model"),
        (
            base.replace("base_url = \"https://api.example.com/v1\"\n", ""),
            "model.base_url",
        ),
        (
            base.replace("https://api.example.com/v1", "ftp://example.com/v1"),
            "model.base_url",
        ),
        (
            base.replace(
                "https://api.example.com/v1",
                "https://api.example.com/bad path",
            ),
            "model.base_url",
        ),
        (
            base.replace("model = \"test-model\"", "model = \"   \""),
            "model.model",
        ),
        (
            base.replace("context_window = 64000", "context_window = 0"),
            "model.context_window",
        ),
        (
            format!("{base}\n[agent]\nmax_iterations = 0\n"),
            "agent.max_iterations",
        ),
        (
            format!(
                "{base}\n[runtime]\ndefault_timeout_seconds = 700\nmax_timeout_seconds = 600\n"
            ),
            "runtime.default_timeout_seconds",
        ),
        (
            format!("{base}\n[runtime]\nmax_capture_bytes = 1024\nmax_model_output_bytes = 2048\n"),
            "runtime.max_model_output_bytes",
        ),
        (
            format!("{base}\n[tools]\nsearch_limit = 0\n"),
            "tools.search_limit",
        ),
        (
            format!("{base}\n[tools]\nsearch_timeout_seconds = 0\n"),
            "tools.search_timeout_seconds",
        ),
        (
            format!("{base}\n[tools]\nread_max_lines = 0\n"),
            "tools.read_max_lines",
        ),
        (
            format!("{base}\n[tools]\nread_max_bytes = 0\n"),
            "tools.read_max_bytes",
        ),
        (
            format!("{base}\n[tools]\nread_max_line_chars = 0\n"),
            "tools.read_max_line_chars",
        ),
    ];

    for (contents, expected_field) in cases {
        let generated = load_with(&root, &contents, None).expect_err("config should be rejected");
        let text = generated.to_string();
        assert!(
            text.contains(expected_field),
            "expected {expected_field:?} in error: {text}"
        );
        assert!(!text.contains("file-secret-key"), "key leaked: {text}");
    }
}

#[test]
fn unknown_fields_are_rejected_without_echoing_the_file() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    let contents = base_config().replace(
        "context_window = 64000",
        "context_window = 64000\nsurprise = \"value\"",
    );
    let error = load_with(&root, &contents, None).expect_err("unknown field must fail");
    let text = error.to_string();
    assert!(text.contains("unknown field"), "{text}");
    assert!(text.contains("surprise"), "{text}");
    assert!(!text.contains("file-secret-key"), "{text}");
}

#[test]
fn api_keys_never_appear_in_syntax_or_type_errors() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");

    let unterminated = base_config().replace(
        "api_key = \"file-secret-key\"",
        "api_key = \"sk-syntax-secret-unterminated",
    );
    let error = load_with(&root, &unterminated, None).expect_err("syntax error must fail");
    let text = error.to_string();
    assert!(text.contains("invalid TOML at line"), "{text}");
    assert!(text.contains("column"), "{text}");
    assert!(!text.contains("sk-syntax-secret"), "{text}");
    assert!(!text.contains("unterminated"), "{text}");

    let wrong_type = base_config().replace(
        "api_key = \"file-secret-key\"",
        "api_key = [\"sk-array-secret-1\", \"sk-array-secret-2\"]",
    );
    let error =
        load_with(&root, &wrong_type, Some("sk-env-secret")).expect_err("wrong type must fail");
    let text = error.to_string();
    assert!(text.contains("model.api_key"), "{text}");
    assert!(text.contains("must be a string"), "{text}");
    assert!(!text.contains("sk-array-secret"), "{text}");
    assert!(!text.contains("sk-env-secret"), "{text}");
}

#[test]
fn missing_configs_and_invalid_roots_are_reported() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    fs::create_dir_all(&root).expect("create empty project");

    let error = Config::load(&options_for(temp.path(), &root)).expect_err("no config found");
    let text = error.to_string();
    assert!(text.contains("no configuration file found"), "{text}");
    assert!(text.contains("fulcrum.toml"), "{text}");

    let mut options = options_for(temp.path(), &root);
    options.config = Some(temp.path().join("missing.toml"));
    let error = Config::load(&options).expect_err("missing explicit config");
    assert!(
        matches!(error, ConfigError::ConfigFileNotFound { .. }),
        "{error}"
    );

    let file_as_root = root.join("not-a-dir.txt");
    write_file(&file_as_root, "x");
    let mut options = options_for(temp.path(), &file_as_root);
    options.config = Some(PathBuf::from("whatever"));
    let error = Config::load(&options).expect_err("file project root must fail");
    assert!(
        matches!(error, ConfigError::ProjectRootNotDirectory { .. }),
        "{error}"
    );

    let missing_root = root.join("missing-dir");
    let options = options_for(temp.path(), &missing_root);
    let error = Config::load(&options).expect_err("missing project root must fail");
    assert!(
        matches!(error, ConfigError::ProjectRootNotFound { .. }),
        "{error}"
    );
}

#[test]
fn config_path_that_is_a_directory_is_rejected() {
    let temp = tempfile::tempdir().expect("tempdir");
    let root = temp.path().join("project");
    write_file(&root.join("fulcrum.toml"), &base_config());
    let directory_as_config = temp.path().join("config-dir");
    fs::create_dir_all(&directory_as_config).expect("create dir");

    let mut options = options_for(temp.path(), &root);
    options.config = Some(directory_as_config);
    let error = Config::load(&options).expect_err("directory as config must fail");
    assert!(
        matches!(error, ConfigError::ConfigPathNotFile { .. }),
        "{error}"
    );
}

#[test]
fn repository_example_config_is_valid_with_env_api_key() {
    let example = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .join("config.example.toml");
    let temp = tempfile::tempdir().expect("tempdir");
    let options = LoadOptions {
        invocation_dir: temp.path().to_path_buf(),
        cwd: Some(temp.path().to_path_buf()),
        config: Some(example),
        env_api_key: Some("sk-example-key".to_owned()),
        user_config_dir: None,
    };

    let loaded = Config::load(&options).expect("example config should load");
    assert_eq!(loaded.config.model.model, "your-model");
    assert_eq!(loaded.config.model.context_window, 128_000);
    assert_eq!(loaded.config.agent.max_iterations, 30);
    assert_eq!(loaded.config.runtime.default_timeout_seconds, 120);
    assert_eq!(loaded.config.runtime.max_timeout_seconds, 600);
    assert_eq!(loaded.config.tools.read_max_lines, 2_000);
    assert_eq!(
        loaded.config.ui.get("theme"),
        Some(&toml::Value::String("opencode".to_owned()))
    );
    assert!(!format!("{:?}", loaded).contains("sk-example-key"));
}
