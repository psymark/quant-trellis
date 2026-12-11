//! The purchase rules. Each sees only completed candles and keeps only its own
//! state. `docs/replay.md` (Replay rules) states when a rule decides.

use rust_decimal::Decimal;

use crate::{
    ReplayError,
    arithmetic::{exact_product, floor_drawdown},
    result::{
        DecisionAction, DecisionReason, DrawdownObservation, StrategyId, StrategyObservation,
    },
};

pub(crate) enum Strategy {
    Scheduled,
    Drawdown { peak: Decimal, threshold: Decimal },
}

impl StrategyId {
    pub(crate) fn description(self) -> &'static str {
        match self {
            Self::Scheduled => {
                "Request a buy at the first eligible candle close for a fill at the next open."
            }
            Self::Drawdown => "Wait for a close at or below the drawdown trigger.",
        }
    }
}

pub(crate) struct Decision {
    pub action: DecisionAction,
    pub reason: DecisionReason,
    pub observation: StrategyObservation,
}

impl Strategy {
    pub fn drawdown(threshold: Decimal) -> Self {
        Self::Drawdown {
            peak: Decimal::ZERO,
            threshold,
        }
    }

    pub fn id(&self) -> StrategyId {
        match self {
            Self::Scheduled => StrategyId::Scheduled,
            Self::Drawdown { .. } => StrategyId::Drawdown,
        }
    }

    /// The peak includes closes before the first contribution arrives.
    pub fn observe_close(&mut self, close: Decimal) {
        match self {
            Self::Scheduled => {}
            Self::Drawdown { peak, .. } => *peak = (*peak).max(close),
        }
    }

    pub fn decide(&self, close: Decimal) -> Result<Decision, ReplayError> {
        match *self {
            Self::Scheduled => Ok(Decision {
                action: DecisionAction::Buy,
                reason: DecisionReason::FirstEligibleClose,
                observation: StrategyObservation::Scheduled,
            }),
            Self::Drawdown { peak, threshold } => drawdown_decision(close, peak, threshold),
        }
    }
}

fn drawdown_decision(
    close: Decimal,
    peak: Decimal,
    threshold: Decimal,
) -> Result<Decision, ReplayError> {
    // Compare the exact trigger price. The reported drawdown is rounded for display.
    let trigger_price = Decimal::ONE
        .checked_sub(threshold)
        .and_then(|fraction| exact_product(peak, fraction))
        .ok_or(ReplayError::Arithmetic("calculating the drawdown trigger"))?;
    let (action, reason) = if close <= trigger_price {
        (DecisionAction::Buy, DecisionReason::AtOrBelowTrigger)
    } else {
        (DecisionAction::Wait, DecisionReason::AboveTrigger)
    };

    let drawdown = floor_drawdown(peak, close)
        .ok_or(ReplayError::Arithmetic("calculating the observed drawdown"))?;
    Ok(Decision {
        action,
        reason,
        observation: StrategyObservation::Drawdown(DrawdownObservation {
            peak,
            drawdown,
            threshold,
            trigger_price,
        }),
    })
}
