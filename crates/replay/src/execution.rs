//! A close's buy request can fill at the next candle open. Divide its budget
//! by the open and round BTC down to eight places. Round cost and the separate
//! USDT fee half up to eight places, then check cash for the sum. A rejected
//! order is final and makes no ledger postings.

use rust_decimal::Decimal;

use crate::{
    ReplayError,
    arithmetic::{POSTING_PLACES, add_postings, from_units, round_usdt_product, scaled_quotient},
    result::RejectionReason,
};

pub(crate) struct Trade {
    pub quantity: Decimal,
    pub cost: Decimal,
    pub fee: Decimal,
}

pub(crate) enum FillAttempt {
    Filled(Trade),
    Rejected {
        reason: RejectionReason,
        required: Decimal,
    },
}

pub(crate) fn attempt_fill(
    budget: Decimal,
    open: Decimal,
    cash: Decimal,
    fee_rate: Decimal,
) -> Result<FillAttempt, ReplayError> {
    let quantity = scaled_quotient(budget, open, POSTING_PLACES)
        .and_then(|quotient| from_units(quotient.units, POSTING_PLACES))
        .ok_or(ReplayError::Arithmetic("sizing a purchase"))?;
    let cost = round_usdt_product(quantity, open)
        .ok_or(ReplayError::Arithmetic("calculating purchase cost"))?;
    let fee = round_usdt_product(cost, fee_rate)
        .ok_or(ReplayError::Arithmetic("calculating purchase fee"))?;
    let required =
        add_postings(cost, fee).ok_or(ReplayError::Arithmetic("adding purchase cost and fee"))?;

    let reason = if quantity.is_zero() {
        RejectionReason::ZeroQuantity
    } else if cash < required {
        RejectionReason::InsufficientFunds
    } else {
        return Ok(FillAttempt::Filled(Trade {
            quantity,
            cost,
            fee,
        }));
    };
    Ok(FillAttempt::Rejected { reason, required })
}
