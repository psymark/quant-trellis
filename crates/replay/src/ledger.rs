//! A portfolio's balances and totals, updated from its ledger postings.

use rust_decimal::Decimal;

use crate::{
    Balances, ReplayError, Side,
    arithmetic::add_postings,
    execution::Trade,
    result::{Asset, EventId, Posting},
};

#[derive(Clone, Copy, Default)]
pub(crate) struct Ledger {
    pub balances: Balances,
    pub total_deposited_usdt: Decimal,
    pub total_fees_usdt: Decimal,
}

impl Ledger {
    pub fn deposit(
        &mut self,
        amount: Decimal,
        deposit_id: EventId,
    ) -> Result<Posting, ReplayError> {
        let total = add_postings(self.total_deposited_usdt, amount)
            .ok_or(ReplayError::Arithmetic("summing deposits"))?;
        let posting = self.post(Asset::Usdt, amount, deposit_id)?;
        self.total_deposited_usdt = total;
        Ok(posting)
    }

    pub fn fill(
        &mut self,
        trade: &Trade,
        fill_id: EventId,
        fee_id: EventId,
    ) -> Result<[Posting; 3], ReplayError> {
        let mut next = *self;
        let (cash, btc) = match trade.side {
            Side::Buy => (-trade.gross_usdt, trade.quantity_btc),
            Side::Sell => (trade.gross_usdt, -trade.quantity_btc),
        };
        let postings = [
            next.post(Asset::Usdt, cash, fill_id)?,
            next.post(Asset::Btc, btc, fill_id)?,
            next.post(Asset::Usdt, -trade.fee_usdt, fee_id)?,
        ];
        next.total_fees_usdt = add_postings(next.total_fees_usdt, trade.fee_usdt)
            .ok_or(ReplayError::Arithmetic("summing fees"))?;
        *self = next;
        Ok(postings)
    }

    fn post(
        &mut self,
        asset: Asset,
        amount: Decimal,
        cause_id: EventId,
    ) -> Result<Posting, ReplayError> {
        let balance = match asset {
            Asset::Usdt => &mut self.balances.cash_usdt,
            Asset::Btc => &mut self.balances.btc,
        };
        let balance_after = add_postings(*balance, amount)
            .ok_or(ReplayError::Arithmetic("summing ledger postings"))?;
        if balance_after < Decimal::ZERO {
            return Err(ReplayError::Internal(
                "posting would make a balance negative",
            ));
        }
        *balance = balance_after;
        Ok(Posting {
            asset,
            amount,
            cause_id,
            balance_after,
        })
    }
}
