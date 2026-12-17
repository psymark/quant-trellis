use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{Candle, RejectionReason, input::Record};

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Builtins {
    pub requested_notional_usdt: Decimal,
    pub scheduled_every: usize,
    pub price_drawdown_threshold: Decimal,
}

#[derive(Debug, Serialize)]
pub struct Context<'a> {
    pub candle_index: usize,
    #[serde(serialize_with = "crate::market::serialize_context_candle")]
    pub candle: &'a Candle,
    pub portfolio: Positions,
    pub fee_rate: Decimal,
    pub previous_order: Option<&'a Outcome>,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Positions {
    pub position_usdt: Decimal,
    pub position_btc: Decimal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Side {
    Buy,
    Sell,
}

impl std::fmt::Display for Side {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Buy => "buy",
            Self::Sell => "sell",
        })
    }
}

impl Serialize for Side {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Filled {
        side: Side,
        price: Decimal,
        quantity_btc: Decimal,
        gross_notional_usdt: Decimal,
        fee_usdt: Decimal,
    },
    Rejected {
        side: Side,
        reason: RejectionReason,
    },
}

/// Retain the original strings until the engine checks precision and sizing.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(
    tag = "action",
    rename_all = "snake_case",
    try_from = "Record<DecisionInput>"
)]
pub enum Decision {
    Buy {
        requested_notional_usdt: String,
        reason: String,
    },
    Sell {
        quantity_btc: String,
        reason: String,
    },
    Hold {
        reason: String,
    },
}

// Deserializing an enum tag directly also accepts numeric variant indices.
// Require an actual string and distinguish an absent size from an explicit null.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DecisionInput {
    action: String,
    reason: String,
    #[serde(default, deserialize_with = "size")]
    requested_notional_usdt: Option<String>,
    #[serde(default, deserialize_with = "size")]
    quantity_btc: Option<String>,
}

fn size<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<String>, D::Error> {
    String::deserialize(d).map(Some)
}

impl TryFrom<Record<DecisionInput>> for Decision {
    type Error = &'static str;

    fn try_from(Record(input): Record<DecisionInput>) -> Result<Self, Self::Error> {
        let reason = input.reason;
        match (
            input.action.as_str(),
            input.requested_notional_usdt,
            input.quantity_btc,
        ) {
            ("buy", Some(requested_notional_usdt), None) => Ok(Self::Buy {
                requested_notional_usdt,
                reason,
            }),
            ("sell", None, Some(quantity_btc)) => Ok(Self::Sell {
                quantity_btc,
                reason,
            }),
            ("hold", None, None) => Ok(Self::Hold { reason }),
            _ => Err(
                "expected buy with requested_notional_usdt, sell with quantity_btc, or hold without a size",
            ),
        }
    }
}

pub trait Strategy {
    fn on_close(&mut self, context: &Context<'_>) -> Result<Decision, String>;
}

pub enum Strategies<'a> {
    Builtins(Builtins),
    Custom {
        id: &'a str,
        strategy: &'a mut dyn Strategy,
    },
}
