//! Each portfolio derives its balances by applying its own ledger postings.
//! Contributions credit cash. Fills debit purchase cost and credit BTC, and
//! their fees debit cash separately.

use rust_decimal::Decimal;

use crate::{
    ReplayError,
    arithmetic::add_postings,
    result::{Asset, Posting, PostingCause},
};

#[derive(Default)]
pub(crate) struct Ledger {
    pub cash: Decimal,
    pub btc: Decimal,
    pub total_contributed: Decimal,
    pub total_fees: Decimal,
}

impl Ledger {
    pub fn post(
        &mut self,
        asset: Asset,
        amount: Decimal,
        cause: PostingCause,
    ) -> Result<Posting, ReplayError> {
        let balance = match asset {
            Asset::Usdt => &mut self.cash,
            Asset::Btc => &mut self.btc,
        };
        *balance = add_postings(*balance, amount)
            .ok_or(ReplayError::Arithmetic("summing ledger postings"))?;

        // Totals use the same amounts as the postings returned in the trace.
        match cause {
            PostingCause::Contribution(_) => {
                self.total_contributed = add_postings(self.total_contributed, amount)
                    .ok_or(ReplayError::Arithmetic("summing contributions"))?;
            }
            PostingCause::Fee(_) => {
                self.total_fees = add_postings(self.total_fees, -amount)
                    .ok_or(ReplayError::Arithmetic("summing fees"))?;
            }
            PostingCause::Fill(_) => {}
        }
        Ok(Posting {
            asset,
            amount,
            balance_after: *balance,
            cause,
        })
    }
}
