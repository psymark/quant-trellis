//! A portfolio's positions and totals, updated from its ledger entries.

use rust_decimal::Decimal;

use crate::{
    BacktestError, Positions, Side,
    arithmetic::add_exact,
    execution::Trade,
    result::{Asset, EventId, LedgerEntry},
};

#[derive(Clone, Copy, Default)]
pub(crate) struct Ledger {
    pub positions: Positions,
    pub total_deposited_usdt: Decimal,
    pub total_fees_usdt: Decimal,
}

impl Ledger {
    pub fn deposit(
        &mut self,
        amount: Decimal,
        deposit_id: EventId,
    ) -> Result<LedgerEntry, BacktestError> {
        let total = add_exact(self.total_deposited_usdt, amount)
            .ok_or(BacktestError::Arithmetic("summing deposits"))?;
        let ledger_entry = self.record_entry(Asset::Usdt, amount, deposit_id)?;
        self.total_deposited_usdt = total;
        Ok(ledger_entry)
    }

    pub fn fill(
        &mut self,
        trade: &Trade,
        fill_id: EventId,
        fee_id: EventId,
    ) -> Result<[LedgerEntry; 3], BacktestError> {
        let mut next = *self;
        let (usdt_delta, btc_delta) = match trade.side {
            Side::Buy => (-trade.gross_notional_usdt, trade.quantity_btc),
            Side::Sell => (trade.gross_notional_usdt, -trade.quantity_btc),
        };
        let ledger_entries = [
            next.record_entry(Asset::Usdt, usdt_delta, fill_id)?,
            next.record_entry(Asset::Btc, btc_delta, fill_id)?,
            next.record_entry(Asset::Usdt, -trade.fee_usdt, fee_id)?,
        ];
        next.total_fees_usdt = add_exact(next.total_fees_usdt, trade.fee_usdt)
            .ok_or(BacktestError::Arithmetic("summing fees"))?;
        *self = next;
        Ok(ledger_entries)
    }

    fn record_entry(
        &mut self,
        asset: Asset,
        amount: Decimal,
        cause_id: EventId,
    ) -> Result<LedgerEntry, BacktestError> {
        let position = match asset {
            Asset::Usdt => &mut self.positions.position_usdt,
            Asset::Btc => &mut self.positions.position_btc,
        };
        let position_after = add_exact(*position, amount)
            .ok_or(BacktestError::Arithmetic("summing ledger entries"))?;
        if position_after < Decimal::ZERO {
            return Err(BacktestError::Internal(
                "ledger entry would make a position negative",
            ));
        }
        *position = position_after;
        Ok(LedgerEntry {
            asset,
            amount,
            cause_id,
            position_after,
        })
    }
}
