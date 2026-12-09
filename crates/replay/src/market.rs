//! Market input in chronological candle order. Adjacent candles may touch.

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, de};

use crate::{
    ReplayError,
    arithmetic::has_posting_precision,
    input::{read_decimal, read_timestamp},
};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CandleFile {
    pub label: String,
    pub source: String,
    pub instrument: String,
    #[serde(deserialize_with = "read_candles")]
    pub candles: Vec<Candle>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "CandleInput")]
pub struct Candle {
    pub label: Option<String>,
    pub open_time: DateTime<Utc>,
    pub close_time: DateTime<Utc>,
    pub open: Decimal,
    pub close: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandleInput {
    label: Option<String>,
    #[serde(deserialize_with = "read_timestamp")]
    open_time: DateTime<Utc>,
    #[serde(deserialize_with = "read_timestamp")]
    close_time: DateTime<Utc>,
    open: String,
    close: String,
}

impl CandleInput {
    fn into_candle(self, index: Option<usize>) -> Result<Candle, String> {
        let subject = match (&self.label, index) {
            (Some(label), _) => format!("candle {label}"),
            (None, Some(index)) => format!("candle {index}"),
            (None, None) => "candle".into(),
        };
        Ok(Candle {
            label: self.label,
            open_time: self.open_time,
            close_time: self.close_time,
            open: read_decimal(&self.open, &subject, "open")?,
            close: read_decimal(&self.close, &subject, "close")?,
        })
    }
}

impl TryFrom<CandleInput> for Candle {
    type Error = String;

    fn try_from(input: CandleInput) -> Result<Self, Self::Error> {
        input.into_candle(None)
    }
}

fn read_candles<'de, D: Deserializer<'de>>(source: D) -> Result<Vec<Candle>, D::Error> {
    Vec::<CandleInput>::deserialize(source)?
        .into_iter()
        .enumerate()
        .map(|(index, candle)| candle.into_candle(Some(index)).map_err(de::Error::custom))
        .collect()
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
            let error = |message: &str| {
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
            for (field, price) in [("open", candle.open), ("close", candle.close)] {
                if !has_posting_precision(price) {
                    return Err(error(&format!(
                        "{field} must have at most 8 decimal places"
                    )));
                }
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
