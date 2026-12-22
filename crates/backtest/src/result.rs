//! The backtest trace. Event links refer to one-based positions in the trace.

use std::sync::Arc;

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::{Serialize, Serializer, ser};

use crate::{Decision, Performance, ResolvedPeriod, Side, format_eight_places};

#[derive(Debug, Serialize)]
pub struct BacktestResult {
    pub period: ResolvedPeriod,
    pub events: Vec<Event>,
    pub portfolios: Vec<PortfolioResult>,
}

#[derive(Debug, Serialize)]
pub struct PortfolioResult {
    pub portfolio: String,
    pub summary: PortfolioSummary,
    pub performance: Performance,
}

#[derive(Debug, Serialize)]
pub struct PortfolioSummary {
    #[serde(serialize_with = "write_eight_places")]
    pub position_usdt: Decimal,
    #[serde(serialize_with = "write_eight_places")]
    pub position_btc: Decimal,
    #[serde(serialize_with = "write_eight_places")]
    pub btc_position_value_usdt: Decimal,
    #[serde(serialize_with = "write_eight_places")]
    pub equity_usdt: Decimal,
    #[serde(serialize_with = "write_eight_places")]
    pub total_deposited_usdt: Decimal,
    #[serde(serialize_with = "write_eight_places")]
    pub total_fees_usdt: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(transparent)]
pub struct EventId(pub usize);

impl std::fmt::Display for EventId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "#{}", self.0)
    }
}

#[derive(Debug, Serialize)]
pub struct Event {
    pub id: EventId,
    #[serde(serialize_with = "write_timestamp")]
    pub time: Timestamp,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub portfolio: Option<Arc<str>>,
    #[serde(flatten)]
    pub kind: EventKind,
}

#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum EventKind {
    CandleOpen {
        candle_index: usize,
        candle: String,
        open: Decimal,
    },
    CandleClose {
        candle_index: usize,
        candle: String,
        #[serde(serialize_with = "write_timestamp")]
        open_time: Timestamp,
        open: Decimal,
        high: Decimal,
        low: Decimal,
        close: Decimal,
        volume: Decimal,
    },
    Deposit {
        deposit_id: String,
        #[serde(serialize_with = "write_eight_places")]
        amount: Decimal,
        ledger_entry_id: EventId,
    },
    Decision {
        candle_close_id: EventId,
        #[serde(flatten)]
        decision: Decision,
    },
    Fill {
        decision_id: EventId,
        candle_open_id: EventId,
        side: Side,
        price: Decimal,
        #[serde(serialize_with = "write_eight_places")]
        quantity_btc: Decimal,
        #[serde(serialize_with = "write_eight_places")]
        gross_notional_usdt: Decimal,
        fee_id: EventId,
        usdt_ledger_entry_id: EventId,
        btc_ledger_entry_id: EventId,
    },
    Rejection {
        decision_id: EventId,
        candle_open_id: EventId,
        side: Side,
        reason: RejectionReason,
        price: Decimal,
        #[serde(serialize_with = "write_eight_places")]
        quantity_btc: Decimal,
        #[serde(serialize_with = "write_eight_places")]
        gross_notional_usdt: Decimal,
        #[serde(serialize_with = "write_eight_places")]
        fee_usdt: Decimal,
        asset: Asset,
        #[serde(serialize_with = "write_eight_places")]
        required: Decimal,
        #[serde(serialize_with = "write_eight_places")]
        available: Decimal,
    },
    Unfilled {
        decision_id: EventId,
        side: Side,
    },
    Fee {
        fill_id: EventId,
        ledger_entry_id: EventId,
        #[serde(serialize_with = "write_eight_places")]
        amount: Decimal,
        asset: Asset,
    },
    LedgerEntry {
        #[serde(flatten)]
        ledger_entry: LedgerEntry,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RejectionReason {
    ZeroQuantity,
    ZeroGrossNotional,
    InsufficientUsdt,
    InsufficientBtc,
}

impl std::fmt::Display for RejectionReason {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::ZeroQuantity => "zero_quantity",
            Self::ZeroGrossNotional => "zero_gross_notional",
            Self::InsufficientUsdt => "insufficient_usdt",
            Self::InsufficientBtc => "insufficient_btc",
        })
    }
}

impl Serialize for RejectionReason {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Asset {
    Usdt,
    Btc,
}

impl std::fmt::Display for Asset {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Usdt => "USDT",
            Self::Btc => "BTC",
        })
    }
}

impl Serialize for Asset {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Debug, Serialize)]
pub struct LedgerEntry {
    pub asset: Asset,
    #[serde(serialize_with = "write_eight_places")]
    pub amount: Decimal,
    pub cause_id: EventId,
    #[serde(serialize_with = "write_eight_places")]
    pub position_after: Decimal,
}

pub(crate) fn write_eight_places<S: Serializer>(
    value: &Decimal,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let formatted = format_eight_places(*value).ok_or_else(|| {
        ser::Error::custom("amount cannot be formatted exactly at 8 decimal places")
    })?;
    serializer.serialize_str(&formatted)
}

#[expect(
    clippy::ref_option,
    reason = "serde passes serialize_with a reference to the field"
)]
pub(crate) fn write_optional_eight_places<S: Serializer>(
    value: &Option<Decimal>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    match value {
        Some(value) => write_eight_places(value, serializer),
        None => serializer.serialize_none(),
    }
}

pub(crate) fn write_timestamp<S: Serializer>(
    time: &Timestamp,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(time)
}
