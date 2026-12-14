//! Size, price, and check one order at a candle open.

use rust_decimal::Decimal;

use crate::{
    Balances, ReplayError, Side,
    arithmetic::{add_postings, floor_btc_quantity, round_usdt},
    result::{Asset, RejectionReason},
};

#[derive(Clone, Copy)]
pub(crate) enum Order {
    Buy { notional_usdt: Decimal },
    Sell { quantity_btc: Decimal },
}

impl Order {
    pub fn side(self) -> Side {
        match self {
            Self::Buy { .. } => Side::Buy,
            Self::Sell { .. } => Side::Sell,
        }
    }
}

pub(crate) struct Trade {
    pub side: Side,
    pub quantity_btc: Decimal,
    pub gross_usdt: Decimal,
    pub fee_usdt: Decimal,
}

pub(crate) enum FillAttempt {
    Filled(Trade),
    Rejected {
        reason: RejectionReason,
        trade: Trade,
        asset: Asset,
        required: Decimal,
        available: Decimal,
    },
}

pub(crate) fn attempt_fill(
    order: Order,
    open: Decimal,
    balances: Balances,
    fee_rate: Decimal,
) -> Result<FillAttempt, ReplayError> {
    let quantity_btc = match order {
        Order::Buy { notional_usdt } => floor_btc_quantity(notional_usdt, open)
            .ok_or(ReplayError::Arithmetic("sizing a buy"))?,
        Order::Sell { quantity_btc } => quantity_btc,
    };
    let gross_usdt =
        round_usdt(quantity_btc, open).ok_or(ReplayError::Arithmetic("calculating gross value"))?;
    let fee_usdt = round_usdt(gross_usdt, fee_rate)
        .ok_or(ReplayError::Arithmetic("calculating a trade fee"))?;
    let side = order.side();
    let (asset, required, available, insufficient) = match side {
        Side::Buy => (
            Asset::Usdt,
            add_postings(gross_usdt, fee_usdt)
                .ok_or(ReplayError::Arithmetic("adding gross value and fee"))?,
            balances.cash_usdt,
            RejectionReason::InsufficientCash,
        ),
        Side::Sell => (
            Asset::Btc,
            quantity_btc,
            balances.btc,
            RejectionReason::InsufficientBtc,
        ),
    };

    let trade = Trade {
        side,
        quantity_btc,
        gross_usdt,
        fee_usdt,
    };
    let reason = if quantity_btc.is_zero() {
        RejectionReason::ZeroQuantity
    } else if gross_usdt.is_zero() {
        RejectionReason::ZeroGross
    } else if available < required {
        insufficient
    } else {
        return Ok(FillAttempt::Filled(trade));
    };
    Ok(FillAttempt::Rejected {
        reason,
        trade,
        asset,
        required,
        available,
    })
}
