//! Render the engine's serialized trace so decimals match the JSON view.

use std::{
    collections::BTreeMap,
    io::{self, ErrorKind, Write},
};

use serde_json::Value;

pub fn render(out: &mut impl Write, trace: &Value) -> io::Result<()> {
    let text = |key: &str| string(&trace[key]);
    let settings = &trace["settings"];
    let setting = |key: &str| string(&settings[key]);
    writeln!(out, "{} offline replay", text("instrument"))?;
    writeln!(
        out,
        "Candles: {} ({})",
        text("candle_label"),
        text("source")
    )?;
    writeln!(out, "Contributions: {}", text("contribution_label"))?;
    writeln!(
        out,
        "Fee rate {} ({}) | drawdown threshold {} | fills at {}",
        setting("fee_rate"),
        setting("fee_currency"),
        setting("drawdown_threshold"),
        setting("fill_timing"),
    )?;
    writeln!(
        out,
        "Rounding: BTC {} to {} places, USDT {} to {} places",
        setting("btc_rounding"),
        settings["btc_decimal_places"],
        setting("usdt_rounding"),
        settings["usdt_decimal_places"],
    )?;

    let events = array(&trace["events"])?;
    let by_id = events
        .iter()
        .map(|event| Ok((event_id(&event["id"])?, event)))
        .collect::<io::Result<BTreeMap<_, _>>>()?;
    let mut previous_time = None;
    for event in events {
        let time = string(&event["time"]);
        if previous_time != Some(time) {
            writeln!(out, "\n{time}")?;
            previous_time = Some(time);
        }
        let portfolio = event["portfolio"].as_str().unwrap_or("market");
        write!(out, "  #{:<2} [{portfolio}] ", event_id(&event["id"])?)?;
        render_event(out, event, &by_id)?;
    }

    writeln!(out, "\nFinal valuation")?;
    for portfolio in array(&trace["portfolios"])? {
        render_summary(out, portfolio)?;
    }
    Ok(())
}

fn render_event(
    out: &mut impl Write,
    event: &Value,
    by_id: &BTreeMap<u64, &Value>,
) -> io::Result<()> {
    let field = |key: &str| string(&event[key]);
    let purchase = field("planned_purchase_id");
    let contribution = field("contribution_id");
    let credit = &event["contribution_event_id"];
    match field("kind") {
        "contribution_credited" => writeln!(
            out,
            "Contribution {contribution}: {} USDT | {purchase} budget {} USDT | posting #{}",
            field("amount"),
            field("purchase_budget"),
            event["posting_id"],
        ),
        "candle_closed" => writeln!(out, "Candle {} close {}", field("candle"), field("close")),
        "candle_opened" => writeln!(out, "Candle {} open {}", field("candle"), field("open")),
        "decision" => {
            write!(
                out,
                "{} {purchase} ({contribution} #{credit}, close #{}) | close {}",
                field("action"),
                event["candle_closed_id"],
                field("observed_close"),
            )?;
            if let Some(peak) = event["peak"].as_str() {
                write!(
                    out,
                    " | peak {peak} | drawdown {} (threshold {}) | trigger {}",
                    field("drawdown"),
                    field("threshold"),
                    field("trigger_price"),
                )?;
            }
            writeln!(out, " | {}", field("reason"))
        }
        "fill" => {
            let fee = linked_event(by_id, &event["fee_id"])?;
            let cash = linked_event(by_id, &fee["posting_id"])?;
            let btc = btc_posting(by_id, array(&event["posting_ids"])?)?;
            write!(
                out,
                "Fill {purchase} ({contribution} #{credit}, decision #{}, open #{}) at {}: {} BTC | cost {} USDT",
                event["decision_id"],
                event["candle_opened_id"],
                field("price"),
                field("quantity"),
                field("purchase_cost"),
            )?;
            writeln!(
                out,
                " | fee {} {} #{} | cash {} USDT | BTC {}",
                string(&fee["amount"]),
                string(&fee["currency"]),
                event["fee_id"],
                string(&cash["balance_after"]),
                string(&btc["balance_after"]),
            )
        }
        "fee" => writeln!(
            out,
            "Fee {} {} | fill #{} | posting #{}",
            field("amount"),
            field("currency"),
            event["fill_id"],
            event["posting_id"],
        ),
        "posting" => writeln!(
            out,
            "Posting {} {} | {} #{} | balance {} {}",
            field("amount"),
            field("asset"),
            field("cause"),
            event["cause_id"],
            field("balance_after"),
            field("asset"),
        ),
        "purchase_rejected" => {
            let reason = match field("reason") {
                "insufficient_funds" => "insufficient funds",
                "zero_quantity" => "quantity rounded to zero",
                reason => reason,
            };
            writeln!(
                out,
                "Rejected {purchase} ({contribution} #{credit}, decision #{}, open #{}): {reason} | required {} USDT, available {} USDT",
                event["decision_id"],
                event["candle_opened_id"],
                field("required"),
                field("available"),
            )
        }
        "purchase_unfilled" => writeln!(
            out,
            "{purchase} ({contribution} #{credit}, decision #{}) | {}",
            event["decision_id"],
            field("reason"),
        ),
        kind => Err(invalid_trace(format!("unknown event kind {kind:?}"))),
    }
}

fn render_summary(out: &mut impl Write, portfolio: &Value) -> io::Result<()> {
    let strategy = string(&portfolio["strategy"]);
    let summary = &portfolio["summary"];
    let field = |key: &str| string(&summary[key]);
    writeln!(
        out,
        "  [{strategy}] {} USDT cash + {} BTC x {} USDT/BTC = {} USDT equity",
        field("cash"),
        field("btc"),
        field("final_close_price"),
        field("equity"),
    )?;
    writeln!(
        out,
        "    Mark at {} | BTC value {} USDT | contributed {} USDT | fees {} USDT",
        field("final_close_time"),
        field("btc_value"),
        field("total_contributed"),
        field("total_fees"),
    )?;
    for purchase in array(&summary["planned_purchases"])? {
        write!(
            out,
            "    {} ({} #{}): ",
            string(&purchase["planned_purchase_id"]),
            string(&purchase["contribution_id"]),
            purchase["contribution_event_id"],
        )?;
        match string(&purchase["outcome"]) {
            "filled" => writeln!(
                out,
                "filled (decision #{}, fill #{})",
                purchase["decision_id"], purchase["fill_id"],
            )?,
            "rejected" => writeln!(
                out,
                "rejected (decision #{}, rejection #{})",
                purchase["decision_id"], purchase["rejection_id"],
            )?,
            "unfilled_at_end_of_replay" => writeln!(
                out,
                "unfilled at end of replay (decision #{}, event #{})",
                purchase["decision_id"], purchase["unfilled_id"],
            )?,
            "waiting_at_end_of_replay" => {
                write!(out, "waiting at end of replay")?;
                if let Some(id) = purchase["last_decision_id"].as_u64() {
                    write!(out, " (last decision #{id})")?;
                }
                writeln!(out)?;
            }
            outcome => {
                return Err(invalid_trace(format!(
                    "unknown purchase outcome {outcome:?}"
                )));
            }
        }
    }
    Ok(())
}

fn string(value: &Value) -> &str {
    value.as_str().unwrap_or_default()
}

fn array(value: &Value) -> io::Result<&[Value]> {
    value
        .as_array()
        .map(Vec::as_slice)
        .ok_or_else(|| invalid_trace("expected an array"))
}

fn event_id(value: &Value) -> io::Result<u64> {
    value
        .as_u64()
        .ok_or_else(|| invalid_trace("invalid event id"))
}

fn linked_event<'a>(by_id: &BTreeMap<u64, &'a Value>, id: &Value) -> io::Result<&'a Value> {
    by_id
        .get(&event_id(id)?)
        .copied()
        .ok_or_else(|| invalid_trace(format!("missing linked event #{id}")))
}

fn btc_posting<'a>(by_id: &BTreeMap<u64, &'a Value>, ids: &[Value]) -> io::Result<&'a Value> {
    for id in ids {
        let posting = linked_event(by_id, id)?;
        if posting["asset"] == "BTC" {
            return Ok(posting);
        }
    }
    Err(invalid_trace("fill is missing its BTC posting"))
}

fn invalid_trace(message: impl Into<String>) -> io::Error {
    io::Error::new(ErrorKind::InvalidData, message.into())
}
