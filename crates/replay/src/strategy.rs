//! Rules observe completed candles and retain only their own strategy state.
//! Each rule makes one decision per close when any of its purchases are eligible.

use rust_decimal::Decimal;

use crate::{
    Candle, ReplayError,
    arithmetic::{exact_product, floor_drawdown},
    result::{DecisionAction, DrawdownObservation, StrategyId},
};

pub(crate) trait Strategy {
    fn id(&self) -> StrategyId;
    fn observe_close(&mut self, _candle: &Candle) {}
    fn decide(&self, candle: &Candle) -> Result<Decision, ReplayError>;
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
    pub reason: &'static str,
    pub drawdown: Option<DrawdownObservation>,
}

pub(crate) struct Scheduled;

impl Strategy for Scheduled {
    fn id(&self) -> StrategyId {
        StrategyId::Scheduled
    }

    fn decide(&self, _: &Candle) -> Result<Decision, ReplayError> {
        Ok(Decision {
            action: DecisionAction::Buy,
            reason: "This is the first eligible candle close for the scheduled purchase.",
            drawdown: None,
        })
    }
}

pub(crate) struct Drawdown {
    peak: Decimal,
    threshold: Decimal,
}

impl Drawdown {
    pub fn new(threshold: Decimal) -> Self {
        Self {
            peak: Decimal::ZERO,
            threshold,
        }
    }
}

impl Strategy for Drawdown {
    fn id(&self) -> StrategyId {
        StrategyId::Drawdown
    }

    fn observe_close(&mut self, candle: &Candle) {
        self.peak = self.peak.max(candle.close);
    }

    fn decide(&self, candle: &Candle) -> Result<Decision, ReplayError> {
        let close = candle.close;
        let trigger_price = Decimal::ONE
            .checked_sub(self.threshold)
            .and_then(|fraction| exact_product(self.peak, fraction))
            .ok_or(ReplayError::Arithmetic("calculating the drawdown trigger"))?;
        let (action, reason) = if close <= trigger_price {
            (
                DecisionAction::Buy,
                "The close is at or below the drawdown trigger price.",
            )
        } else {
            (
                DecisionAction::Wait,
                "The close is above the drawdown trigger price.",
            )
        };

        let drawdown = floor_drawdown(self.peak, close)
            .ok_or(ReplayError::Arithmetic("calculating the observed drawdown"))?;
        Ok(Decision {
            action,
            reason,
            drawdown: Some(DrawdownObservation {
                peak: self.peak,
                drawdown,
                threshold: self.threshold,
                trigger_price,
            }),
        })
    }
}
