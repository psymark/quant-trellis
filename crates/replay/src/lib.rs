//! Deterministic offline replay for two independent BTC/USDT portfolios.
//!
//! [`replay`] validates the candles, the contribution schedule, and the
//! settings, then returns one ordered trace of events and a summary for
//! each portfolio. The "Replay rules" section of `docs/replay.md` in the
//! repository is the one authoritative statement of event order, sizing,
//! rounding, cash checks, and valuation. The module comments only point
//! to it.

mod arithmetic;
mod execution;
mod input;
mod ledger;
mod market;
mod replay;
mod result;
mod schedule;
mod strategy;

pub use arithmetic::format_eight_places;
pub use market::{Candle, CandleFile};
pub use replay::{ReplayError, ReplaySettings, replay};
pub use result::{
    Asset, DecisionAction, DecisionReason, DrawdownObservation, Event, EventId, EventKind,
    PlannedPurchaseSummary, PortfolioResult, PortfolioSummary, Posting, PostingCause,
    PurchaseLinks, PurchaseOutcome, RejectionReason, ReplayResult, ReplayRules, ResultSettings,
    StrategyId, StrategyObservation, format_timestamp,
};
pub use schedule::{Contribution, ContributionFile};
