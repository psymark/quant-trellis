use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::Candle;

#[derive(Clone, Copy, Debug, Serialize)]
pub struct Builtins {
    pub buy_budget_usdt: Decimal,
    pub scheduled_every: usize,
    pub drawdown_threshold: Decimal,
}

#[derive(Debug, Serialize)]
pub struct Context<'a> {
    pub candle_index: usize,
    #[serde(serialize_with = "crate::market::serialize_context_candle")]
    pub candle: &'a Candle,
    pub portfolio: Balances,
    pub fee_rate: Decimal,
    pub previous_order: Option<&'a Outcome>,
}

#[derive(Clone, Copy, Debug, Default, Serialize)]
pub struct Balances {
    pub cash_usdt: Decimal,
    pub btc: Decimal,
}

#[derive(Clone, Copy, Debug, Serialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    Buy,
    Sell,
}

#[derive(Clone, Debug, Serialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Filled {
        side: Side,
        price: Decimal,
        quantity_btc: Decimal,
        gross_usdt: Decimal,
        fee_usdt: Decimal,
    },
    Rejected {
        side: Side,
        reason: &'static str,
    },
}

/// Retain the original strings until the engine checks precision and sizing.
#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum Decision {
    Buy {
        notional_usdt: String,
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
