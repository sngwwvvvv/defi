use std::time::Duration;

use defi::error::Error;
use defi::http::{HttpClient, HttpConfig};
use defi::providers::bsc_rpc::{self, RpcCall};
use defi::ratelimit::{Limits, Provider, RateLimiter};
use defi::types::Address;
use serde_json::json;
use wiremock::matchers::{method, path};
use wiremock::{Mock, MockServer, ResponseTemplate};

fn client() -> HttpClient {
    HttpClient::new(
        HttpConfig {
            connect_timeout: Duration::from_secs(2),
            total_timeout: Duration::from_secs(3),
            max_retries: 0,
            user_agent: "defi-test".to_string(),
            backoff_base: Duration::from_millis(10),
            max_total_wait: Duration::from_secs(5),
        },
        RateLimiter::new(Limits::custom(
            Provider::BscRpc,
            10_000,
            Duration::from_secs(1),
        )),
        None,
    )
    .unwrap()
}

fn addr(value: &str) -> Address {
    Address::parse(value).unwrap()
}

const A: &str = "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82";
const B: &str = "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c";

#[test]
fn get_pair_calldata_is_selector_plus_two_padded_addresses() {
    let data = bsc_rpc::get_pair_calldata(&addr(A), &addr(B));
    let hex = bsc_rpc::hex_encode(&data);
    let expected = format!(
        "0xe6a43905{}{}{}{}",
        "0".repeat(24),
        &A[2..],
        "0".repeat(24),
        &B[2..]
    );
    assert_eq!(hex, expected);
}

#[test]
fn decode_address_reads_the_last_20_bytes() {
    let word = format!("0x{}{}", "0".repeat(24), &A[2..]);
    assert_eq!(bsc_rpc::decode_address(&word).unwrap(), addr(A));
}

#[test]
fn decode_reserves_reads_the_first_two_words() {
    let first = format!("{:064x}", 1000u128);
    let second = format!("{:064x}", 2000u128);
    let third = format!("{:064x}", 123456u128);
    let hex = format!("0x{first}{second}{third}");
    assert_eq!(bsc_rpc::decode_reserves(&hex).unwrap(), (1000, 2000));
}

#[tokio::test]
async fn zero_pair_result_means_no_v2_pair() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": format!("0x{}", "0".repeat(64))
        })))
        .mount(&server)
        .await;

    let factory = addr(bsc_rpc::PANCAKE_V2_FACTORY);
    let pair = bsc_rpc::get_pair(&client(), &[server.uri()], &factory, &addr(A), &addr(B))
        .await
        .unwrap();
    assert!(pair.is_zero());
}

#[tokio::test]
async fn batch_rejection_falls_back_to_single_calls() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32000, "message": "method eth_call in batch triggered rate limit" }
        })))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": format!("0x{}", "1".repeat(64))
        })))
        .mount(&server)
        .await;

    let calls = vec![
        RpcCall {
            to: addr(A),
            data: bsc_rpc::get_reserves_calldata(),
        },
        RpcCall {
            to: addr(B),
            data: bsc_rpc::get_reserves_calldata(),
        },
    ];
    let results = bsc_rpc::rpc_batch(&client(), &[server.uri()], &calls)
        .await
        .unwrap();

    assert_eq!(results.len(), 2);
    assert_eq!(
        server.received_requests().await.unwrap().len(),
        3,
        "one rejected batch plus two single calls"
    );
}

#[tokio::test]
async fn rpc_error_becomes_api_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "error": { "code": -32005, "message": "limit exceeded" }
        })))
        .mount(&server)
        .await;

    let err = bsc_rpc::get_reserves(&client(), &[server.uri()], &addr(A))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Api { .. }));
    assert!(err.to_string().contains("limit exceeded"));
}

#[tokio::test]
async fn batch_results_are_matched_by_id_not_position() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"jsonrpc": "2.0", "id": 2, "result": format!("0x{}", "02".repeat(32))},
            {"jsonrpc": "2.0", "id": 1, "result": format!("0x{}", "01".repeat(32))}
        ])))
        .mount(&server)
        .await;

    let calls = vec![
        RpcCall {
            to: addr(A),
            data: bsc_rpc::get_reserves_calldata(),
        },
        RpcCall {
            to: addr(B),
            data: bsc_rpc::get_reserves_calldata(),
        },
    ];
    let results = bsc_rpc::rpc_batch(&client(), &[server.uri()], &calls)
        .await
        .unwrap();

    assert_eq!(results[0], vec![1u8; 32]);
    assert_eq!(results[1], vec![2u8; 32]);
}

#[tokio::test]
async fn batch_rejection_fails_over_to_the_next_rpc() {
    let first = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": null,
            "error": { "code": -32000, "message": "batch disabled" }
        })))
        .mount(&first)
        .await;
    let second = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!([
            {"jsonrpc": "2.0", "id": 1, "result": format!("0x{}", "01".repeat(32))},
            {"jsonrpc": "2.0", "id": 2, "result": format!("0x{}", "02".repeat(32))}
        ])))
        .mount(&second)
        .await;

    let calls = vec![
        RpcCall {
            to: addr(A),
            data: bsc_rpc::get_reserves_calldata(),
        },
        RpcCall {
            to: addr(B),
            data: bsc_rpc::get_reserves_calldata(),
        },
    ];
    let results = bsc_rpc::rpc_batch(&client(), &[first.uri(), second.uri()], &calls)
        .await
        .unwrap();

    assert_eq!(results.len(), 2);
}

#[test]
fn decode_decimals_reads_uint8() {
    let word = format!("0x{:064x}", 18u64);
    assert_eq!(bsc_rpc::decode_decimals(&word).unwrap(), 18);
    let six = format!("0x{:064x}", 6u64);
    assert_eq!(bsc_rpc::decode_decimals(&six).unwrap(), 6);
}

#[test]
fn decode_decimals_rejects_values_above_255() {
    let word = format!("0x{:064x}", 256u64);
    assert!(matches!(
        bsc_rpc::decode_decimals(&word),
        Err(Error::Data { .. })
    ));
}

#[tokio::test]
async fn non_hex_rpc_result_is_a_data_error() {
    let server = MockServer::start().await;
    Mock::given(method("POST"))
        .and(path("/"))
        .respond_with(ResponseTemplate::new(200).set_body_json(json!({
            "jsonrpc": "2.0",
            "id": 1,
            "result": "0xzz"
        })))
        .mount(&server)
        .await;

    let err = bsc_rpc::get_reserves(&client(), &[server.uri()], &addr(A))
        .await
        .unwrap_err();
    assert!(matches!(err, Error::Data { .. }), "got {err:?}");
}
