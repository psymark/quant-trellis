//! Size, price, and check one fill attempt at a candle open.
//! `docs/replay.md` (Replay rules) states the sizing, rounding, and cash rules.

use rust_decimal::Decimal;

use crate::{
    ReplayError,
    arithmetic::{add_postings, floor_btc_quantity, round_usdt},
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
        trade: Trade,
        required: Decimal,
    },
}

pub(crate) fn attempt_fill(
    budget: Decimal,
    open: Decimal,
    cash: Decimal,
    fee_rate: Decimal,
) -> Result<FillAttempt, ReplayError> {
    let quantity =
        floor_btc_quantity(budget, open).ok_or(ReplayError::Arithmetic("sizing a purchase"))?;
    let cost =
        round_usdt(quantity, open).ok_or(ReplayError::Arithmetic("calculating purchase cost"))?;
    let fee =
        round_usdt(cost, fee_rate).ok_or(ReplayError::Arithmetic("calculating purchase fee"))?;
    let required =
        add_postings(cost, fee).ok_or(ReplayError::Arithmetic("adding purchase cost and fee"))?;

    let trade = Trade {
        quantity,
        cost,
        fee,
    };
    let reason = if quantity.is_zero() {
        RejectionReason::ZeroQuantity
    } else if cash < required {
        RejectionReason::InsufficientFunds
    } else {
        return Ok(FillAttempt::Filled(trade));
    };
    Ok(FillAttempt::Rejected {
        reason,
        trade,
        required,
    })
}
