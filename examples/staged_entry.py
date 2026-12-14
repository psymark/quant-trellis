from decimal import Decimal

TRELLIS_API_VERSION = 1
STRATEGY_ID = "staged-entry"
STRATEGY_VERSION = "1.0.0"


def on_close(context):
    close = Decimal(context["candle"]["close"])
    cash = Decimal(context["portfolio"]["cash_usdt"])
    btc = Decimal(context["portfolio"]["btc"])

    if btc == 0 and cash >= 101 and close >= 10000:
        return {"action": "buy", "notional_usdt": "100", "reason": "Open position"}
    if btc == Decimal("0.01") and cash >= Decimal("50.50") and close <= 9000:
        return {"action": "buy", "notional_usdt": "50", "reason": "Add after decline"}
    if btc >= Decimal("0.015") and close >= 11000:
        return {"action": "sell", "quantity_btc": "0.004", "reason": "Reduce after recovery"}
    return {"action": "hold", "reason": "Keep remaining position"}
