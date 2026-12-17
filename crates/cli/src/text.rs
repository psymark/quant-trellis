//! Render typed events in trace order, keeping the JSON field names and IDs.
use std::{
    borrow::Cow,
    io::{self, Write},
};

use rust_decimal::Decimal;
use trellis_backtest::{Decision, EventId, EventKind, PortfolioSummary, format_eight_places};

use crate::{Report, StrategyMetadata};

pub fn render(out: &mut impl Write, report: &Report) -> io::Result<()> {
    writeln!(
        out,
        "{} | {} | next-open fills",
        report.trading_pair, report.schema
    )?;
    let fee = report.settings.fee_rate;
    if let Some(settings) = report.settings.builtins {
        writeln!(
            out,
            "Settings requested_notional_usdt={} price_drawdown_threshold={} fee_rate={fee} scheduled_every={}",
            settings.requested_notional_usdt,
            settings.price_drawdown_threshold,
            settings.scheduled_every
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
    writeln!(out, "\nFinal positions")?;
    for portfolio in &report.trace.portfolios {
        serde_json::to_writer(&mut *out, &portfolio.strategy_id)?;
        write_summary(out, &portfolio.summary)?;
    }
    Ok(())
}

fn amount(value: Decimal) -> io::Result<String> {
    format_eight_places(value).ok_or_else(|| io::Error::other("inexact ledger entry amount"))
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
        " position_btc={} btc_position_value_usdt={} position_usdt={} equity_usdt={} total_deposited_usdt={} total_fees_usdt={}",
        amount(summary.position_btc)?,
        amount(summary.btc_position_value_usdt)?,
        amount(summary.position_usdt)?,
        amount(summary.equity_usdt)?,
        amount(summary.total_deposited_usdt)?,
        amount(summary.total_fees_usdt)?
    )
}

fn write_decision(out: &mut impl Write, close: EventId, decision: &Decision) -> io::Result<()> {
    match decision {
        Decision::Buy {
            requested_notional_usdt,
            reason,
        } => writeln!(
            out,
            "decision action=buy candle_close_id={close} requested_notional_usdt={requested_notional_usdt} reason={}",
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
            ledger_entry_id,
        } => writeln!(
            out,
            "deposit amount={} deposit_id={} ledger_entry_id={ledger_entry_id}",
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
            gross_notional_usdt,
            fee_id,
            usdt_ledger_entry_id,
            btc_ledger_entry_id,
        } => writeln!(
            out,
            "fill btc_ledger_entry_id={btc_ledger_entry_id} candle_open_id={candle_open_id} \
             decision_id={decision_id} fee_id={fee_id} usdt_ledger_entry_id={usdt_ledger_entry_id} \
             gross_notional_usdt={} price={price} quantity_btc={} side={side}",
            amount(*gross_notional_usdt)?,
            amount(*quantity_btc)?
        ),
        EventKind::Rejection {
            decision_id,
            candle_open_id,
            side,
            reason,
            price,
            quantity_btc,
            gross_notional_usdt,
            fee_usdt,
            asset,
            required,
            available,
        } => writeln!(
            out,
            "rejection asset={asset} available={} candle_open_id={candle_open_id} decision_id={decision_id} fee_usdt={} \
             gross_notional_usdt={} price={price} quantity_btc={} \
             reason={reason} required={} side={side}",
            amount(*available)?,
            amount(*fee_usdt)?,
            amount(*gross_notional_usdt)?,
            amount(*quantity_btc)?,
            amount(*required)?
        ),
        EventKind::Unfilled { decision_id, side } => {
            writeln!(out, "unfilled decision_id={decision_id} side={side}")
        }
        EventKind::Fee {
            fill_id,
            ledger_entry_id,
            amount: fee,
            asset,
        } => writeln!(
            out,
            "fee amount={} asset={asset} fill_id={fill_id} ledger_entry_id={ledger_entry_id}",
            amount(*fee)?,
        ),
        EventKind::LedgerEntry { ledger_entry } => write_ledger_entry(out, ledger_entry),
    }
}

fn write_ledger_entry(
    out: &mut impl Write,
    ledger_entry: &trellis_backtest::LedgerEntry,
) -> io::Result<()> {
    writeln!(
        out,
        "ledger_entry amount={} asset={} position_after={} cause_id={}",
        amount(ledger_entry.amount)?,
        ledger_entry.asset,
        amount(ledger_entry.position_after)?,
        ledger_entry.cause_id
    )
}
