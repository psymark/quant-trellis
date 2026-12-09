//! Rules observe completed candles and retain only their own strategy state.
//! Each close yields the same decision for every eligible purchase in a rule.

use std::cmp::Ordering;

use rust_decimal::Decimal;

use crate::{
    Candle, ReplayError,
    arithmetic::{POSTING_PLACES, scaled_quotient},
    result::{DecisionAction, DrawdownObservation, StrategyId},
};

pub(crate) trait Strategy {
    fn id(&self) -> StrategyId;
    fn observe_close(&mut self, candle: &Candle) -> Result<Decision, ReplayError>;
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

    fn observe_close(&mut self, _: &Candle) -> Result<Decision, ReplayError> {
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

    fn observe_close(&mut self, candle: &Candle) -> Result<Decision, ReplayError> {
        let close = candle.close;
        self.peak = self.peak.max(close);
        let trigger_fraction = Decimal::ONE - self.threshold;
        let trigger_price = self
            .peak
            .checked_mul(trigger_fraction)
            .ok_or(ReplayError::Arithmetic("calculating the drawdown trigger"))?;
        // Compare close / peak with the trigger fraction. The remainder
        // distinguishes exact equality from a close just above the trigger.
        let ratio = scaled_quotient(close, self.peak, trigger_fraction.scale())
            .ok_or(ReplayError::Arithmetic("comparing the drawdown trigger"))?;
        let at_or_below_trigger = match ratio.units.cmp(&trigger_fraction.mantissa()) {
            Ordering::Less => true,
            Ordering::Equal => ratio.exact,
            Ordering::Greater => false,
        };
        let (action, reason) = if at_or_below_trigger {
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

        // Drawdown is one minus this ratio. On an exact half, rounding the
        // ratio down therefore rounds the drawdown up.
        let ratio = scaled_quotient(close, self.peak, POSTING_PLACES)
            .ok_or(ReplayError::Arithmetic("calculating the observed drawdown"))?;
        let ratio_units = ratio.units + i128::from(ratio.fraction_vs_half == Ordering::Greater);
        let drawdown_units = 10_i128.pow(POSTING_PLACES) - ratio_units;
        let drawdown = Decimal::try_from_i128_with_scale(drawdown_units, POSTING_PLACES)
            .map_err(|_| ReplayError::Arithmetic("displaying the observed drawdown"))?;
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
