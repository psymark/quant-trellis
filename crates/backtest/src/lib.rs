//! Deterministic long-only spot backtest. Strategies only see completed candles.
mod arithmetic;
mod backtest;
mod contract;
mod execution;
mod input;
mod ledger;
mod market;
mod performance;
mod period;
mod result;
mod schedule;
mod strategy;

pub use arithmetic::format_eight_places;
pub use backtest::{BacktestError, BacktestInputs, backtest};
pub use contract::*;
pub use input::read_decimal;
pub use market::{
    Candle, CandleFile, CandleSource, SourcePart, detect_binance_timestamp_unit, import_binance,
    join_candles,
};
pub use performance::Performance;
pub use period::{Period, ResolvedPeriod, read_period_bound};
pub use result::{
    Asset, BacktestResult, Event, EventId, EventKind, LedgerEntry, PortfolioResult,
    PortfolioSummary, RejectionReason,
};
pub use schedule::{Deposit, DepositFile};
pub use strategy::{BuiltinIdentity, Drawdown, DrawdownSettings, Scheduled, ScheduledSettings};

use sha2::{Digest, Sha256};

pub fn sha256(bytes: &[u8]) -> String {
    format!("{:x}", Sha256::digest(bytes))
}
