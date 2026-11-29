//! BSC JSON-RPC helpers for exact PancakeSwap V2 pair reads.

use serde_json::{json, Value};

use crate::error::Error;
use crate::http::HttpClient;
use crate::ratelimit::Provider;
use crate::types::Address;

pub const DEFAULT_RPCS: &[&str] = &["https://bsc-rpc.publicnode.com"];
pub const PANCAKE_V2_FACTORY: &str = "0xcA143Ce32Fe78f1f7019d7d551a6402fC5350c73";
pub const SELECTOR_GET_PAIR: [u8; 4] = [0xe6, 0xa4, 0x39, 0x05];
pub const SELECTOR_GET_RESERVES: [u8; 4] = [0x09, 0x02, 0xf1, 0xac];
pub const SELECTOR_DECIMALS: [u8; 4] = [0x31, 0x3c, 0xe5, 0x67];
const PROVIDER: &str = "bsc_rpc";

#[derive(Debug, Clone)]
pub struct RpcCall {
    pub to: Address,
    pub data: Vec<u8>,
}

pub fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(2 + bytes.len() * 2);
    out.push_str("0x");
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

pub fn hex_decode(hex: &str) -> Result<Vec<u8>, Error> {
    let raw = hex
        .strip_prefix("0x")
        .or_else(|| hex.strip_prefix("0X"))
        .unwrap_or(hex);
    if !raw.len().is_multiple_of(2) || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(Error::Data {
            provider: PROVIDER,
            message: format!("invalid hex {hex:?}"),
        });
    }
    let mut out = Vec::with_capacity(raw.len() / 2);
    for chunk in raw.as_bytes().chunks(2) {
        let pair = std::str::from_utf8(chunk).map_err(|_| Error::Data {
            provider: PROVIDER,
            message: format!("invalid hex {hex:?}"),
        })?;
        out.push(u8::from_str_radix(pair, 16).map_err(|_| Error::Data {
            provider: PROVIDER,
            message: format!("invalid hex {hex:?}"),
        })?);
    }
    Ok(out)
}

fn padded(address: &Address) -> [u8; 32] {
    let mut word = [0u8; 32];
    word[12..].copy_from_slice(address.as_bytes());
    word
}

pub fn get_pair_calldata(base: &Address, quote: &Address) -> Vec<u8> {
    let mut data = SELECTOR_GET_PAIR.to_vec();
    data.extend_from_slice(&padded(base));
    data.extend_from_slice(&padded(quote));
    data
}

pub fn get_reserves_calldata() -> Vec<u8> {
    SELECTOR_GET_RESERVES.to_vec()
}

pub fn get_decimals_calldata() -> Vec<u8> {
    SELECTOR_DECIMALS.to_vec()
}

pub fn decode_address(word: &str) -> Result<Address, Error> {
    let bytes = hex_decode(word)?;
    if bytes.len() < 20 {
        return Err(Error::Data {
            provider: PROVIDER,
            message: format!("address word too short ({} bytes)", bytes.len()),
        });
    }
    let mut out = [0u8; 20];
    out.copy_from_slice(&bytes[bytes.len() - 20..]);
    Ok(Address::from_bytes(out))
}

pub fn decode_reserves(word: &str) -> Result<(u128, u128), Error> {
    let bytes = hex_decode(word)?;
    if bytes.len() < 64 {
        return Err(Error::Data {
            provider: PROVIDER,
            message: format!("reserves word too short ({} bytes)", bytes.len()),
        });
    }
    let mut first = [0u8; 16];
    first.copy_from_slice(&bytes[16..32]);
    let mut second = [0u8; 16];
    second.copy_from_slice(&bytes[48..64]);
    Ok((u128::from_be_bytes(first), u128::from_be_bytes(second)))
}

pub fn decode_decimals(word: &str) -> Result<u8, Error> {
    let bytes = hex_decode(word)?;
    if bytes.len() < 32 {
        return Err(Error::Data {
            provider: PROVIDER,
            message: format!("decimals word too short ({} bytes)", bytes.len()),
        });
    }
    let word = &bytes[bytes.len() - 32..];
    if word[..31].iter().any(|byte| *byte != 0) {
        return Err(Error::Data {
            provider: PROVIDER,
            message: "decimals value does not fit in u8".to_string(),
        });
    }
    Ok(word[31])
}

fn rpc_error(provider_message: &str) -> Error {
    Error::Api {
        provider: PROVIDER,
        message: provider_message.to_string(),
    }
}

async fn call_once(
    client: &HttpClient,
    rpc: &str,
    to: &Address,
    data: &[u8],
) -> Result<String, Error> {
    let body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "eth_call",
        "params": [{"to": to.to_string(), "data": hex_encode(data)}, "latest"]
    });
    let response: Value = client
        .post_json_raw(
            Provider::BscRpc,
            rpc,
            &serde_json::to_vec(&body)
                .map_err(|e| Error::Config(format!("{PROVIDER}: request body: {e}")))?,
        )
        .await?;
    if let Some(error) = response.get("error") {
        let message = error
            .get("message")
            .and_then(|m| m.as_str())
            .unwrap_or("rpc error");
        return Err(rpc_error(message));
    }
    response
        .get("result")
        .and_then(|r| r.as_str())
        .map(|r| r.to_string())
        .ok_or_else(|| rpc_error("missing result"))
}

async fn rpc_call(
    client: &HttpClient,
    rpcs: &[String],
    to: &Address,
    data: &[u8],
) -> Result<String, Error> {
    let mut last = None;
    for rpc in rpcs {
        match call_once(client, rpc, to, data).await {
            Ok(result) => return Ok(result),
            Err(err) => last = Some(err),
        }
    }
    Err(last.unwrap_or_else(|| Error::Config(format!("{PROVIDER}: no RPC endpoints"))))
}

pub async fn rpc_batch(
    client: &HttpClient,
    rpcs: &[String],
    calls: &[RpcCall],
) -> Result<Vec<Vec<u8>>, Error> {
    if calls.is_empty() {
        return Ok(Vec::new());
    }
    let payload: Vec<Value> = calls
        .iter()
        .enumerate()
        .map(|(index, call)| {
            json!({
                "jsonrpc": "2.0",
                "id": index + 1,
                "method": "eth_call",
                "params": [{"to": call.to.to_string(), "data": hex_encode(&call.data)}, "latest"]
            })
        })
        .collect();
    let body = serde_json::to_vec(&payload)
        .map_err(|e| Error::Config(format!("{PROVIDER}: request body: {e}")))?;

    let mut last = None;
    let mut batch_rejected = false;
    for rpc in rpcs {
        let batch_result = match client.post_bytes(Provider::BscRpc, rpc, &body).await {
            Ok(bytes) => serde_json::from_slice::<Value>(&bytes).map_err(|source| Error::Decode {
                provider: PROVIDER,
                source,
                snippet: String::from_utf8_lossy(&bytes[..bytes.len().min(200)]).to_string(),
            }),
            Err(err) => Err(err),
        };
        match batch_result {
            Ok(Value::Array(items)) => return ordered_results(items, calls.len()),
            Ok(_) => {
                // Batch rejected (e.g. -32000 "batch triggered rate limit");
                // try the next endpoint before falling back to single calls.
                batch_rejected = true;
                last = Some(rpc_error("batch rejected"));
                continue;
            }
            Err(err) => last = Some(err),
        }
    }
    if batch_rejected {
        let mut out = Vec::with_capacity(calls.len());
        for call in calls {
            let hex = rpc_call(client, rpcs, &call.to, &call.data).await?;
            out.push(hex_decode(&hex)?);
        }
        return Ok(out);
    }
    Err(last.unwrap_or_else(|| Error::Config(format!("{PROVIDER}: no RPC endpoints"))))
}

fn ordered_results(items: Vec<Value>, expected: usize) -> Result<Vec<Vec<u8>>, Error> {
    let mut slots: Vec<Option<Vec<u8>>> = vec![None; expected];
    for item in items {
        if let Some(error) = item.get("error") {
            let message = error
                .get("message")
                .and_then(|m| m.as_str())
                .unwrap_or("rpc error");
            return Err(rpc_error(message));
        }
        let id = item
            .get("id")
            .and_then(Value::as_u64)
            .ok_or_else(|| rpc_error("batch item missing id"))?;
        let index = id
            .checked_sub(1)
            .and_then(|index| usize::try_from(index).ok())
            .filter(|index| *index < expected)
            .ok_or_else(|| rpc_error("batch item id out of range"))?;
        let hex = item
            .get("result")
            .and_then(|result| result.as_str())
            .ok_or_else(|| rpc_error("missing result"))?;
        slots[index] = Some(hex_decode(hex)?);
    }
    slots
        .into_iter()
        .enumerate()
        .map(|(index, slot)| {
            slot.ok_or_else(|| rpc_error(&format!("batch missing id {}", index + 1)))
        })
        .collect()
}

pub async fn get_pair(
    client: &HttpClient,
    rpcs: &[String],
    factory: &Address,
    base: &Address,
    quote: &Address,
) -> Result<Address, Error> {
    let result = rpc_call(client, rpcs, factory, &get_pair_calldata(base, quote)).await?;
    decode_address(&result)
}

pub async fn get_reserves(
    client: &HttpClient,
    rpcs: &[String],
    pair: &Address,
) -> Result<(u128, u128), Error> {
    let result = rpc_call(client, rpcs, pair, &get_reserves_calldata()).await?;
    decode_reserves(&result)
}

pub async fn get_decimals(
    client: &HttpClient,
    rpcs: &[String],
    token: &Address,
) -> Result<u8, Error> {
    let result = rpc_call(client, rpcs, token, &get_decimals_calldata()).await?;
    decode_decimals(&result)
}
