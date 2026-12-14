//! Render typed events in trace order, keeping the JSON field names and IDs.
use std::{
    borrow::Cow,
    io::{self, Write},
};

use rust_decimal::Decimal;
use trellis_replay::{Decision, EventId, EventKind, PortfolioSummary, format_eight_places};

use crate::{Report, StrategyMetadata};

pub fn render(out: &mut impl Write, report: &Report) -> io::Result<()> {
    writeln!(
        out,
        "{} | {} | next-open fills",
        report.instrument, report.schema
    )?;
    let fee = report.settings.fee_rate;
    if let Some(settings) = report.settings.builtins {
        writeln!(
            out,
            "Settings buy_budget_usdt={} drawdown_threshold={} fee_rate={fee} scheduled_every={}",
            settings.buy_budget_usdt, settings.drawdown_threshold, settings.scheduled_every
        )?;
    } else {
        writeln!(out, "Settings fee_rate={fee}")?;
    }
    for strategy in &report.strategies {
        let (id, version) = match strategy {
            StrategyMetadata::Builtin(info) => (info.id, info.version),
            StrategyMetadata::Python(info) => (info.id.as_str(), info.version.as_str()),
        };
        writeln!(out, "Strategy {} v{version}", serde_json::to_string(id)?)?;
    }
    writeln!(out)?;
    for event in &report.trace.events {
        write!(out, "{} {}  ", event.id, event.time)?;
        if let Some(id) = &event.portfolio {
            serde_json::to_writer(&mut *out, id)?;
            write!(out, " ")?;
        }
        write_event(out, &event.kind)?;
    }
    writeln!(out, "\nFinal balances")?;
    for portfolio in &report.trace.portfolios {
        serde_json::to_writer(&mut *out, &portfolio.strategy_id)?;
        write_summary(out, &portfolio.summary)?;
    }
    Ok(())
}

fn amount(value: Decimal) -> io::Result<String> {
    format_eight_places(value).ok_or_else(|| io::Error::other("inexact posting amount"))
}

// Keep labels, deposit IDs and strategy reasons on one line even with control characters.
fn field(value: &str) -> io::Result<Cow<'_, str>> {
    if !value.is_empty()
        && value
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
    {
        Ok(Cow::Borrowed(value))
    } else {
        Ok(Cow::Owned(serde_json::to_string(value)?))
    }
}

fn write_summary(out: &mut impl Write, summary: &PortfolioSummary) -> io::Result<()> {
    writeln!(
        out,
        " btc={} btc_value_usdt={} cash_usdt={} equity_usdt={} total_deposited_usdt={} total_fees_usdt={}",
        amount(summary.btc)?,
        amount(summary.btc_value_usdt)?,
        amount(summary.cash_usdt)?,
        amount(summary.equity_usdt)?,
        amount(summary.total_deposited_usdt)?,
        amount(summary.total_fees_usdt)?
    )
}

fn write_decision(out: &mut impl Write, close: EventId, decision: &Decision) -> io::Result<()> {
    match decision {
        Decision::Buy {
            notional_usdt,
            reason,
        } => writeln!(
            out,
            "decision action=buy candle_close_id={close} notional_usdt={notional_usdt} reason={}",
            field(reason)?
        ),
        Decision::Sell {
            quantity_btc,
            reason,
        } => writeln!(
            out,
            "decision action=sell candle_close_id={close} quantity_btc={quantity_btc} reason={}",
            field(reason)?
        ),
        Decision::Hold { reason } => writeln!(
            out,
            "decision action=hold candle_close_id={close} reason={}",
            field(reason)?
        ),
    }
}

fn write_event(out: &mut impl Write, kind: &EventKind) -> io::Result<()> {
    match kind {
        EventKind::CandleOpen {
            candle_index,
            candle,
            open,
        } => writeln!(
            out,
            "candle_open candle={} candle_index={candle_index} open={open}",
            field(candle)?
        ),
        EventKind::CandleClose {
            candle_index,
            candle,
            open_time,
            open,
            high,
            low,
            close,
            volume,
        } => writeln!(
            out,
            "candle_close candle={} candle_index={candle_index} close={close} \
             high={high} low={low} open={open} \
             open_time=\"{open_time}\" volume={volume}",
            field(candle)?
        ),
        EventKind::Deposit {
            deposit_id,
            amount: credit,
            posting_id,
        } => writeln!(
            out,
            "deposit amount={} deposit_id={} posting_id={posting_id}",
            amount(*credit)?,
            field(deposit_id)?,
        ),
        EventKind::Decision {
            candle_close_id,
            decision,
        } => write_decision(out, *candle_close_id, decision),
        EventKind::Fill {
            decision_id,
            candle_open_id,
            side,
            price,
            quantity_btc,
            gross_usdt,
            fee_id,
            gross_posting_id,
            btc_posting_id,
        } => writeln!(
            out,
            "fill btc_posting_id={btc_posting_id} candle_open_id={candle_open_id} \
             decision_id={decision_id} fee_id={fee_id} gross_posting_id={gross_posting_id} \
             gross_usdt={} price={price} quantity_btc={} side={side}",
            amount(*gross_usdt)?,
            amount(*quantity_btc)?
        ),
        EventKind::Rejection {
            decision_id,
            candle_open_id,
            side,
            reason,
            price,
            quantity_btc,
            gross_usdt,
            fee_usdt,
            asset,
            required,
            available,
        } => writeln!(
            out,
            "rejection asset={asset} available={} candle_open_id={candle_open_id} decision_id={decision_id} fee_usdt={} \
             gross_usdt={} price={price} quantity_btc={} \
             reason={reason} required={} side={side}",
            amount(*available)?,
            amount(*fee_usdt)?,
            amount(*gross_usdt)?,
            amount(*quantity_btc)?,
            amount(*required)?
        ),
        EventKind::Unfilled { decision_id, side } => {
            writeln!(out, "unfilled decision_id={decision_id} side={side}")
        }
        EventKind::Fee {
            fill_id,
            posting_id,
            amount: fee,
            currency,
        } => writeln!(
            out,
            "fee amount={} currency={currency} fill_id={fill_id} posting_id={posting_id}",
            amount(*fee)?,
        ),
        EventKind::Posting { posting } => write_posting(out, posting),
    }
}

fn write_posting(out: &mut impl Write, posting: &trellis_replay::Posting) -> io::Result<()> {
    writeln!(
        out,
        "posting amount={} asset={} balance_after={} cause_id={}",
        amount(posting.amount)?,
        posting.asset,
        amount(posting.balance_after)?,
        posting.cause_id
    )
}
