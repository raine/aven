mod common;

use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread;

use common::{TestEnv, TestServer};

fn write_server_config(env: &TestEnv, text: &str) -> std::path::PathBuf {
    let path = env.path("server/server.yaml");
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(&path, text).unwrap();
    path
}

#[test]
fn ai_administrator_inspection_does_not_require_a_database() {
    let env = TestEnv::new();
    // The server ignores the client config entirely, even when it is invalid.
    env.write_config("tui: {unclosed\n");

    let providers = env.aven_config(["server", "ai", "providers"]);
    assert!(providers.status.success());
    assert!(String::from_utf8_lossy(&providers.stdout).contains("chatgpt auth=oauth"));

    let status = env.aven_config(["server", "ai", "status", "--json"]);
    assert!(status.status.success());
    assert!(String::from_utf8_lossy(&status.stdout).contains("\"status\": \"unconfigured\""));
}

#[test]
fn server_config_beside_the_data_is_overridden_by_environment() {
    let env = TestEnv::new();
    let config = write_server_config(&env, "ai:\n  provider: ollama\n  model: file-model\n");
    let data = config.with_file_name("sync-server.sqlite");

    let status = env.aven_config_env(
        [
            "server".as_ref(),
            "ai".as_ref(),
            "status".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
        ],
        [("AVEN_AI_MODEL", "env-model")],
    );
    let stdout = String::from_utf8_lossy(&status.stdout);
    assert!(status.status.success(), "{stdout}");
    assert!(
        stdout.contains("Provider:     ollama (server.yaml)\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Model:        env-model (AVEN_AI_MODEL)\n"),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!("Config:       {}\n", config.display())),
        "{stdout}"
    );
    assert!(stdout.contains("Status:       ready\n"), "{stdout}");
    assert!(stdout.contains("not the running server"), "{stdout}");

    let json = env.aven_config_env(
        [
            "server".as_ref(),
            "ai".as_ref(),
            "status".as_ref(),
            "--json".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
        ],
        [("AVEN_AI_MODEL", "env-model")],
    );
    let json: serde_json::Value = serde_json::from_slice(&json.stdout).unwrap();
    assert_eq!(json["provider"], "ollama");
    assert_eq!(json["provider_source"], "file");
    assert_eq!(json["model"], "env-model");
    assert_eq!(json["model_source"], "env");
    assert_eq!(json["config_path"], config.display().to_string());
    assert_eq!(
        json["credentials_dir"],
        config
            .with_file_name("private")
            .join("ai")
            .display()
            .to_string()
    );

    let other = env.path("elsewhere.yaml");
    let status = env.aven_config_env(
        [
            "server".as_ref(),
            "ai".as_ref(),
            "status".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
        ],
        [("AVEN_SERVER_CONFIG", other.as_os_str())],
    );
    assert!(String::from_utf8_lossy(&status.stdout).contains("Provider:     not set\n"));
}

fn server_ai<'a>(
    env: &TestEnv,
    config: &std::path::Path,
    args: impl IntoIterator<Item = &'a str>,
    envs: &[(&str, &str)],
) -> std::process::Output {
    let mut command = vec!["server".to_string(), "ai".to_string()];
    command.extend(args.into_iter().map(str::to_string));
    command.extend(["--config".to_string(), config.display().to_string()]);
    env.aven_config_env(command, envs.iter().copied())
}

#[test]
fn login_explains_choices_and_logout_removes_stored_credentials() {
    let env = TestEnv::new();
    let config = write_server_config(&env, "");

    let choices = server_ai(&env, &config, ["login"], &[]);
    let stdout = String::from_utf8_lossy(&choices.stdout);
    assert!(choices.status.success(), "{stdout}");
    assert!(stdout.contains("aven server ai login chatgpt"), "{stdout}");
    assert!(stdout.contains("aven server ai login copilot"), "{stdout}");

    let api_key = server_ai(&env, &config, ["login", "openai"], &[]);
    let stdout = String::from_utf8_lossy(&api_key.stdout);
    assert!(api_key.status.success(), "{stdout}");
    assert!(stdout.contains("OPENAI_API_KEY"), "{stdout}");
    assert!(stdout.contains("restart"), "{stdout}");

    let stored = config.with_file_name("private").join("ai/chatgpt");
    fs::create_dir_all(&stored).unwrap();
    fs::write(stored.join("auth.json"), "{}").unwrap();
    let logout = server_ai(&env, &config, ["logout", "chatgpt"], &[]);
    let stdout = String::from_utf8_lossy(&logout.stdout);
    assert!(logout.status.success(), "{stdout}");
    assert!(!stored.exists());
    assert!(stdout.contains("Restart the server"), "{stdout}");
    assert!(stdout.contains("does not revoke"), "{stdout}");

    let again = server_ai(&env, &config, ["logout", "chatgpt"], &[]);
    assert!(String::from_utf8_lossy(&again.stdout).contains("No stored ChatGPT credentials"));
}

/// Serves one canned Ollama chat reply per connection and returns the bodies.
fn ollama_stub(
    replies: Vec<serde_json::Value>,
) -> (String, thread::JoinHandle<Vec<serde_json::Value>>) {
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let endpoint = format!("http://{}", upstream.local_addr().unwrap());
    let handle = thread::spawn(move || {
        let mut requests = Vec::new();
        for message in replies {
            let mut stream = accept_post(&upstream);
            let request = read_http_request(&mut stream);
            let split = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let request: serde_json::Value = serde_json::from_slice(&request[split..]).unwrap();
            assert_eq!(request["stream"], true);
            requests.push(request);
            let body = serde_json::json!({"model":"fixture-model", "created_at":"2026-10-19T00:00:00Z", "message":message, "done":true, "prompt_eval_count":10, "eval_count":5}).to_string() + "\n";
            write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
        requests
    });
    (endpoint, handle)
}

fn ollama_config(env: &TestEnv, endpoint: &str) -> std::path::PathBuf {
    write_server_config(
        env,
        &format!("ai:\n  provider: ollama\n  model: fixture-model\n  endpoint: {endpoint}\n"),
    )
}

#[test]
fn check_runs_a_tool_call_and_replays_the_result() {
    let env = TestEnv::new();
    let (endpoint, stub) = ollama_stub(vec![
        serde_json::json!({"role":"assistant", "content":"", "tool_calls":[{"function":{"name":"aven_check_lookup", "arguments":{"key":"status"}}}]}),
        serde_json::json!({"role":"assistant", "content":"response-body-marker"}),
    ]);
    let config = ollama_config(&env, &endpoint);

    let output = server_ai(&env, &config, ["check"], &[]);
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(stdout.contains("✓ configuration"), "{stdout}");
    assert!(stdout.contains("✓ tool_call"), "{stdout}");
    assert!(stdout.contains("✓ tool_result"), "{stdout}");
    assert!(
        stdout.contains("Tool calling works (20 input, 10 output tokens)"),
        "{stdout}"
    );
    assert!(!stdout.contains("response-body-marker"), "{stdout}");
    assert_eq!(
        stdout.matches("not the running server").count(),
        1,
        "{stdout}"
    );

    let requests = stub.join().unwrap();
    assert_eq!(
        requests[0]["tools"][0]["function"]["name"],
        "aven_check_lookup"
    );
    let messages = requests[1]["messages"].as_array().unwrap();
    assert_eq!(
        messages[messages.len() - 2]["tool_calls"][0]["function"]["arguments"]["key"],
        "status"
    );
    assert_eq!(messages.last().unwrap()["role"], "tool");
    assert_eq!(messages.last().unwrap()["tool_name"], "aven_check_lookup");
}

#[test]
fn check_fails_when_the_model_or_integration_cannot_call_tools() {
    let env = TestEnv::new();
    let (endpoint, stub) = ollama_stub(vec![
        serde_json::json!({"role":"assistant", "content":"response-body-marker"}),
    ]);
    let config = ollama_config(&env, &endpoint);
    let output = server_ai(&env, &config, ["check", "--json"], &[]);
    assert!(!output.status.success());
    stub.join().unwrap();
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(!stdout.contains("response-body-marker"), "{stdout}");
    let report: serde_json::Value = serde_json::from_slice(&output.stdout).unwrap();
    assert_eq!(report["ok"], false);
    assert_eq!(report["steps"][0]["step"], "configuration");
    assert_eq!(report["steps"][1]["step"], "tool_call");
    assert_eq!(report["steps"][1]["error"], "no_tool_call");
    assert!(
        report["steps"][1]["hint"]
            .as_str()
            .unwrap()
            .contains("restart the server")
    );

    // This integration drops tools, so the check stops before any request.
    let config = write_server_config(
        &env,
        "ai:\n  provider: hyperbolic\n  model: fixture-model\n",
    );
    let output = server_ai(
        &env,
        &config,
        ["check"],
        &[("HYPERBOLIC_API_KEY", "secret-key-marker")],
    );
    assert!(!output.status.success());
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(stdout.contains("✗ tool_call"), "{stdout}");
    assert!(stdout.contains("unsupported_capability"), "{stdout}");
    assert!(stdout.contains("tools=true"), "{stdout}");
    assert!(!stdout.contains("secret-key-marker"), "{stdout}");
}

#[test]
fn setup_writes_the_ai_block_checks_and_explains_the_restart() {
    let env = TestEnv::new();
    let config = write_server_config(
        &env,
        "# my server\nai:\n  provider: chatgpt\n  model: old\n  timeout_seconds: 90\n\n# images\nattachments:\n  grace_days: 3\n",
    );

    let refused = server_ai(&env, &config, ["setup"], &[]);
    assert!(!refused.status.success());
    assert!(
        String::from_utf8_lossy(&refused.stderr).contains("pass --provider and --model"),
        "{}",
        String::from_utf8_lossy(&refused.stderr)
    );
    let refused = server_ai(
        &env,
        &config,
        ["setup", "--provider", "perplexity", "--model", "m"],
        &[],
    );
    assert!(String::from_utf8_lossy(&refused.stderr).contains("cannot carry tool calls"));

    let (endpoint, stub) = ollama_stub(vec![
        serde_json::json!({"role":"assistant", "content":"", "tool_calls":[{"function":{"name":"aven_check_lookup", "arguments":{"key":"status"}}}]}),
        serde_json::json!({"role":"assistant", "content":"done"}),
    ]);
    let output = server_ai(
        &env,
        &config,
        [
            "setup",
            "--provider",
            "ollama",
            "--model",
            "fixture-model",
            "--endpoint",
            &endpoint,
        ],
        &[("INVOCATION_ID", "")],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    stub.join().unwrap();
    assert_eq!(
        fs::read_to_string(&config).unwrap(),
        format!(
            "# my server\nai:\n  provider: ollama\n  model: fixture-model\n  timeout_seconds: 90\n  endpoint: {endpoint}\n\n# images\nattachments:\n  grace_days: 3\n"
        )
    );
    assert!(stdout.contains("✓ tool_result"), "{stdout}");
    assert!(stdout.contains("Restart the"), "{stdout}");
}

#[test]
fn setup_for_an_api_key_provider_explains_the_key_and_warns_about_overrides() {
    let env = TestEnv::new();
    let config = env.path("fresh/server.yaml");

    let output = server_ai(
        &env,
        &config,
        [
            "setup",
            "--provider",
            "openai",
            "--model",
            "gpt-4.1-mini",
            "--yes",
        ],
        &[("OPENAI_API_KEY", ""), ("AVEN_AI_MODEL", "other")],
    );
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(output.status.success(), "{stdout}");
    assert!(
        stdout.contains("Warning: AVEN_AI_MODEL is set in this shell"),
        "{stdout}"
    );
    assert!(
        stdout.contains("openai reads OPENAI_API_KEY from the server's own environment"),
        "{stdout}"
    );
    assert!(
        stdout.contains("Skipped the check because OPENAI_API_KEY is not set"),
        "{stdout}"
    );
    let text = fs::read_to_string(&config).unwrap();
    assert!(text.starts_with("# Aven server configuration."), "{text}");
    assert!(
        text.ends_with("\nai:\n  provider: openai\n  model: gpt-4.1-mini\n"),
        "{text}"
    );
}

#[tokio::test]
async fn server_without_credentials_logs_why_ai_is_unavailable() {
    let env = TestEnv::new();
    let config = write_server_config(&env, "ai:\n  provider: anthropic\n  model: fixture-model\n");
    let vault = aven_core::test_support::PublishedVault::new().await;
    let server = TestServer::start_prepared_with_env(
        &env,
        vault.db.path(),
        [
            ("AVEN_SERVER_CONFIG", config.as_os_str()),
            ("ANTHROPIC_API_KEY", std::ffi::OsStr::new("")),
        ],
    );
    let output = server.output();
    assert!(output.contains(&config.display().to_string()), "{output}");
    assert!(
        output.contains("ai status=authentication_required provider=anthropic model=fixture-model hint=\"set ANTHROPIC_API_KEY in the server's environment, then restart the server\""),
        "{output}"
    );
}

#[test]
fn invalid_server_config_fails_startup_naming_the_key() {
    let env = TestEnv::new();
    let config = write_server_config(&env, "attachments:\n  grace_dayz: 3\n");
    let output = env.aven_config([
        "server".as_ref(),
        "--data".as_ref(),
        env.path("missing.sqlite").as_os_str(),
        "--config".as_ref(),
        config.as_os_str(),
    ]);
    assert!(!output.status.success());
    let stderr = String::from_utf8_lossy(&output.stderr);
    assert!(stderr.contains("grace_dayz"), "{stderr}");
    assert!(stderr.contains("server.yaml"), "{stderr}");
}

#[test]
fn server_setup_writes_a_commented_template_once() {
    let env = TestEnv::new();
    let data = env.path("server/sync-server.sqlite");
    let setup = || {
        env.aven_config([
            "server".as_ref(),
            "setup".as_ref(),
            "--url".as_ref(),
            "http://127.0.0.1:3746".as_ref(),
            "--data".as_ref(),
            data.as_os_str(),
        ])
    };
    let first = setup();
    assert!(first.status.success());
    let template = env.path("server/server.yaml");
    let text = fs::read_to_string(&template).unwrap();
    assert!(text.contains("# ai:"));
    assert!(String::from_utf8_lossy(&first.stdout).contains("(commented template)"));

    fs::write(&template, "ai:\n  provider: ollama\n  model: kept\n").unwrap();
    assert!(setup().status.success());
    assert!(fs::read_to_string(&template).unwrap().contains("kept"));
}

#[tokio::test]
async fn unconfigured_ai_is_authenticated_bounded_and_does_not_block_sync_server() {
    let env = TestEnv::new();
    env.write_config("");
    let vault = aven_core::test_support::PublishedVault::new().await;
    let credential = hex::encode(vault.seed.bearer().expose());
    let server = TestServer::start_prepared_with_env(
        &env,
        vault.db.path(),
        std::iter::empty::<(&str, &str)>(),
    );
    let url = server.url.clone();
    let client = reqwest::Client::new();

    let unauthenticated = client
        .get(format!("{url}/ai/capabilities"))
        .send()
        .await
        .unwrap();
    assert_eq!(unauthenticated.status(), reqwest::StatusCode::UNAUTHORIZED);

    let capabilities = client
        .get(format!("{url}/ai/capabilities"))
        .bearer_auth(&credential)
        .send()
        .await
        .unwrap();
    assert_eq!(capabilities.status(), reqwest::StatusCode::OK);
    let body: serde_json::Value = capabilities.json().await.unwrap();
    assert_eq!(body["status"], "unconfigured");
    assert_eq!(body["completion_contract"], 1);
    assert_eq!(body["limits"]["max_request_bytes"], 524_288);
    assert_eq!(body["transcription"]["contract"], 1);
    assert_eq!(body["transcription"]["status"], "unconfigured");
    assert_eq!(body["transcription"]["audio_format"], "audio/mp4");

    let audio = b"\0\0\0\x18ftypM4A \0\0\0\0".to_vec();
    let transcription = client
        .post(format!("{url}/ai/transcriptions"))
        .header("content-type", "audio/mp4")
        .body(audio.clone())
        .send()
        .await
        .unwrap();
    assert_eq!(transcription.status(), reqwest::StatusCode::UNAUTHORIZED);
    let transcription = client
        .post(format!("{url}/ai/transcriptions"))
        .bearer_auth(&credential)
        .header("content-type", "audio/mp4")
        .body(audio)
        .send()
        .await
        .unwrap();
    assert_eq!(
        transcription.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(transcription.headers()["cache-control"], "no-store");
    assert_eq!(
        transcription.json::<serde_json::Value>().await.unwrap()["error"]["category"],
        "unconfigured"
    );

    let completion = client
        .post(format!("{url}/ai/completions/stream"))
        .bearer_auth(&credential)
        .json(&serde_json::json!({
            "request_id": "test-1",
            "messages": [{"role": "user", "content": [{"type": "text", "text": "hello"}]}],
            "output": {"type": "json_schema", "schema": {"type": "object"}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(
        completion.status(),
        reqwest::StatusCode::SERVICE_UNAVAILABLE
    );
    assert_eq!(
        completion.json::<serde_json::Value>().await.unwrap()["error"]["category"],
        "unconfigured"
    );

    let valid = serde_json::json!({
        "request_id": "boundary", "messages": [{"role": "user", "content": [{"type":"text", "text":"hi"}]}], "output":{"type":"text"}
    }).to_string();
    for (size, expected) in [(524_288, "unconfigured"), (524_289, "invalid_request")] {
        let padded = format!("{}{}", valid, " ".repeat(size - valid.len()));
        let response = client
            .post(format!("{url}/ai/completions/stream"))
            .bearer_auth(&credential)
            .header("content-type", "application/json")
            .body(padded)
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.json::<serde_json::Value>().await.unwrap()["error"]["category"],
            expected
        );
    }

    drop(server);
}

#[tokio::test]
async fn synthetic_json_schema_completion_uses_the_generic_service() {
    let env = TestEnv::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let stub = thread::spawn(move || {
        let mut stream = accept_post(&upstream);
        let request = read_http_request(&mut stream);
        let request_text = String::from_utf8_lossy(&request);
        assert!(request_text.starts_with("POST /api/chat "));
        assert!(request_text.contains("generic color"));
        assert!(!request_text.contains("task"));
        let body = serde_json::json!({
            "model": "stub-model",
            "created_at": "2026-09-17T00:00:00Z",
            "message": {"role": "assistant", "content": "{\"color\":\"blue\"}"},
            "done": true,
            "done_reason": "stop",
            "prompt_eval_count": 9,
            "eval_count": 5
        })
        .to_string()
            + "\n";
        write!(
            stream,
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}",
            body.len(),
            body
        )
        .unwrap();
    });

    let config = write_server_config(
        &env,
        &format!(
            "ai:\n  provider: ollama\n  model: stub-model\n  endpoint: http://{upstream_addr}\n"
        ),
    );
    fs::write(env.path("server/private"), "not a directory").unwrap();
    let vault = aven_core::test_support::PublishedVault::new().await;
    let credential = hex::encode(vault.seed.bearer().expose());
    let server = TestServer::start_prepared_with_env(
        &env,
        vault.db.path(),
        [("AVEN_SERVER_CONFIG", &config)],
    );
    let response = reqwest::Client::new()
        .post(format!("{}/ai/completions/stream", server.url))
        .bearer_auth(&credential)
        .json(&serde_json::json!({
            "request_id": "synthetic-1",
            "messages": [
                {"role": "system", "content": [{"type": "text", "text": "Return a generic color object."}]},
                {"role": "user", "content": [{"type": "text", "text": "Choose blue."}]}
            ],
            "output": {"type": "json_schema", "schema": {"type": "object", "properties": {"color": {"type": "string"}}, "required": ["color"]}}
        }))
        .send()
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::OK);
    let body = completion_from_sse(response).await;
    assert_eq!(body["request_id"], "synthetic-1");
    assert_eq!(
        body["message"]["content"][0]["text"],
        "{\"color\":\"blue\"}"
    );
    assert_eq!(body["usage"]["output_tokens"], 5);

    stub.join().unwrap();
    drop(server);
}

#[tokio::test]
async fn ai_requires_a_device_credential_even_on_loopback() {
    let env = TestEnv::new();
    env.write_config("");
    let vault = aven_core::test_support::PublishedVault::new().await;
    let credential = hex::encode(vault.seed.bearer().expose());
    let server = TestServer::start_prepared_with_env(
        &env,
        vault.db.path(),
        std::iter::empty::<(&str, &str)>(),
    );

    let response = reqwest::get(format!("{}/ai/capabilities", server.url))
        .await
        .unwrap();
    assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
    let authorized = reqwest::Client::new()
        .get(format!("{}/ai/capabilities", server.url))
        .bearer_auth(&credential)
        .send()
        .await
        .unwrap();
    assert_eq!(authorized.status(), reqwest::StatusCode::OK);

    drop(server);
}

/// Accepts the next POST, dropping other connections: port scanners on the
/// machine, such as chasm's preview detection, also probe new listeners.
fn accept_post(listener: &TcpListener) -> std::net::TcpStream {
    loop {
        let (stream, _) = listener.accept().unwrap();
        let mut first = [0];
        if matches!(stream.peek(&mut first), Ok(1)) && first == *b"P" {
            return stream;
        }
    }
}

fn read_http_request(stream: &mut std::net::TcpStream) -> Vec<u8> {
    let mut request = Vec::new();
    let mut buffer = [0u8; 4096];
    loop {
        let read = stream.read(&mut buffer).unwrap();
        assert!(read > 0, "upstream closed before completing request");
        request.extend_from_slice(&buffer[..read]);
        if request.windows(4).any(|window| window == b"\r\n\r\n") {
            let headers = String::from_utf8_lossy(&request);
            let content_length = headers
                .lines()
                .find_map(|line| {
                    line.to_ascii_lowercase()
                        .strip_prefix("content-length: ")
                        .and_then(|value| value.trim().parse::<usize>().ok())
                })
                .unwrap_or(0);
            let header_end = request
                .windows(4)
                .position(|window| window == b"\r\n\r\n")
                .unwrap()
                + 4;
            while request.len() < header_end + content_length {
                let read = stream.read(&mut buffer).unwrap();
                assert!(read > 0, "upstream closed before completing request");
                request.extend_from_slice(&buffer[..read]);
            }
            break;
        }
    }
    request
}

#[tokio::test]
async fn agent_turn_replays_native_calls_and_named_results_without_logging_content() {
    let env = TestEnv::new();
    let upstream = TcpListener::bind("127.0.0.1:0").unwrap();
    let upstream_addr = upstream.local_addr().unwrap();
    let stub = thread::spawn(move || {
        for round in 0..2 {
            let mut stream = accept_post(&upstream);
            stream
                .set_read_timeout(Some(std::time::Duration::from_secs(10)))
                .unwrap();
            let request = read_http_request(&mut stream);
            let split = request.windows(4).position(|w| w == b"\r\n\r\n").unwrap() + 4;
            let request: serde_json::Value = serde_json::from_slice(&request[split..]).unwrap();
            assert_eq!(request["model"], "fixture-model");
            assert_eq!(request["tools"][0]["function"]["name"], "search_tasks");
            if round == 1 {
                let messages = request["messages"].as_array().unwrap();
                assert_eq!(
                    messages[messages.len() - 2]["tool_calls"][0]["function"]["arguments"]["query"],
                    "argument-marker"
                );
                assert_eq!(messages.last().unwrap()["role"], "tool");
                assert_eq!(messages.last().unwrap()["tool_name"], "search_tasks");
                assert_eq!(messages.last().unwrap()["content"], "tool-result-marker");
            }
            let message = if round == 0 {
                serde_json::json!({"role":"assistant", "content":"", "tool_calls":[{"function":{"name":"search_tasks", "arguments":{"query":"argument-marker"}}}]})
            } else {
                serde_json::json!({"role":"assistant", "content":"generated-marker"})
            };
            let body = serde_json::json!({"model":"fixture-model", "created_at":"2026-10-18T00:00:00Z", "message":message, "done":true, "prompt_eval_count":10, "eval_count":5}).to_string() + "\n";
            write!(stream, "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{}", body.len(), body).unwrap();
        }
    });
    let config = write_server_config(
        &env,
        &format!(
            "ai:\n  provider: ollama\n  model: fixture-model\n  endpoint: http://{upstream_addr}\n"
        ),
    );
    let vault = aven_core::test_support::PublishedVault::new().await;
    let credential = hex::encode(vault.seed.bearer().expose());
    let server = TestServer::start_prepared_with_env(
        &env,
        vault.db.path(),
        [
            ("RUST_LOG", std::ffi::OsStr::new("debug")),
            ("AVEN_SERVER_CONFIG", config.as_os_str()),
        ],
    );
    let client = reqwest::Client::new();
    let capabilities: serde_json::Value = client
        .get(format!("{}/ai/capabilities", server.url))
        .bearer_auth(&credential)
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    assert_eq!(capabilities["features"]["tools"], true);
    let mut request = serde_json::json!({
        "request_id":"turn-1", "messages":[{"role":"user", "content":[{"type":"text", "text":"prompt-marker"}]}],
        "tools":[{"name":"search_tasks", "description":"schema-marker", "parameters":{"type":"object", "properties":{"query":{"type":"string"}}}}],
        "output":{"type":"text"}
    });
    let first = client
        .post(format!("{}/ai/completions/stream", server.url))
        .bearer_auth(&credential)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(first.status(), reqwest::StatusCode::OK);
    let first = completion_from_sse(first).await;
    assert_eq!(first["finish_reason"], "tool_calls");
    let id = first["message"]["content"][0]["id"].as_str().unwrap();
    request["messages"].as_array_mut().unwrap().extend([
        first["message"].clone(),
        serde_json::json!({"role":"tool", "content":[{"type":"tool_result", "call_id":id, "name":"search_tasks", "output":"tool-result-marker"}]}),
    ]);
    request["request_id"] = serde_json::json!("turn-2");
    let second = client
        .post(format!("{}/ai/completions/stream", server.url))
        .bearer_auth(&credential)
        .json(&request)
        .send()
        .await
        .unwrap();
    assert_eq!(second.status(), reqwest::StatusCode::OK);
    let second = completion_from_sse(second).await;
    assert_eq!(second["finish_reason"], "stop");
    assert_eq!(second["message"]["content"][0]["text"], "generated-marker");
    stub.join().unwrap();
    for secret in [
        "prompt-marker",
        "schema-marker",
        "argument-marker",
        "tool-result-marker",
        "generated-marker",
    ] {
        assert!(!server.output().contains(secret));
    }
}

#[tokio::test]
async fn ai_accepts_only_current_device_credentials_and_hides_revocation() {
    use aven_core::sync::seed_claim::{
        membership::{Device, Invitation, Joiner, Membership},
        peer::Authentication,
    };
    let env = TestEnv::new();
    let old_token = "99".repeat(32);
    env.write_config(&format!("sync:\n  auth_token: {old_token:?}\n"));
    let vault = aven_core::test_support::PublishedVault::new().await;
    let initial = Membership::from_publication(
        vault.seed.genesis(),
        &vault.package.descriptor,
        vault.publication.record(),
    )
    .unwrap();
    let seed_device = vault.seed.genesis().device_id();
    let seed_auth = Authentication {
        vault: initial.genesis().context().vault_id,
        genesis: initial.genesis().commitment(),
        device: seed_device,
        head: initial.head(),
        bearer: vault.seed.bearer(),
    };
    let (invitation, declaration) = Device::seed(&vault.seed)
        .prepare_invitation(&initial, 3700)
        .unwrap();
    let peer = Joiner::generate(
        Invitation::from_protected_storage(&invitation.protected_storage_bytes()).unwrap(),
    )
    .unwrap();
    let record = Device::seed(&vault.seed)
        .prepare_admission(
            &initial,
            &declaration,
            &invitation,
            peer.request(),
            &initial.verify_initial_key(&vault.key).unwrap(),
        )
        .unwrap();
    vault
        .db
        .register_membership_invitation_at(&seed_auth, declaration.record(), 100)
        .await
        .unwrap();
    vault
        .db
        .post_membership_request_at(seed_auth.vault, declaration.handle(), peer.request(), 100)
        .await
        .unwrap();
    vault
        .db
        .admit_membership_device_at(&seed_auth, declaration.handle(), &record, 101)
        .await
        .unwrap();
    let membership = initial
        .append(declaration.record(), peer.request(), &record)
        .unwrap();
    let credential = hex::encode(vault.seed.bearer().expose());
    let peer_credential = hex::encode(peer.bearer().expose());
    let server =
        TestServer::start_prepared_with_env(&env, vault.db.path(), [("RUST_LOG", "debug")]);
    let client = reqwest::Client::new();
    let request = |path: &str| {
        if path == "/ai/capabilities" {
            client.get(format!("{}{path}", server.url))
        } else {
            client.post(format!("{}{path}", server.url)).json(&serde_json::json!({
                "request_id":"auth-test", "messages":[{"role":"user", "content":[{"type":"text", "text":"hello"}]}], "output":{"type":"text"}
            }))
        }
    };
    for path in ["/ai/capabilities", "/ai/completions/stream"] {
        for bearer in [&credential, &peer_credential] {
            let response = request(path).bearer_auth(bearer).send().await.unwrap();
            if path == "/ai/capabilities" {
                assert_eq!(response.status(), reqwest::StatusCode::OK);
            } else {
                assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
                assert_eq!(
                    response.json::<serde_json::Value>().await.unwrap()["error"]["category"],
                    "unconfigured"
                );
            }
        }
        for header in [
            None,
            Some(format!("Bearer {old_token}")),
            Some(format!("Bearer {}", "55".repeat(32))),
            Some("Bearer bad".into()),
            Some(format!("Basic {credential}")),
            Some(format!("Bearer {}", "AB".repeat(32))),
            Some(format!("Bearer {credential}extra")),
        ] {
            let mut request = request(path);
            if let Some(header) = header {
                request = request.header("authorization", header);
            }
            let response = request.send().await.unwrap();
            assert_eq!(response.status(), reqwest::StatusCode::UNAUTHORIZED);
            assert!(response.bytes().await.unwrap().is_empty());
        }
        let duplicate = request(path)
            .header("authorization", format!("Bearer {credential}"))
            .header("authorization", format!("Bearer {peer_credential}"))
            .send()
            .await
            .unwrap();
        assert_eq!(duplicate.status(), reqwest::StatusCode::UNAUTHORIZED);
    }
    let peer_auth = Authentication {
        device: peer.device(),
        head: membership.head(),
        bearer: peer.bearer(),
        ..seed_auth
    };
    let revoke = peer
        .authority()
        .prepare_revoke(&membership, &[seed_device])
        .unwrap();
    vault
        .db
        .apply_membership_management(&peer_auth, &revoke)
        .await
        .unwrap();
    for path in ["/ai/capabilities", "/ai/completions/stream"] {
        let revoked = request(path).bearer_auth(&credential).send().await.unwrap();
        assert_eq!(revoked.status(), reqwest::StatusCode::UNAUTHORIZED);
        assert!(revoked.bytes().await.unwrap().is_empty());
        let surviving = request(path)
            .bearer_auth(&peer_credential)
            .send()
            .await
            .unwrap();
        assert_ne!(surviving.status(), reqwest::StatusCode::UNAUTHORIZED);
    }
    for secret in [&credential, &peer_credential, &old_token] {
        assert!(!server.output().contains(secret));
    }
}

async fn completion_from_sse(response: reqwest::Response) -> serde_json::Value {
    assert!(
        response.headers()["content-type"]
            .to_str()
            .unwrap()
            .starts_with("text/event-stream")
    );
    let text = response.text().await.unwrap();
    let frames: Vec<_> = text
        .split("\n\n")
        .filter(|frame| frame.starts_with("event: completion\n"))
        .collect();
    assert_eq!(frames.len(), 1, "{text}");
    assert!(!text.contains("event: error"), "{text}");
    serde_json::from_str(frames[0].strip_prefix("event: completion\ndata: ").unwrap()).unwrap()
}
