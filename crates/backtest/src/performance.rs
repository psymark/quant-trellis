//! Compare how portfolios performed, independently of when deposits arrived.

use rust_decimal::{Decimal, RoundingStrategy};
use serde::Serialize;

use crate::{
    BacktestError, Positions, Side,
    arithmetic::{DECIMAL_PLACES, add_exact, round_quotient, round_usdt},
    execution::Trade,
    result::write_optional_eight_places,
};

/// Fractions, not percentages: `0.25` is 25%. A measurement is `None` when the
/// portfolio never held funds over a candle, or never bought.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
pub struct Performance {
    /// Compounded growth per candle, with the effect of deposits removed.
    #[serde(serialize_with = "write_optional_eight_places")]
    pub time_weighted_return: Option<Decimal>,
    /// The largest fall from a peak of the time-weighted return, so that a
    /// deposit cannot hide a loss.
    #[serde(serialize_with = "write_optional_eight_places")]
    pub max_portfolio_drawdown: Option<Decimal>,
    /// USDT spent on buys per BTC bought, before fees.
    #[serde(serialize_with = "write_optional_eight_places")]
    pub average_buy_price_usdt: Option<Decimal>,
    /// The mean across candles of the USDT share of equity.
    #[serde(serialize_with = "write_optional_eight_places")]
    pub average_cash_share: Option<Decimal>,
}

/// Ratios keep the 28 significant digits of `Decimal` until `finish` rounds them.
pub(crate) struct PerformanceTracker {
    /// Equity at the previous close plus deposits credited since.
    opening_equity: Decimal,
    growth: Decimal,
    peak_growth: Decimal,
    max_drawdown: Decimal,
    cash_share_sum: Decimal,
    funded_candles: u64,
    bought_btc: Decimal,
    bought_usdt: Decimal,
}

impl Default for PerformanceTracker {
    fn default() -> Self {
        Self {
            opening_equity: Decimal::ZERO,
            growth: Decimal::ONE,
            peak_growth: Decimal::ONE,
            max_drawdown: Decimal::ZERO,
            cash_share_sum: Decimal::ZERO,
            funded_candles: 0,
            bought_btc: Decimal::ZERO,
            bought_usdt: Decimal::ZERO,
        }
    }
}

const FAILED: BacktestError = BacktestError::Arithmetic("measuring performance");

impl PerformanceTracker {
    pub fn deposit(&mut self, amount: Decimal) -> Result<(), BacktestError> {
        self.opening_equity = add_exact(self.opening_equity, amount).ok_or(FAILED)?;
        Ok(())
    }

    pub fn fill(&mut self, trade: &Trade) -> Result<(), BacktestError> {
        if matches!(trade.side, Side::Buy) {
            self.bought_btc = add_exact(self.bought_btc, trade.quantity_btc).ok_or(FAILED)?;
            self.bought_usdt =
                add_exact(self.bought_usdt, trade.gross_notional_usdt).ok_or(FAILED)?;
        }
        Ok(())
    }

    /// Measure one candle at its close, before crediting deposits that arrived during it.
    pub fn measure(&mut self, positions: Positions, close: Decimal) -> Result<(), BacktestError> {
        self.try_measure(positions, close).ok_or(FAILED)
    }

    fn try_measure(&mut self, positions: Positions, close: Decimal) -> Option<()> {
        let equity = add_exact(
            positions.position_usdt,
            round_usdt(positions.position_btc, close)?,
        )?;
        if !self.opening_equity.is_zero() {
            let change = equity.checked_div(self.opening_equity)?;
            self.growth = self.growth.checked_mul(change)?;
            self.peak_growth = self.peak_growth.max(self.growth);
            let from_peak = self.growth.checked_div(self.peak_growth)?;
            self.max_drawdown = self.max_drawdown.max(Decimal::ONE.checked_sub(from_peak)?);
            self.funded_candles = self.funded_candles.checked_add(1)?;
            // Equity that rounds to zero holds no USDT, so its cash share is zero.
            if !equity.is_zero() {
                let cash_share = positions.position_usdt.checked_div(equity)?;
                self.cash_share_sum = self.cash_share_sum.checked_add(cash_share)?;
            }
        }
        self.opening_equity = equity;
        Some(())
    }

    pub fn finish(&self) -> Result<Performance, BacktestError> {
        let funded = self.funded_candles > 0;
        let average_buy_price_usdt = if self.bought_btc.is_zero() {
            None
        } else {
            Some(round_quotient(self.bought_usdt, self.bought_btc).ok_or(FAILED)?)
        };
        let average_cash_share = if funded {
            let candles = Decimal::from(self.funded_candles);
            Some(self.cash_share_sum.checked_div(candles).ok_or(FAILED)?)
        } else {
            None
        };
        let total_return = self.growth.checked_sub(Decimal::ONE).ok_or(FAILED)?;
        Ok(Performance {
            time_weighted_return: funded.then(|| round(total_return)),
            max_portfolio_drawdown: funded.then(|| round(self.max_drawdown)),
            average_buy_price_usdt,
            average_cash_share: average_cash_share.map(round),
        })
    }
}

fn round(ratio: Decimal) -> Decimal {
    ratio.round_dp_with_strategy(DECIMAL_PLACES, RoundingStrategy::MidpointAwayFromZero)
}
