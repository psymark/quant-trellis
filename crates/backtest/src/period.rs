//! The part of the market history a backtest covers.

use jiff::Timestamp;
use serde::Serialize;

use crate::{BacktestError, Candle, input::read_timestamp, result::write_timestamp};

/// Requested bounds, from `from` up to but excluding `to`. An open bound uses
/// all the history on that side and keeps every deposit there.
#[derive(Debug, Clone, Copy, Default)]
pub struct Period {
    pub from: Option<Timestamp>,
    pub to: Option<Timestamp>,
}

/// The first open and last close a backtest covered.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct ResolvedPeriod {
    #[serde(serialize_with = "write_timestamp")]
    pub from: Timestamp,
    #[serde(serialize_with = "write_timestamp")]
    pub to: Timestamp,
    /// Scheduled deposits left out because they fall outside a requested bound.
    pub deposits_outside: usize,
}

pub(crate) struct Selection<'a> {
    pub candles: &'a [Candle],
    pub first: &'a Candle,
    pub last: &'a Candle,
}

impl Period {
    pub(crate) fn contains(&self, time: Timestamp) -> bool {
        self.from.is_none_or(|from| time >= from) && self.to.is_none_or(|to| time < to)
    }

    /// Select whole candles. `candles` must be validated, so they are in time order.
    pub(crate) fn select<'a>(&self, candles: &'a [Candle]) -> Result<Selection<'a>, BacktestError> {
        let start = match self.from {
            None => 0,
            Some(from) => candles
                .binary_search_by_key(&from, |candle| candle.open_time)
                .map_err(|_| off_boundary("from", from, "open", candles))?,
        };
        let end = match self.to {
            None => candles.len(),
            Some(to) => candles
                .binary_search_by_key(&to, |candle| candle.close_time)
                .map_err(|_| off_boundary("to", to, "close", candles))?
                .saturating_add(1),
        };
        let selected = candles.get(start..end).unwrap_or_default();
        let (Some(first), Some(last)) = (selected.first(), selected.last()) else {
            return Err(BacktestError::InvalidInput(
                "backtest period from must be before to".into(),
            ));
        };
        Ok(Selection {
            candles: selected,
            first,
            last,
        })
    }
}

fn off_boundary(field: &str, time: Timestamp, edge: &str, candles: &[Candle]) -> BacktestError {
    let covered = match (candles.first(), candles.last()) {
        (Some(first), Some(last)) => format!("{} to {}", first.open_time, last.close_time),
        _ => "nothing".into(),
    };
    BacktestError::InvalidInput(format!(
        "backtest period {field} {time} must match a candle {edge}, candles cover {covered}"
    ))
}

/// Read a UTC date such as `2021-01-01`, meaning its midnight, or an RFC 3339 timestamp.
pub fn read_period_bound(value: &str) -> Result<Timestamp, String> {
    let midnight = format!("{value}T00:00:00Z");
    let text = if value.len() == 10 { &midnight } else { value };
    read_timestamp(text, "backtest period", "bound")
        .map_err(|_| "expected a UTC date as YYYY-MM-DD or an RFC 3339 timestamp".into())
}
