"""Invest half the cash after each deposit, and all of it after a deep price drawdown."""

from decimal import ROUND_DOWN, Decimal

TRELLIS_API_VERSION = 2
STRATEGY_ID = "dip-reserve-dca"
STRATEGY_VERSION = "1.0.0"

DEEP_DRAWDOWN = Decimal("0.30")

peak = Decimal(0)
previous_usdt = Decimal(0)


def on_close(context):
    global peak, previous_usdt
    close = Decimal(context["candle"]["close"])
    usdt = Decimal(context["portfolio"]["position_usdt"])
    fee_rate = Decimal(context["fee_rate"])

    peak = max(peak, close)
    deposited = usdt > previous_usdt
    previous_usdt = usdt
    if not deposited:
        return {"action": "hold", "reason": "Wait for a deposit"}

    if close <= peak * (1 - DEEP_DRAWDOWN):
        share, reason = Decimal(1), "Invest the reserve after a deep price drawdown"
    else:
        share, reason = Decimal("0.5"), "Invest half and keep a reserve"
    # The fee is charged on top of the notional. Whole cents leave room for rounding.
    affordable = (usdt * share / (1 + fee_rate)).quantize(Decimal("0.01"), ROUND_DOWN)
    if affordable < 10:
        return {"action": "hold", "reason": "Too little cash to invest"}
    return {"action": "buy", "requested_notional_usdt": str(affordable), "reason": reason}
