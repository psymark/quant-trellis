//! Deterministic long-only spot replay. Strategies only see completed candles.
mod arithmetic;
mod contract;
mod execution;
mod input;
mod ledger;
mod market;
mod replay;
mod result;
mod schedule;
mod strategy;

pub use arithmetic::format_eight_places;
pub use contract::*;
pub use input::read_decimal;
pub use market::{Candle, CandleFile, CandleSource, import_binance};
pub use replay::{ReplayError, ReplayInputs, replay};
pub use result::{
    Asset, Event, EventId, EventKind, PortfolioResult, PortfolioSummary, Posting, RejectionReason,
    ReplayResult,
};
pub use schedule::{Deposit, DepositFile};
pub use strategy::{BUILTIN_STRATEGIES, BuiltinIdentity};

use sha2::{Digest, Sha256};

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
