#![cfg(feature = "cli")]

use std::process::Command;

fn defi() -> Command {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_defi"));
    cmd.env_remove("ALCHEMY_API_KEY")
        .env_remove("DEXPAPRIKA_API_KEY")
        .env("DEFI_CACHE_DIR", std::env::temp_dir().join("defi-cli-test"));
    cmd
}

#[test]
fn iloss_prints_percent() {
    let out = defi().args(["iloss", "--ratio", "0.8"]).output().unwrap();
    assert!(out.status.success());
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "-0.62%");
}

#[test]
fn compare_json_is_machine_readable() {
    let out = defi()
        .args([
            "compare",
            "--days",
            "20",
            "--var-a",
            "0",
            "--var-b",
            "150",
            "--rw-a",
            "0.01",
            "--rw-b",
            "0.05",
            "--rw-ab",
            "0.2",
            "--fees-ab",
            "0.01",
            "--format",
            "json",
        ])
        .output()
        .unwrap();

    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(value["buy_hold"], 75.0);
    assert!((value["stake"].as_f64().unwrap() - 75.6).abs() < 1e-9);
    assert!((value["farm"].as_f64().unwrap() - 71.96309271789386).abs() < 1e-9);
    assert_eq!(value["best"], "Stake");
}

#[test]
fn unknown_flag_exits_2() {
    let out = defi().args(["iloss", "--nope"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn missing_alchemy_key_exits_3() {
    let out = defi()
        .args(["history", "bitcoin", "--days", "400"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3));
    assert!(String::from_utf8_lossy(&out.stderr).contains("ALCHEMY_API_KEY"));
}

#[test]
fn zero_days_is_rejected_before_any_request() {
    let out = defi()
        .args(["history", "bitcoin", "--days", "0"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("configuration"));
}

#[test]
#[ignore = "needs the live PancakeSwap token list"]
fn ambiguous_symbol_exits_1_and_lists_candidates() {
    let out = defi().args(["dex-token", "dexe"]).output().unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr)
        .to_ascii_lowercase()
        .contains("ambiguous"));
}

#[test]
fn negative_values_are_accepted() {
    let out = defi()
        .args([
            "compare", "--days", "20", "--var-b", "-50", "--format", "json",
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let value: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    assert!((value["buy_hold"].as_f64().unwrap() + 25.0).abs() < 1e-9);
}

#[test]
fn iloss_surface_negative_pct_is_not_a_usage_error() {
    let out = defi()
        .args([
            "iloss-surface",
            "--base",
            "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82",
            "--quote",
            "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
            "--quote-pct",
            "-25",
        ])
        .output()
        .unwrap();
    assert_ne!(
        out.status.code(),
        Some(2),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(!String::from_utf8_lossy(&out.stderr).contains("unexpected argument"));
}

#[test]
fn history_vs_eur_beyond_365_exits_1() {
    let out = defi()
        .args(["history", "bitcoin", "--days", "400", "--vs", "eur"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("does not support eur"));
}

#[test]
fn csv_for_compare_is_a_usage_error() {
    let out = defi()
        .args(["compare", "--days", "20", "--format", "csv"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn csv_for_iloss_is_a_usage_error() {
    let out = defi()
        .args(["iloss", "--ratio", "0.8", "--format", "csv"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn huge_steps_is_rejected_before_any_request() {
    let out = defi()
        .args([
            "iloss-surface",
            "--base",
            "0x0e09fabb73bd3ade0a17ecc321fd13a19e81ce82",
            "--quote",
            "0xbb4cdb9cbd36b01bd1cbaebf2de08d9173bc095c",
            "--steps",
            "100000",
        ])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&out.stderr).contains("steps"));
}

#[test]
#[ignore = "network"]
fn verbose_history_logs_provider() {
    let out = defi()
        .args(["history", "bitcoin", "--days", "30", "--verbose"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("coingecko"));
}

#[test]
fn non_finite_ratio_is_a_usage_error() {
    let out = defi().args(["iloss", "--ratio", "NaN"]).output().unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("finite"),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn non_finite_compare_input_is_a_usage_error() {
    let out = defi()
        .args(["compare", "--days", "20", "--var-a", "inf"])
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn cache_dir_flag_overrides_the_environment() {
    let base = tempfile::tempdir().unwrap();
    let cache = base.path().join("nested").join("cache");
    let out = defi()
        .arg("--cache-dir")
        .arg(&cache)
        .args(["history", "bitcoin", "--days", "0"])
        .output()
        .unwrap();
    assert!(!out.status.success());
    assert!(cache.is_dir(), "CLI --cache-dir should be created");
}
