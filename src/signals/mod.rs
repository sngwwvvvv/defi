//! Signal types shared by the advisory jobs and the API.

pub mod lp;
pub mod rotation;

#[cfg(feature = "server")]
use chrono::{DateTime, Utc};
#[cfg(feature = "server")]
use serde_json::Value;

use crate::error::Error;

/// Execution mode. `OFF` suppresses ENTER signals only; EXIT and alerts stay on.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Mode {
    Off,
    Paper,
    Live,
}

impl Mode {
    pub fn as_str(&self) -> &'static str {
        match self {
            Mode::Off => "OFF",
            Mode::Paper => "PAPER",
            Mode::Live => "LIVE",
        }
    }
}

impl std::str::FromStr for Mode {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_uppercase().as_str() {
            "OFF" => Ok(Mode::Off),
            "PAPER" => Ok(Mode::Paper),
            "LIVE" => Ok(Mode::Live),
            other => Err(Error::Config(format!(
                "DEFI_MODE must be OFF, PAPER, or LIVE, got {other:?}"
            ))),
        }
    }
}

/// Advisory strategy that produced a signal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Strategy {
    Rotation,
    Lp,
}

impl Strategy {
    pub fn as_str(&self) -> &'static str {
        match self {
            Strategy::Rotation => "rotation",
            Strategy::Lp => "lp",
        }
    }
}

impl std::str::FromStr for Strategy {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "rotation" => Ok(Strategy::Rotation),
            "lp" => Ok(Strategy::Lp),
            other => Err(Error::Config(format!(
                "strategy must be rotation or lp, got {other:?}"
            ))),
        }
    }
}

/// Recommended action for a signal's subject.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum Action {
    Enter,
    Hold,
    Exit,
    RiskOff,
    NoData,
    Review,
}

impl Action {
    pub fn as_str(&self) -> &'static str {
        match self {
            Action::Enter => "ENTER",
            Action::Hold => "HOLD",
            Action::Exit => "EXIT",
            Action::RiskOff => "RISK_OFF",
            Action::NoData => "NO_DATA",
            Action::Review => "REVIEW",
        }
    }
}

impl std::str::FromStr for Action {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_uppercase().as_str() {
            "ENTER" => Ok(Action::Enter),
            "HOLD" => Ok(Action::Hold),
            "EXIT" => Ok(Action::Exit),
            "RISK_OFF" => Ok(Action::RiskOff),
            "NO_DATA" => Ok(Action::NoData),
            "REVIEW" => Ok(Action::Review),
            other => Err(Error::Config(format!(
                "action must be ENTER, HOLD, EXIT, RISK_OFF, NO_DATA, or REVIEW, got {other:?}"
            ))),
        }
    }
}

/// Lifecycle of a signal; new signals start as `proposed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SignalStatus {
    Proposed,
    Acknowledged,
    Filled,
    Closed,
    Ignored,
    Expired,
}

impl SignalStatus {
    pub fn as_str(&self) -> &'static str {
        match self {
            SignalStatus::Proposed => "proposed",
            SignalStatus::Acknowledged => "acknowledged",
            SignalStatus::Filled => "filled",
            SignalStatus::Closed => "closed",
            SignalStatus::Ignored => "ignored",
            SignalStatus::Expired => "expired",
        }
    }
}

impl std::str::FromStr for SignalStatus {
    type Err = Error;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        match value.to_ascii_lowercase().as_str() {
            "proposed" => Ok(SignalStatus::Proposed),
            "acknowledged" => Ok(SignalStatus::Acknowledged),
            "filled" => Ok(SignalStatus::Filled),
            "closed" => Ok(SignalStatus::Closed),
            "ignored" => Ok(SignalStatus::Ignored),
            "expired" => Ok(SignalStatus::Expired),
            other => Err(Error::Config(format!(
                "status must be proposed, acknowledged, filled, closed, ignored, or expired, got {other:?}"
            ))),
        }
    }
}

/// Fields needed to record a signal; the store fills in id, created_at and status.
#[cfg(feature = "server")]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct NewSignal {
    pub strategy: Strategy,
    pub subject_type: String,
    pub subject_id: String,
    pub action: Action,
    pub score: Option<f64>,
    pub facts: Value,
    pub invalidation: Value,
    pub thresholds_version: String,
    pub code_version: String,
    pub mode: Mode,
    pub expires_at: Option<DateTime<Utc>>,
    pub dedupe_key: String,
}

/// A stored signal.
#[cfg(feature = "server")]
#[derive(Debug, Clone, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Signal {
    pub id: uuid::Uuid,
    pub strategy: Strategy,
    pub subject_type: String,
    pub subject_id: String,
    pub action: Action,
    pub score: Option<f64>,
    pub facts: Value,
    pub invalidation: Value,
    pub thresholds_version: String,
    pub code_version: String,
    pub mode: Mode,
    pub created_at: DateTime<Utc>,
    pub expires_at: Option<DateTime<Utc>>,
    pub status: SignalStatus,
    pub delivered_at: Option<DateTime<Utc>>,
    pub delivery: Option<String>,
    pub dedupe_key: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn enums_round_trip_through_db_strings() {
        for strategy in [Strategy::Rotation, Strategy::Lp] {
            assert_eq!(strategy.as_str().parse::<Strategy>().unwrap(), strategy);
        }
        for action in [
            Action::Enter,
            Action::Hold,
            Action::Exit,
            Action::RiskOff,
            Action::NoData,
            Action::Review,
        ] {
            assert_eq!(action.as_str().parse::<Action>().unwrap(), action);
        }
        for status in [
            SignalStatus::Proposed,
            SignalStatus::Acknowledged,
            SignalStatus::Filled,
            SignalStatus::Closed,
            SignalStatus::Ignored,
            SignalStatus::Expired,
        ] {
            assert_eq!(status.as_str().parse::<SignalStatus>().unwrap(), status);
        }
    }

    #[test]
    fn enums_use_api_names_in_json() {
        assert_eq!(serde_json::to_string(&Strategy::Lp).unwrap(), "\"lp\"");
        assert_eq!(
            serde_json::to_string(&Action::RiskOff).unwrap(),
            "\"RISK_OFF\""
        );
        assert_eq!(
            serde_json::to_string(&SignalStatus::Acknowledged).unwrap(),
            "\"acknowledged\""
        );
    }
}
