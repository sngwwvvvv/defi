#![cfg(feature = "server")]

use std::process::Command;

use serde_json::{json, Value};
use uuid::Uuid;
use wiremock::matchers::{bearer_token, body_json, method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn admin(server: &MockServer) -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_defi-admin"));
    cmd.env("DEFI_API_URL", server.uri())
        .env("DEFI_API_TOKEN", "secret");
    cmd
}

fn stdout_json(out: &std::process::Output) -> Value {
    serde_json::from_slice(&out.stdout).unwrap_or(Value::Null)
}

#[tokio::test]
async fn fill_args_are_posted_verbatim() {
    let server = MockServer::start().await;
    let signal = Uuid::new_v4();
    Mock::given(method("POST"))
        .and(path("/v1/positions"))
        .and(bearer_token("secret"))
        .and(body_json(json!({
            "signal_id": signal.to_string(),
            "size_usd": 500.0,
            "entry_ratio": 0.8
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "id": Uuid::new_v4().to_string(),
            "signal_id": signal.to_string(),
            "size_usd": 500.0,
            "entry_ratio": 0.8
        })))
        .expect(1)
        .mount(&server)
        .await;

    let out = admin(&server)
        .args(["fill", &signal.to_string(), "500", "0.8"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );

    let printed = stdout_json(&out);
    assert_eq!(printed["signal_id"], signal.to_string());
    assert_eq!(printed["size_usd"], 500.0);
    assert_eq!(printed["entry_ratio"], 0.8);
    assert!(!String::from_utf8_lossy(&out.stdout).contains("secret"));
}

#[tokio::test]
async fn fill_without_ratio_omits_the_field() {
    let server = MockServer::start().await;
    let signal = Uuid::new_v4();
    // An exact body match also proves that `entry_ratio` is absent.
    Mock::given(method("POST"))
        .and(path("/v1/positions"))
        .and(body_json(json!({
            "signal_id": signal.to_string(),
            "size_usd": 250.5
        })))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({ "id": "p" })))
        .expect(1)
        .mount(&server)
        .await;

    let out = admin(&server)
        .args(["fill", &signal.to_string(), "250.5"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[tokio::test]
async fn non_numeric_size_is_a_usage_error() {
    let server = MockServer::start().await;
    let out = admin(&server)
        .args(["fill", &Uuid::new_v4().to_string(), "abc"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("usage"));
    assert!(server.received_requests().await.unwrap().is_empty());
}

#[tokio::test]
async fn close_posts_exit_value() {
    let server = MockServer::start().await;
    let position = Uuid::new_v4();
    Mock::given(method("POST"))
        .and(path(format!("/v1/positions/{position}/close")))
        .and(body_json(json!({ "exit_value_usd": 480.0 })))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "id": position.to_string(),
            "status": "closed",
            "pnl_usd": -20.0
        })))
        .expect(1)
        .mount(&server)
        .await;

    let out = admin(&server)
        .args(["close", &position.to_string(), "480"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = stdout_json(&out);
    assert_eq!(printed["status"], "closed");
    assert_eq!(printed["pnl_usd"], -20.0);
}

#[tokio::test]
async fn nav_posts_total_and_cash() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/v1/nav"))
        .and(body_json(
            json!({ "total_usd": 10_000.0, "cash_usd": 4_000.0 }),
        ))
        .respond_with(ResponseTemplate::new(201).set_body_json(json!({
            "total_usd": 10_000.0,
            "cash_usd": 4_000.0
        })))
        .expect(1)
        .mount(&server)
        .await;

    let out = admin(&server)
        .args(["nav", "10000", "4000"])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let printed = stdout_json(&out);
    assert_eq!(printed["total_usd"], 10_000.0);
    assert_eq!(printed["cash_usd"], 4_000.0);
}

#[tokio::test]
async fn skip_and_undo_post_to_their_routes() {
    let server = MockServer::start().await;
    let signal = Uuid::new_v4();
    let position = Uuid::new_v4();
    Mock::given(method("POST"))
        .and(path(format!("/v1/signals/{signal}/skip")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "ignored" })))
        .expect(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path(format!("/v1/positions/{position}/void")))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({ "status": "voided" })))
        .expect(1)
        .mount(&server)
        .await;

    let skip = admin(&server)
        .args(["skip", &signal.to_string()])
        .output()
        .unwrap();
    assert!(
        skip.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&skip.stderr)
    );
    assert_eq!(stdout_json(&skip)["status"], "ignored");

    let undo = admin(&server)
        .args(["undo", &position.to_string()])
        .output()
        .unwrap();
    assert!(
        undo.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&undo.stderr)
    );
    assert_eq!(stdout_json(&undo)["status"], "voided");
}

#[tokio::test]
async fn missing_environment_is_a_config_error() {
    let out = Command::new(env!("CARGO_BIN_EXE_defi-admin"))
        .env_remove("DEFI_API_URL")
        .env_remove("DEFI_API_TOKEN")
        .args(["nav", "1000", "500"])
        .output()
        .unwrap();

    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("DEFI_API_URL"));
}

#[tokio::test]
async fn api_errors_include_the_response_body() {
    let server = MockServer::start().await;
    let signal = Uuid::new_v4();
    Mock::given(method("POST"))
        .and(path("/v1/positions"))
        .respond_with(
            ResponseTemplate::new(409)
                .set_body_json(json!({ "error": "conflict: signal is PAPER" })),
        )
        .expect(1)
        .mount(&server)
        .await;

    let out = admin(&server)
        .args(["fill", &signal.to_string(), "500", "0.8"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("signal is PAPER"));
}
