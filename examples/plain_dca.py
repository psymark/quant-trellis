"""Spend every deposit at the next open."""

from decimal import ROUND_DOWN, Decimal

TRELLIS_API_VERSION = 2
STRATEGY_ID = "plain-dca"
STRATEGY_VERSION = "1.0.0"


def on_close(context):
    usdt = Decimal(context["portfolio"]["position_usdt"])
    fee_rate = Decimal(context["fee_rate"])

    # The fee is charged on top of the notional. Whole cents leave room for rounding.
    affordable = (usdt / (1 + fee_rate)).quantize(Decimal("0.01"), ROUND_DOWN)
    if affordable >= 10:
        return {"action": "buy", "requested_notional_usdt": str(affordable), "reason": "Invest deposit"}
    return {"action": "hold", "reason": "Wait for a deposit"}
