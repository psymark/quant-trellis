//! Render the typed replay result for the terminal.

use std::io::{self, Write};

use rust_decimal::Decimal;
use trellis_replay::{
    Asset, DecisionAction, DecisionReason, EventId, EventKind, PortfolioResult, PostingCause,
    PurchaseOutcome, RejectionReason, ReplayResult, StrategyId, StrategyObservation,
    format_eight_places, format_timestamp,
};

pub fn render(out: &mut impl Write, trace: &ReplayResult) -> io::Result<()> {
    let settings = &trace.settings;
    let rules = &settings.rules;
    writeln!(out, "{} offline replay", trace.instrument)?;
    writeln!(out, "Candles: {} ({})", trace.candle_label, trace.source)?;
    writeln!(out, "Contributions: {}", trace.contribution_label)?;
    writeln!(
        out,
        "Fee rate {} ({}) | drawdown threshold {} | fills at {}",
        settings.fee_rate,
        asset_name(rules.fee_currency),
        settings.drawdown_threshold,
        rules.fill_timing,
    )?;
    writeln!(
        out,
        "Rounding: BTC {} to {} places, USDT {} to {} places",
        rules.btc_rounding,
        rules.btc_decimal_places,
        rules.usdt_rounding,
        rules.usdt_decimal_places,
    )?;
    writeln!(out, "Sizing: {}", rules.sizing)?;
    writeln!(out, "Fee basis: {}", rules.fee_basis)?;
    writeln!(out, "Drawdown peak: {}", rules.drawdown_peak)?;
    writeln!(out, "Valuation price: {}", rules.valuation_price)?;

    let mut previous_time = None;
    for event in &trace.events {
        if previous_time != Some(event.time) {
            let time = format_timestamp(event.time);
            writeln!(out, "\n{time}")?;
            previous_time = Some(event.time);
        }
        let portfolio = event.portfolio.map_or("market", strategy_name);
        write!(out, "  #{:<2} [{portfolio}] ", event.id.0)?;
        render_event(out, &event.kind)?;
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
fn render_event(out: &mut impl Write, event: &EventKind) -> io::Result<()> {
    match event {
        EventKind::ContributionCredited {
            contribution_id,
            amount,
            purchase_budget,
            posting_id: EventId(posting_id),
        } => writeln!(
            out,
            "Contribution {contribution_id}: {} USDT | budget {} USDT | posting #{posting_id}",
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
            observation,
        } => {
            let action = match action {
                DecisionAction::Buy => "buy",
                DecisionAction::Wait => "wait",
            };
            write!(
                out,
                "{action} {} (credit #{}, close #{close_id}) | close {observed_close}",
                purchase.contribution_id, purchase.contribution_event_id.0,
            )?;
            if let StrategyObservation::Drawdown(observation) = observation {
                write!(
                    out,
                    " | peak {} | drawdown {} (threshold {}) | trigger {}",
                    observation.peak,
                    eight_places(&observation.drawdown)?,
                    observation.threshold,
                    observation.trigger_price,
                )?;
            }
            writeln!(out, " | {}", reason_text(*reason))
        }
        EventKind::Fill {
            purchase,
            decision_id: EventId(decision_id),
            candle_opened_id: EventId(open_id),
            price,
            quantity,
            purchase_cost,
            fee_id: EventId(fee_id),
            ..
        } => writeln!(
            out,
            "Fill {} (credit #{}, decision #{decision_id}, open #{open_id}) at {price}: {} BTC | cost {} USDT | fee #{fee_id}",
            purchase.contribution_id,
            purchase.contribution_event_id.0,
            eight_places(quantity)?,
            eight_places(purchase_cost)?,
        ),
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
                "Rejected {} (credit #{}, decision #{decision_id}, open #{open_id}): {reason} | attempted {} BTC, cost {} USDT, fee {} USDT | required {} USDT, available {} USDT",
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
        } => writeln!(
            out,
            "Unfilled {} (credit #{}, decision #{decision_id}) at end of replay",
            purchase.contribution_id, purchase.contribution_event_id.0,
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
        format_timestamp(summary.final_close_time),
        eight_places(&summary.btc_value)?,
        eight_places(&summary.total_contributed)?,
        eight_places(&summary.total_fees)?,
    )?;
    for purchase in &summary.planned_purchases {
        let links = &purchase.links;
        write!(
            out,
            "    {} (credit #{}): ",
            links.contribution_id, links.contribution_event_id.0,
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

fn reason_text(reason: DecisionReason) -> &'static str {
    match reason {
        DecisionReason::FirstEligibleClose => {
            "This is the first eligible candle close for the scheduled purchase."
        }
        DecisionReason::AboveTrigger => "The close is above the drawdown trigger price.",
        DecisionReason::AtOrBelowTrigger => "The close is at or below the drawdown trigger price.",
    }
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
