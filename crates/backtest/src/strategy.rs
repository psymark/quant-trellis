//! The built-ins and validation shared by all strategy decisions.

use rust_decimal::Decimal;

use crate::{
    BacktestError, Builtins, Context, Decision, Strategies, Strategy,
    arithmetic::{check_precision, floor_price_drawdown},
    execution::Order,
    read_decimal,
};

#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct BuiltinIdentity {
    pub id: &'static str,
    pub version: &'static str,
}

const SCHEDULED: BuiltinIdentity = BuiltinIdentity {
    id: "scheduled",
    version: "2.0.0",
};
const DRAWDOWN: BuiltinIdentity = BuiltinIdentity {
    id: "drawdown",
    version: "2.0.0",
};

pub const BUILTIN_STRATEGIES: [BuiltinIdentity; 2] = [SCHEDULED, DRAWDOWN];

pub(crate) enum Runner<'a> {
    Scheduled {
        requested_notional: String,
        every: usize,
    },
    Drawdown {
        requested_notional: String,
        threshold: Decimal,
        peak: Decimal,
        in_price_drawdown: bool,
    },
    Custom {
        id: &'a str,
        strategy: &'a mut dyn Strategy,
    },
}

impl<'a> Runner<'a> {
    pub fn new(strategies: Strategies<'a>) -> Result<Vec<Self>, BacktestError> {
        match strategies {
            Strategies::Builtins(settings) => Self::builtins(settings),
            Strategies::Custom { id, strategy } => {
                if id.is_empty() {
                    return Err(BacktestError::InvalidInput(
                        "strategy id must be nonempty".into(),
                    ));
                }
                Ok(vec![Self::Custom { id, strategy }])
            }
        }
    }

    fn builtins(settings: Builtins) -> Result<Vec<Self>, BacktestError> {
        for (field, value) in [
            ("requested_notional_usdt", settings.requested_notional_usdt),
            (
                "price_drawdown_threshold",
                settings.price_drawdown_threshold,
            ),
        ] {
            check_precision(field, value).map_err(BacktestError::InvalidInput)?;
        }
        if settings.requested_notional_usdt <= Decimal::ZERO {
            return Err(BacktestError::InvalidInput(
                "requested_notional_usdt must be positive".into(),
            ));
        }
        if settings.scheduled_every == 0 {
            return Err(BacktestError::InvalidInput(
                "scheduled_every must be positive".into(),
            ));
        }
        if !(Decimal::ZERO..=Decimal::ONE).contains(&settings.price_drawdown_threshold) {
            return Err(BacktestError::InvalidInput(
                "price_drawdown_threshold must be between zero and one".into(),
            ));
        }

        let requested_notional = settings.requested_notional_usdt.to_string();
        Ok(vec![
            Self::Scheduled {
                requested_notional: requested_notional.clone(),
                every: settings.scheduled_every,
            },
            Self::Drawdown {
                requested_notional,
                threshold: settings.price_drawdown_threshold,
                peak: Decimal::ZERO,
                in_price_drawdown: false,
            },
        ])
    }

    pub fn id(&self) -> &str {
        match self {
            Self::Scheduled { .. } => SCHEDULED.id,
            Self::Drawdown { .. } => DRAWDOWN.id,
            Self::Custom { id, .. } => id,
        }
    }

    pub fn decide(&mut self, context: &Context<'_>) -> Result<Decision, BacktestError> {
        match self {
            Self::Scheduled {
                requested_notional,
                every,
            } => Ok(if context.candle_index.is_multiple_of(*every) {
                buy(requested_notional, "Scheduled entry")
            } else {
                hold("Between scheduled entries")
            }),
            Self::Drawdown {
                requested_notional,
                threshold,
                peak,
                in_price_drawdown,
            } => {
                *peak = (*peak).max(context.candle.close);
                // With an eight-place threshold, flooring the observed price drawdown
                // to eight places preserves the exact trigger comparison.
                let price_drawdown = floor_price_drawdown(*peak, context.candle.close).ok_or(
                    BacktestError::Arithmetic("calculating the observed price drawdown"),
                )?;
                let at_trigger = price_drawdown >= *threshold;
                let was_at_trigger = std::mem::replace(in_price_drawdown, at_trigger);
                Ok(match (at_trigger, was_at_trigger) {
                    (true, false) => buy(
                        requested_notional,
                        "Close reached the price drawdown trigger",
                    ),
                    (true, true) => hold("Close remains at or below the price drawdown trigger"),
                    (false, _) => hold("Close is above the price drawdown trigger"),
                })
            }
            Self::Custom { id, strategy } => strategy
                .on_close(context)
                .map_err(|message| decision_error(id, context, &message)),
        }
    }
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

fn decision_error(id: &str, context: &Context<'_>, message: &str) -> BacktestError {
    BacktestError::InvalidInput(format!(
        "strategy {id:?} at candle {} close ({}): {message}",
        context.candle_index, context.candle.close_time
    ))
}
