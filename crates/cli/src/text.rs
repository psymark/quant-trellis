//! Render the typed replay result for the terminal.

use std::{
    collections::BTreeMap,
    io::{self, Write},
};

use chrono::SecondsFormat;
use rust_decimal::Decimal;
use trellis_replay::{
    Asset, DecisionAction, EventId, EventKind, PortfolioResult, Posting, PostingCause,
    PurchaseOutcome, RejectionReason, ReplayResult, StrategyId, format_eight_places,
};

type EventsById<'a> = BTreeMap<usize, &'a EventKind>;

pub fn render(out: &mut impl Write, trace: &ReplayResult) -> io::Result<()> {
    let settings = &trace.settings;
    writeln!(out, "{} offline replay", trace.instrument)?;
    writeln!(out, "Candles: {} ({})", trace.candle_label, trace.source)?;
    writeln!(out, "Contributions: {}", trace.contribution_label)?;
    writeln!(
        out,
        "Fee rate {} ({}) | drawdown threshold {} | fills at {}",
        settings.fee_rate,
        asset_name(settings.fee_currency),
        settings.drawdown_threshold,
        settings.fill_timing,
    )?;
    writeln!(
        out,
        "Rounding: BTC {} to {} places, USDT {} to {} places",
        settings.btc_rounding,
        settings.btc_decimal_places,
        settings.usdt_rounding,
        settings.usdt_decimal_places,
    )?;
    writeln!(out, "Sizing: {}", settings.sizing)?;
    writeln!(out, "Fee basis: {}", settings.fee_basis)?;
    writeln!(out, "Drawdown peak: {}", settings.drawdown_peak)?;
    writeln!(out, "Valuation price: {}", settings.valuation_price)?;

    let by_id = trace
        .events
        .iter()
        .map(|event| (event.id.0, &event.kind))
        .collect::<EventsById<'_>>();
    let mut previous_time = None;
    for event in &trace.events {
        if previous_time != Some(event.time) {
            let time = event.time.to_rfc3339_opts(SecondsFormat::AutoSi, true);
            writeln!(out, "\n{time}")?;
            previous_time = Some(event.time);
        }
        let portfolio = event.portfolio.map_or("market", strategy_name);
        write!(out, "  #{:<2} [{portfolio}] ", event.id.0)?;
        render_event(out, &event.kind, &by_id)?;
    }

    writeln!(out, "\nFinal valuation")?;
    for portfolio in &trace.portfolios {
        render_summary(out, portfolio)?;
    }
    Ok(())
}

#[allow(
    clippy::too_many_lines,
    reason = "one flat arm per event kind reads best as a single exhaustive match"
)]
fn render_event(out: &mut impl Write, event: &EventKind, by_id: &EventsById<'_>) -> io::Result<()> {
    match event {
        EventKind::ContributionCredited {
            contribution_id,
            planned_purchase_id,
            amount,
            purchase_budget,
            posting_id: EventId(posting_id),
        } => writeln!(
            out,
            "Contribution {contribution_id}: {} USDT | {planned_purchase_id} budget {} USDT | posting #{posting_id}",
            eight_places(amount)?,
            eight_places(purchase_budget)?,
        ),
        EventKind::CandleClosed { candle, close } => writeln!(out, "Candle {candle} close {close}"),
        EventKind::CandleOpened { candle, open } => writeln!(out, "Candle {candle} open {open}"),
        EventKind::Decision {
            purchase,
            candle_closed_id: EventId(close_id),
            action,
            observed_close,
            reason,
            drawdown,
        } => {
            let action = match action {
                DecisionAction::Buy => "buy",
                DecisionAction::Wait => "wait",
            };
            write!(
                out,
                "{action} {} ({} #{}, close #{close_id}) | close {observed_close}",
                purchase.planned_purchase_id,
                purchase.contribution_id,
                purchase.contribution_event_id.0,
            )?;
            if let Some(observation) = drawdown {
                write!(
                    out,
                    " | peak {} | drawdown {} (threshold {}) | trigger {}",
                    observation.peak,
                    eight_places(&observation.drawdown)?,
                    observation.threshold,
                    observation.trigger_price,
                )?;
            }
            writeln!(out, " | {reason}")
        }
        EventKind::Fill {
            purchase,
            decision_id: EventId(decision_id),
            candle_opened_id: EventId(open_id),
            price,
            quantity,
            purchase_cost,
            fee_id: EventId(fee_id),
            posting_ids,
        } => {
            let Some(EventKind::Fee {
                amount,
                currency,
                posting_id,
                ..
            }) = by_id.get(fee_id)
            else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    format!("missing fee #{fee_id}"),
                ));
            };
            let cash = linked_posting(by_id, *posting_id)?;
            let btc = btc_posting(by_id, posting_ids)?;
            write!(
                out,
                "Fill {} ({} #{}, decision #{decision_id}, open #{open_id}) at {price}: {} BTC | cost {} USDT",
                purchase.planned_purchase_id,
                purchase.contribution_id,
                purchase.contribution_event_id.0,
                eight_places(quantity)?,
                eight_places(purchase_cost)?,
            )?;
            writeln!(
                out,
                " | fee {} {} #{fee_id} | cash {} USDT | BTC {}",
                eight_places(amount)?,
                asset_name(*currency),
                eight_places(&cash.balance_after)?,
                eight_places(&btc.balance_after)?,
            )
        }
        EventKind::Fee {
            fill_id: EventId(fill_id),
            posting_id: EventId(posting_id),
            amount,
            currency,
        } => writeln!(
            out,
            "Fee {} {} | fill #{fill_id} | posting #{posting_id}",
            eight_places(amount)?,
            asset_name(*currency),
        ),
        EventKind::Posting { posting } => {
            let asset = asset_name(posting.asset);
            let (cause, EventId(cause_id)) = match posting.cause {
                PostingCause::Contribution(id) => ("contribution", id),
                PostingCause::Fill(id) => ("fill", id),
                PostingCause::Fee(id) => ("fee", id),
            };
            writeln!(
                out,
                "Posting {} {asset} | {cause} #{cause_id} | balance {} {asset}",
                eight_places(&posting.amount)?,
                eight_places(&posting.balance_after)?,
            )
        }
        EventKind::PurchaseRejected {
            purchase,
            decision_id: EventId(decision_id),
            candle_opened_id: EventId(open_id),
            reason,
            quantity,
            purchase_cost,
            fee,
            required,
            available,
        } => {
            let reason = match reason {
                RejectionReason::InsufficientFunds => "insufficient funds",
                RejectionReason::ZeroQuantity => "quantity rounded to zero",
            };
            writeln!(
                out,
                "Rejected {} ({} #{}, decision #{decision_id}, open #{open_id}): {reason} | attempted {} BTC, cost {} USDT, fee {} USDT | required {} USDT, available {} USDT",
                purchase.planned_purchase_id,
                purchase.contribution_id,
                purchase.contribution_event_id.0,
                eight_places(quantity)?,
                eight_places(purchase_cost)?,
                eight_places(fee)?,
                eight_places(required)?,
                eight_places(available)?,
            )
        }
        EventKind::PurchaseUnfilled {
            purchase,
            decision_id: EventId(decision_id),
            reason,
        } => writeln!(
            out,
            "{} ({} #{}, decision #{decision_id}) | {reason}",
            purchase.planned_purchase_id,
            purchase.contribution_id,
            purchase.contribution_event_id.0,
        ),
    }
}

fn render_summary(out: &mut impl Write, portfolio: &PortfolioResult) -> io::Result<()> {
    let strategy = strategy_name(portfolio.strategy);
    let summary = &portfolio.summary;
    writeln!(
        out,
        "  [{strategy}] {} USDT cash + {} BTC x {} USDT/BTC = {} USDT equity",
        eight_places(&summary.cash)?,
        eight_places(&summary.btc)?,
        summary.final_close_price,
        eight_places(&summary.equity)?,
    )?;
    writeln!(
        out,
        "    Mark at {} | BTC value {} USDT | contributed {} USDT | fees {} USDT",
        summary
            .final_close_time
            .to_rfc3339_opts(SecondsFormat::AutoSi, true),
        eight_places(&summary.btc_value)?,
        eight_places(&summary.total_contributed)?,
        eight_places(&summary.total_fees)?,
    )?;
    for purchase in &summary.planned_purchases {
        let links = &purchase.links;
        write!(
            out,
            "    {} ({} #{}): ",
            links.planned_purchase_id, links.contribution_id, links.contribution_event_id.0,
        )?;
        match purchase.outcome {
            PurchaseOutcome::Filled {
                decision_id: EventId(decision_id),
                fill_id: EventId(fill_id),
            } => writeln!(out, "filled (decision #{decision_id}, fill #{fill_id})")?,
            PurchaseOutcome::Rejected {
                decision_id: EventId(decision_id),
                rejection_id: EventId(rejection_id),
            } => writeln!(
                out,
                "rejected (decision #{decision_id}, rejection #{rejection_id})"
            )?,
            PurchaseOutcome::UnfilledAtEndOfReplay {
                decision_id: EventId(decision_id),
                unfilled_id: EventId(unfilled_id),
            } => writeln!(
                out,
                "unfilled at end of replay (decision #{decision_id}, event #{unfilled_id})"
            )?,
            PurchaseOutcome::WaitingAtEndOfReplay { last_decision_id } => {
                write!(out, "waiting at end of replay")?;
                if let Some(EventId(id)) = last_decision_id {
                    write!(out, " (last decision #{id})")?;
                }
                writeln!(out)?;
            }
        }
    }
    Ok(())
}

fn strategy_name(strategy: StrategyId) -> &'static str {
    match strategy {
        StrategyId::Scheduled => "scheduled",
        StrategyId::Drawdown => "drawdown",
    }
}

fn asset_name(asset: Asset) -> &'static str {
    match asset {
        Asset::Usdt => "USDT",
        Asset::Btc => "BTC",
    }
}

fn linked_posting<'a>(by_id: &EventsById<'a>, EventId(id): EventId) -> io::Result<&'a Posting> {
    let Some(EventKind::Posting { posting }) = by_id.get(&id) else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("missing posting #{id}"),
        ));
    };
    Ok(posting)
}

fn btc_posting<'a>(by_id: &EventsById<'a>, ids: &[EventId; 3]) -> io::Result<&'a Posting> {
    for &id in ids {
        let posting = linked_posting(by_id, id)?;
        if posting.asset == Asset::Btc {
            return Ok(posting);
        }
    }
    Err(io::Error::new(
        io::ErrorKind::InvalidData,
        "fill is missing its BTC posting",
    ))
}

fn eight_places(value: &Decimal) -> io::Result<String> {
    format_eight_places(*value).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("cannot format {value} exactly at 8 decimal places"),
        )
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_inexact_display_as_an_io_error() {
        let error = eight_places(&Decimal::new(1, 9)).unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::InvalidData);
    }
}
