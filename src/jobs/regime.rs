//! Whole-chain TVL regime shared by the LP and rotation jobs.

use crate::api::Defi;
use crate::signals::rotation::regime_risk_on;

/// Risk-on when whole-chain TVL beats its value 30 days earlier. Any failure or
/// short history is risk-off, never a default of risk-on.
pub(crate) async fn risk_on(defi: &Defi) -> bool {
    match defi.chain_tvl(None).await {
        Ok(series) => series
            .last()
            .is_some_and(|last| regime_risk_on(&series, last.ts)),
        Err(_) => false,
    }
}
