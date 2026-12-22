//! The built-ins and validation shared by all strategy decisions.

use rust_decimal::Decimal;
use serde::Serialize;

use crate::{
    BacktestError, Context, Decision, Strategy,
    arithmetic::{check_precision, floor_price_drawdown},
    execution::Order,
    read_decimal,
};

#[derive(Debug, Clone, Copy, Serialize)]
pub struct BuiltinIdentity {
    pub id: &'static str,
    pub version: &'static str,
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct ScheduledSettings {
    pub requested_notional_usdt: Decimal,
    pub scheduled_every: usize,
}

/// Buy a fixed notional at the first close and every `scheduled_every` candles after it.
pub struct Scheduled {
    requested_notional: String,
    every: usize,
}

impl Scheduled {
    pub const IDENTITY: BuiltinIdentity = BuiltinIdentity {
        id: "scheduled",
        version: "2.0.0",
    };

    pub fn new(settings: ScheduledSettings) -> Result<Self, BacktestError> {
        if settings.scheduled_every == 0 {
            return Err(BacktestError::InvalidInput(
                "scheduled_every must be positive".into(),
            ));
        }
        Ok(Self {
            requested_notional: requested_notional(settings.requested_notional_usdt)?,
            every: settings.scheduled_every,
        })
    }
}

impl Strategy for Scheduled {
    fn on_close(&mut self, context: &Context<'_>) -> Result<Decision, String> {
        Ok(if context.candle_index.is_multiple_of(self.every) {
            buy(&self.requested_notional, "Scheduled entry")
        } else {
            hold("Between scheduled entries")
        })
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
pub struct DrawdownSettings {
    pub requested_notional_usdt: Decimal,
    pub price_drawdown_threshold: Decimal,
}

/// Buy a fixed notional each time the close falls to the threshold below its peak.
pub struct Drawdown {
    requested_notional: String,
    threshold: Decimal,
    peak: Decimal,
    was_at_trigger: bool,
}

impl Drawdown {
    pub const IDENTITY: BuiltinIdentity = BuiltinIdentity {
        id: "drawdown",
        version: "2.0.0",
    };

    pub fn new(settings: DrawdownSettings) -> Result<Self, BacktestError> {
        let threshold = settings.price_drawdown_threshold;
        check_precision("price_drawdown_threshold", threshold)
            .map_err(BacktestError::InvalidInput)?;
        if !(Decimal::ZERO..=Decimal::ONE).contains(&threshold) {
            return Err(BacktestError::InvalidInput(
                "price_drawdown_threshold must be between zero and one".into(),
            ));
        }
        Ok(Self {
            requested_notional: requested_notional(settings.requested_notional_usdt)?,
            threshold,
            peak: Decimal::ZERO,
            was_at_trigger: false,
        })
    }
}

impl Strategy for Drawdown {
    fn on_close(&mut self, context: &Context<'_>) -> Result<Decision, String> {
        self.peak = self.peak.max(context.candle.close);
        // With an eight-place threshold, flooring the observed price drawdown
        // to eight places preserves the exact trigger comparison.
        let price_drawdown = floor_price_drawdown(self.peak, context.candle.close)
            .ok_or("decimal arithmetic failed while calculating the observed price drawdown")?;
        let at_trigger = price_drawdown >= self.threshold;
        let was_at_trigger = std::mem::replace(&mut self.was_at_trigger, at_trigger);
        Ok(match (at_trigger, was_at_trigger) {
            (true, false) => buy(
                &self.requested_notional,
                "Close reached the price drawdown trigger",
            ),
            (true, true) => hold("Close remains at or below the price drawdown trigger"),
            (false, _) => hold("Close is above the price drawdown trigger"),
        })
    }
}

fn requested_notional(value: Decimal) -> Result<String, BacktestError> {
    check_precision("requested_notional_usdt", value).map_err(BacktestError::InvalidInput)?;
    if value <= Decimal::ZERO {
        return Err(BacktestError::InvalidInput(
            "requested_notional_usdt must be positive".into(),
        ));
    }
    Ok(value.to_string())
}

fn buy(requested_notional: &str, reason: &str) -> Decision {
    Decision::Buy {
        requested_notional_usdt: requested_notional.into(),
        reason: reason.into(),
    }
}

fn hold(reason: &str) -> Decision {
    Decision::Hold {
        reason: reason.into(),
    }
}

pub(crate) fn to_order(
    decision: &Decision,
    id: &str,
    context: &Context<'_>,
) -> Result<Option<Order>, BacktestError> {
    let reason = match decision {
        Decision::Buy { reason, .. }
        | Decision::Sell { reason, .. }
        | Decision::Hold { reason } => reason,
    };
    if reason.trim().is_empty()
        || reason.contains([
            '\n', '\r', '\u{b}', '\u{c}', '\u{1c}', '\u{1d}', '\u{1e}', '\u{85}', '\u{2028}',
            '\u{2029}',
        ])
    {
        return Err(decision_error(
            id,
            context,
            "reason must be nonblank and single-line",
        ));
    }

    let amount = |text, field| {
        let value = read_decimal(text, "decision", field)
            .map_err(|message| decision_error(id, context, &message))?;
        if value <= Decimal::ZERO {
            return Err(decision_error(
                id,
                context,
                &format!("{field} must be positive"),
            ));
        }
        Ok(value)
    };
    match decision {
        Decision::Buy {
            requested_notional_usdt,
            ..
        } => Ok(Some(Order::Buy {
            requested_notional_usdt: amount(requested_notional_usdt, "requested_notional_usdt")?,
        })),
        Decision::Sell { quantity_btc, .. } => Ok(Some(Order::Sell {
            quantity_btc: amount(quantity_btc, "quantity_btc")?,
        })),
        Decision::Hold { .. } => Ok(None),
    }
}

pub(crate) fn decision_error(id: &str, context: &Context<'_>, message: &str) -> BacktestError {
    BacktestError::InvalidInput(format!(
        "strategy {id:?} at candle {} close ({}): {message}",
        context.candle_index, context.candle.close_time
    ))
}
