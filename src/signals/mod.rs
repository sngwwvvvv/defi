//! Signal types shared by the advisory jobs and the API.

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
