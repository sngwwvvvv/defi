use std::collections::HashMap;

use defi::config::AppConfig;
use defi::signals::Mode;

#[test]
fn app_config_defaults_to_paper_mode() {
    let map = HashMap::from([
        ("DATABASE_URL".to_string(), "postgres://x".to_string()),
        ("DEFI_API_TOKEN".to_string(), "secret".to_string()),
    ]);
    let cfg = AppConfig::from_map(&map).unwrap();
    assert_eq!(cfg.mode, Mode::Paper);
    assert_eq!(cfg.port, 3000);
}

#[test]
fn app_config_requires_database_url_and_token() {
    assert!(AppConfig::from_map(&HashMap::new()).is_err());
    let map = HashMap::from([("DATABASE_URL".to_string(), "postgres://x".to_string())]);
    assert!(AppConfig::from_map(&map).is_err());
}

#[test]
fn app_config_debug_redacts_the_api_token() {
    let map = HashMap::from([
        ("DATABASE_URL".to_string(), "postgres://x".to_string()),
        (
            "DEFI_API_TOKEN".to_string(),
            "super-secret-token".to_string(),
        ),
    ]);
    let cfg = AppConfig::from_map(&map).unwrap();
    let debug = format!("{cfg:?}");
    assert!(!debug.contains("super-secret-token"));
    assert!(debug.contains("***"));
    assert!(debug.contains("postgres://x"));
}

#[test]
fn mode_parses_three_states_case_insensitively() {
    for (raw, expected) in [
        ("off", Mode::Off),
        ("PAPER", Mode::Paper),
        ("live", Mode::Live),
    ] {
        assert_eq!(raw.parse::<Mode>().unwrap(), expected);
    }
    assert!("trading".parse::<Mode>().is_err());
}
