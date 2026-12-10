//! Deterministic offline replay for two independent BTC/USDT portfolios.
//!
//! At a shared event time, credit contributions first, then process the
//! completed candle and its decisions, then open the next candle and attempt
//! fills. Within a phase, process the scheduled portfolio before the drawdown
//! portfolio, and process purchases in contribution credit order.
//!
//! Strategies observe every completed close. They calculate a decision only
//! when a planned purchase is eligible at that close.
//!
//! A buy uses the next candle's open. Size it by dividing the planned purchase
//! budget by that open price and rounding down to eight BTC places. Credit
//! validated contributions at their exact amounts. Round purchase cost, fee,
//! and the final BTC valuation half up to eight USDT places. Charge the fee
//! on the rounded purchase cost (1% by default) and require enough cash for
//! both before making a fill. The unspent budget stays in cash.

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
