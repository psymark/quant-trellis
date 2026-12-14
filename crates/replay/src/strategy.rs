//! The built-ins and validation shared by all strategy decisions.

use rust_decimal::Decimal;

use crate::{
    Builtins, Context, Decision, ReplayError, Strategies, Strategy,
    arithmetic::{check_posting_precision, floor_drawdown},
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
        budget: String,
        every: usize,
    },
    Drawdown {
        budget: String,
        threshold: Decimal,
        peak: Decimal,
        in_drawdown: bool,
    },
    Custom {
        id: &'a str,
        strategy: &'a mut dyn Strategy,
    },
}

impl<'a> Runner<'a> {
    pub fn new(strategies: Strategies<'a>) -> Result<Vec<Self>, ReplayError> {
        match strategies {
            Strategies::Builtins(settings) => Self::builtins(settings),
            Strategies::Custom { id, strategy } => {
                if id.is_empty() {
                    return Err(ReplayError::InvalidInput(
                        "strategy id must be nonempty".into(),
                    ));
                }
                Ok(vec![Self::Custom { id, strategy }])
            }
        }
    }

    fn builtins(settings: Builtins) -> Result<Vec<Self>, ReplayError> {
        for (field, value) in [
            ("buy_budget_usdt", settings.buy_budget_usdt),
            ("drawdown_threshold", settings.drawdown_threshold),
        ] {
            check_posting_precision(field, value).map_err(ReplayError::InvalidInput)?;
        }
        if settings.buy_budget_usdt <= Decimal::ZERO {
            return Err(ReplayError::InvalidInput(
                "buy_budget_usdt must be positive".into(),
            ));
        }
        if settings.scheduled_every == 0 {
            return Err(ReplayError::InvalidInput(
                "scheduled_every must be positive".into(),
            ));
        }
        if !(Decimal::ZERO..=Decimal::ONE).contains(&settings.drawdown_threshold) {
            return Err(ReplayError::InvalidInput(
                "drawdown_threshold must be between zero and one".into(),
            ));
        }

        let budget = settings.buy_budget_usdt.to_string();
        Ok(vec![
            Self::Scheduled {
                budget: budget.clone(),
                every: settings.scheduled_every,
            },
            Self::Drawdown {
                budget,
                threshold: settings.drawdown_threshold,
                peak: Decimal::ZERO,
                in_drawdown: false,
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

    pub fn decide(&mut self, context: &Context<'_>) -> Result<Decision, ReplayError> {
        match self {
            Self::Scheduled { budget, every } => {
                Ok(if context.candle_index.is_multiple_of(*every) {
                    buy(budget, "Scheduled entry")
                } else {
                    hold("Between scheduled entries")
                })
            }
            Self::Drawdown {
                budget,
                threshold,
                peak,
                in_drawdown,
            } => {
                *peak = (*peak).max(context.candle.close);
                // With an eight-place threshold, flooring the observed drawdown
                // to eight places preserves the exact trigger comparison.
                let drawdown = floor_drawdown(*peak, context.candle.close)
                    .ok_or(ReplayError::Arithmetic("calculating the observed drawdown"))?;
                let at_trigger = drawdown >= *threshold;
                let was_at_trigger = std::mem::replace(in_drawdown, at_trigger);
                Ok(match (at_trigger, was_at_trigger) {
                    (true, false) => buy(budget, "Close reached the drawdown trigger"),
                    (true, true) => hold("Close remains at or below the drawdown trigger"),
                    (false, _) => hold("Close is above the drawdown trigger"),
                })
            }
            Self::Custom { id, strategy } => strategy
                .on_close(context)
                .map_err(|message| decision_error(id, context, &message)),
        }
    }
}

fn buy(budget: &str, reason: &str) -> Decision {
    Decision::Buy {
        notional_usdt: budget.into(),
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
) -> Result<Option<Order>, ReplayError> {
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
        Decision::Buy { notional_usdt, .. } => Ok(Some(Order::Buy {
            notional_usdt: amount(notional_usdt, "notional_usdt")?,
        })),
        Decision::Sell { quantity_btc, .. } => Ok(Some(Order::Sell {
            quantity_btc: amount(quantity_btc, "quantity_btc")?,
        })),
        Decision::Hold { .. } => Ok(None),
    }
}

fn decision_error(id: &str, context: &Context<'_>, message: &str) -> ReplayError {
    ReplayError::InvalidInput(format!(
        "strategy {id:?} at candle {} close ({}): {message}",
        context.candle_index, context.candle.close_time
    ))
}
