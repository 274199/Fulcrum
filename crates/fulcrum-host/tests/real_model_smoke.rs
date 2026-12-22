use fulcrum_host::config::{Config, LoadOptions};
use fulcrum_host::model::{ChatMessage, ModelClient, ModelClientOptions, ModelRequest};
use std::path::PathBuf;
use tokio_util::sync::CancellationToken;

/// Manual connectivity smoke test. Not part of the default `cargo test` run.
///
/// Uses `FULCRUM_API_KEY` plus either a project/user config or the file named by
/// `FULCRUM_REAL_CONFIG`. The API key is never printed.
#[tokio::test]
#[ignore = "requires a real model config and FULCRUM_API_KEY"]
async fn real_model_smoke() {
    let invocation_dir = std::env::current_dir().expect("current directory");
    let config = std::env::var_os("FULCRUM_REAL_CONFIG").map(PathBuf::from);
    let env_api_key = std::env::var("FULCRUM_API_KEY").ok();

    let loaded = Config::load(&LoadOptions {
        invocation_dir,
        cwd: None,
        config,
        env_api_key,
        user_config_dir: None,
    })
    .expect("load a real config via FULCRUM_REAL_CONFIG or ./fulcrum.toml and set FULCRUM_API_KEY");

    let client = ModelClient::from_config(&loaded.config.model, ModelClientOptions::default())
        .expect("build model client");
    let request = ModelRequest::new(vec![
        ChatMessage::system("You are a connectivity probe. Reply with exactly: pong."),
        ChatMessage::user("ping"),
    ]);

    let response = client
        .start_stream(&request, CancellationToken::new())
        .await
        .expect("start real model stream")
        .collect_response()
        .await
        .expect("complete real model stream");

    println!("model: {}", loaded.config.model.model);
    println!("text: {}", response.text);
    println!("finish_reason: {:?}", response.finish_reason);
    println!("usage: {:?}", response.usage);
    assert!(
        !response.text.trim().is_empty(),
        "model returned empty text"
    );
}
