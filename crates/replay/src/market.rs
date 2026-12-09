//! Market input in chronological candle order. Adjacent candles may touch.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::{ReplayError, arithmetic::read_decimal};

#[derive(Debug, Clone, Deserialize)]
pub struct CandleFile {
    pub label: String,
    pub source: String,
    pub instrument: String,
    pub candles: Vec<Candle>,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Candle {
    pub label: Option<String>,
    pub open_time: DateTime<Utc>,
    pub close_time: DateTime<Utc>,
    #[serde(deserialize_with = "read_decimal")]
    pub open: Decimal,
    #[serde(deserialize_with = "read_decimal")]
    pub close: Decimal,
}

impl CandleFile {
    pub(crate) fn validate(&self) -> Result<&Candle, ReplayError> {
        if self.instrument != "BTC/USDT" {
            return Err(ReplayError::InvalidInput(format!(
                "expected instrument BTC/USDT, got {:?}",
                self.instrument
            )));
        }
        let last = self
            .candles
            .last()
            .ok_or_else(|| ReplayError::InvalidInput("candle list is empty".into()))?;

        let mut previous_close = None;
        for (index, candle) in self.candles.iter().enumerate() {
            let error = |message| {
                ReplayError::InvalidInput(format!("candle {}: {message}", candle.name(index)))
            };
            if candle.close_time <= candle.open_time {
                return Err(error("close_time must be after open_time"));
            }
            if previous_close.is_some_and(|close| candle.open_time < close) {
                return Err(error(
                    "open_time is before the previous candle's close_time",
                ));
            }
            if candle.open <= Decimal::ZERO || candle.close <= Decimal::ZERO {
                return Err(error("open and close prices must be positive"));
            }
            previous_close = Some(candle.close_time);
        }
        Ok(last)
    }
}

impl Candle {
    pub(crate) fn name(&self, index: usize) -> String {
        self.label.clone().unwrap_or_else(|| index.to_string())
    }
}
