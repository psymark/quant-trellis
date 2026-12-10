//! The public replay trace. Event links use the same IDs as the events array.

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::{Serialize, Serializer, ser};

use crate::arithmetic::{POSTING_PLACES, format_eight_places};

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ReplayResult {
    pub schema: &'static str,
    pub candle_label: String,
    pub contribution_label: String,
    pub source: String,
    pub instrument: String,
    pub settings: ResultSettings,
    pub portfolios: [PortfolioResult; 2],
    pub events: Vec<Event>,
}

/// The settings the replay ran with.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ResultSettings {
    #[serde(serialize_with = "write_decimal")]
    pub fee_rate: Decimal,
    #[serde(serialize_with = "write_decimal")]
    pub drawdown_threshold: Decimal,
    pub rules: ReplayRules,
}

/// The fixed rules of this replay, described for readers. They do not
/// change between runs.
#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct ReplayRules {
    pub fee_currency: Asset,
    pub btc_decimal_places: u32,
    pub btc_rounding: &'static str,
    pub usdt_decimal_places: u32,
    pub usdt_rounding: &'static str,
    pub fill_timing: &'static str,
    pub sizing: &'static str,
    pub fee_basis: &'static str,
    pub drawdown_peak: &'static str,
    pub valuation_price: &'static str,
}

impl ReplayRules {
    pub(crate) const CURRENT: Self = Self {
        fee_currency: Asset::Usdt,
        btc_decimal_places: POSTING_PLACES,
        btc_rounding: "down",
        usdt_decimal_places: POSTING_PLACES,
        usdt_rounding: "half up",
        fill_timing: "next candle open",
        sizing: "floor(purchase_budget / open) to 8 BTC places",
        fee_basis: "fee_rate x rounded purchase_cost",
        drawdown_peak: "highest close since replay start, including the current close",
        valuation_price: "final candle close",
    };
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum StrategyId {
    Scheduled,
    Drawdown,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct EventId(pub usize);

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Event {
    /// The event's one-based position in `events`.
    pub id: EventId,
    #[serde(serialize_with = "write_timestamp")]
    pub time: Timestamp,
    pub portfolio: Option<StrategyId>,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    ContributionCredited {
        contribution_id: String,
        #[serde(serialize_with = "write_posting")]
        amount: Decimal,
        #[serde(serialize_with = "write_posting")]
        purchase_budget: Decimal,
        posting_id: EventId,
    },
    CandleClosed {
        candle: String,
        #[serde(serialize_with = "write_decimal")]
        close: Decimal,
    },
    Decision {
        #[serde(flatten)]
        purchase: PurchaseLinks,
        candle_closed_id: EventId,
        action: DecisionAction,
        reason: DecisionReason,
        #[serde(serialize_with = "write_decimal")]
        observed_close: Decimal,
        observation: StrategyObservation,
    },
    CandleOpened {
        candle: String,
        #[serde(serialize_with = "write_decimal")]
        open: Decimal,
    },
    Fill {
        #[serde(flatten)]
        purchase: PurchaseLinks,
        decision_id: EventId,
        candle_opened_id: EventId,
        #[serde(serialize_with = "write_decimal")]
        price: Decimal,
        #[serde(serialize_with = "write_posting")]
        quantity: Decimal,
        #[serde(serialize_with = "write_posting")]
        purchase_cost: Decimal,
        fee_id: EventId,
        /// Debits the purchase cost. The fee's own posting is on the fee.
        cost_posting_id: EventId,
        /// Credits the BTC quantity.
        btc_posting_id: EventId,
    },
    Fee {
        fill_id: EventId,
        posting_id: EventId,
        #[serde(serialize_with = "write_posting")]
        amount: Decimal,
        currency: Asset,
    },
    Posting {
        #[serde(flatten)]
        posting: Posting,
    },
    PurchaseRejected {
        #[serde(flatten)]
        purchase: PurchaseLinks,
        decision_id: EventId,
        candle_opened_id: EventId,
        reason: RejectionReason,
        #[serde(serialize_with = "write_posting")]
        quantity: Decimal,
        #[serde(serialize_with = "write_posting")]
        purchase_cost: Decimal,
        #[serde(serialize_with = "write_posting")]
        fee: Decimal,
        #[serde(serialize_with = "write_posting")]
        required: Decimal,
        #[serde(serialize_with = "write_posting")]
        available: Decimal,
    },
    /// A buy requested at the final close, which has no next open.
    PurchaseUnfilled {
        #[serde(flatten)]
        purchase: PurchaseLinks,
        decision_id: EventId,
    },
}

/// Identifies a planned purchase within its portfolio. Each contribution
/// creates exactly one planned purchase per portfolio.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct PurchaseLinks {
    pub contribution_id: String,
    pub contribution_event_id: EventId,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionAction {
    Buy,
    Wait,
}

/// Why a strategy decided as it did, as a stable code.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum DecisionReason {
    /// Scheduled: this is the first close at or after the contribution.
    FirstEligibleClose,
    /// Drawdown: the close is above the trigger price.
    AboveTrigger,
    /// Drawdown: the close is at or below the trigger price.
    AtOrBelowTrigger,
}

/// What the deciding strategy observed beyond the close itself. The
/// `strategy` tag names the variant.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "strategy", rename_all = "snake_case")]
pub enum StrategyObservation {
    /// The scheduled rule uses no state beyond the close.
    Scheduled,
    Drawdown(DrawdownObservation),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct DrawdownObservation {
    #[serde(serialize_with = "write_decimal")]
    pub peak: Decimal,
    #[serde(serialize_with = "write_posting")]
    pub drawdown: Decimal,
    #[serde(serialize_with = "write_decimal")]
    pub threshold: Decimal,
    /// Exact price used by the rule to decide whether to buy.
    #[serde(serialize_with = "write_decimal")]
    pub trigger_price: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum RejectionReason {
    InsufficientFunds,
    ZeroQuantity,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Asset {
    Usdt,
    Btc,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct Posting {
    pub asset: Asset,
    #[serde(serialize_with = "write_posting")]
    pub amount: Decimal,
    #[serde(serialize_with = "write_posting")]
    pub balance_after: Decimal,
    #[serde(flatten)]
    pub cause: PostingCause,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(tag = "cause", content = "cause_id", rename_all = "snake_case")]
pub enum PostingCause {
    Contribution(EventId),
    Fill(EventId),
    Fee(EventId),
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct PortfolioResult {
    pub strategy: StrategyId,
    pub description: &'static str,
    pub summary: PortfolioSummary,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct PortfolioSummary {
    #[serde(serialize_with = "write_posting")]
    pub cash: Decimal,
    #[serde(serialize_with = "write_posting")]
    pub btc: Decimal,
    #[serde(serialize_with = "write_decimal")]
    pub final_close_price: Decimal,
    #[serde(serialize_with = "write_timestamp")]
    pub final_close_time: Timestamp,
    #[serde(serialize_with = "write_posting")]
    pub btc_value: Decimal,
    #[serde(serialize_with = "write_posting")]
    pub equity: Decimal,
    #[serde(serialize_with = "write_posting")]
    pub total_contributed: Decimal,
    #[serde(serialize_with = "write_posting")]
    pub total_fees: Decimal,
    pub planned_purchases: Vec<PlannedPurchaseSummary>,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
pub struct PlannedPurchaseSummary {
    #[serde(flatten)]
    pub links: PurchaseLinks,
    #[serde(serialize_with = "write_posting")]
    pub purchase_budget: Decimal,
    #[serde(flatten)]
    pub outcome: PurchaseOutcome,
}

#[derive(Debug, PartialEq, Eq, Serialize)]
#[serde(tag = "outcome", rename_all = "snake_case")]
pub enum PurchaseOutcome {
    Filled {
        decision_id: EventId,
        fill_id: EventId,
    },
    Rejected {
        decision_id: EventId,
        rejection_id: EventId,
    },
    UnfilledAtEndOfReplay {
        decision_id: EventId,
        unfilled_id: EventId,
    },
    WaitingAtEndOfReplay {
        last_decision_id: Option<EventId>,
    },
}

/// Format a timestamp as RFC 3339 in UTC with 0, 3, 6 or 9 fractional-second
/// digits, the fewest that show it exactly.
pub fn format_timestamp(time: Timestamp) -> String {
    let nanos = time.subsec_nanosecond().unsigned_abs();
    if nanos == 0 {
        format!("{time:.0}")
    } else if nanos.is_multiple_of(1_000_000) {
        format!("{time:.3}")
    } else if nanos.is_multiple_of(1_000) {
        format!("{time:.6}")
    } else {
        format!("{time:.9}")
    }
}

fn write_decimal<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.collect_str(value)
}

/// Write a USDT amount or BTC quantity with exactly eight decimal places.
fn write_posting<S: Serializer>(value: &Decimal, serializer: S) -> Result<S::Ok, S::Error> {
    let formatted = format_eight_places(*value).ok_or_else(|| {
        ser::Error::custom("posting cannot be formatted exactly at 8 decimal places")
    })?;
    serializer.serialize_str(&formatted)
}

fn write_timestamp<S: Serializer>(time: &Timestamp, serializer: S) -> Result<S::Ok, S::Error> {
    serializer.serialize_str(&format_timestamp(*time))
}
