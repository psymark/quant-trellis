//! Merge the contribution schedule with candle events in the order that
//! the crate documentation states, and keep each portfolio's state.

use std::{error::Error, fmt};

use jiff::Timestamp;
use rust_decimal::Decimal;

use crate::{
    Candle, CandleFile, Contribution, ContributionFile,
    arithmetic::{POSTING_PLACES, add_postings, check_posting_precision, round_usdt},
    execution::{FillAttempt, Trade, attempt_fill},
    ledger::Ledger,
    result::{
        Asset, DecisionAction, Event, EventId, EventKind, PlannedPurchaseSummary, PortfolioResult,
        PortfolioSummary, PostingCause, PurchaseLinks, PurchaseOutcome, RejectionReason,
        ReplayResult, ResultSettings, StrategyId,
    },
    strategy::{Drawdown, Scheduled, Strategy},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplaySettings {
    pub fee_rate: Decimal,
    pub drawdown_threshold: Decimal,
}

impl Default for ReplaySettings {
    fn default() -> Self {
        Self {
            fee_rate: Decimal::new(1, 2),
            drawdown_threshold: Decimal::new(10, 2),
        }
    }
}

impl ReplaySettings {
    fn validate(&self) -> Result<(), ReplayError> {
        for (field, value) in [
            ("fee_rate", self.fee_rate),
            ("drawdown_threshold", self.drawdown_threshold),
        ] {
            check_posting_precision(field, value).map_err(ReplayError::InvalidInput)?;
        }
        if self.fee_rate < Decimal::ZERO {
            return Err(ReplayError::InvalidInput(
                "fee_rate must be non-negative".into(),
            ));
        }
        if !(Decimal::ZERO..=Decimal::ONE).contains(&self.drawdown_threshold) {
            return Err(ReplayError::InvalidInput(
                "drawdown_threshold must be between zero and one".into(),
            ));
        }
        Ok(())
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum ReplayError {
    InvalidInput(String),
    Arithmetic(&'static str),
    /// The engine broke one of its own invariants. This is a bug.
    Internal(&'static str),
}

impl fmt::Display for ReplayError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidInput(message) => formatter.write_str(message),
            Self::Arithmetic(operation) => {
                write!(formatter, "decimal arithmetic failed while {operation}")
            }
            Self::Internal(invariant) => write!(formatter, "internal replay error: {invariant}"),
        }
    }
}

impl Error for ReplayError {}

/// Validate the input files and replay both portfolios over their shared candles.
pub fn replay(
    market: &CandleFile,
    schedule: &ContributionFile,
    settings: ReplaySettings,
) -> Result<ReplayResult, ReplayError> {
    let final_candle = market.validate()?;
    schedule.validate(final_candle.close_time)?;
    settings.validate()?;
    let contributions = schedule.credit_order();

    let mut portfolios = [
        Portfolio::new(Scheduled),
        Portfolio::new(Drawdown::new(settings.drawdown_threshold)),
    ];
    let mut trace = Trace::default();
    let mut remaining = contributions.as_slice();

    for (index, candle) in market.candles.iter().enumerate() {
        let name = candle.name(index);
        credit_through(
            candle.open_time,
            &mut remaining,
            &mut portfolios,
            &mut trace,
        )?;
        let open_id = trace.market(
            candle.open_time,
            EventKind::CandleOpened {
                candle: name.clone(),
                open: candle.open,
            },
        );
        for portfolio in &mut portfolios {
            portfolio.fill_at_open(candle, open_id, settings.fee_rate, &mut trace)?;
        }

        credit_through(
            candle.close_time,
            &mut remaining,
            &mut portfolios,
            &mut trace,
        )?;
        let close_id = trace.market(
            candle.close_time,
            EventKind::CandleClosed {
                candle: name,
                close: candle.close,
            },
        );
        let final_close = market.candles.len().checked_sub(1) == Some(index);
        for portfolio in &mut portfolios {
            portfolio.decide_at_close(candle, close_id, final_close, &mut trace)?;
        }
    }

    let [scheduled, drawdown] = portfolios;
    Ok(ReplayResult {
        schema: "quant-trellis.replay.v1",
        candle_label: market.label.clone(),
        contribution_label: schedule.label.clone(),
        source: market.source.clone(),
        instrument: market.instrument.clone(),
        settings: ResultSettings {
            fee_rate: settings.fee_rate,
            fee_currency: Asset::Usdt,
            drawdown_threshold: settings.drawdown_threshold,
            btc_decimal_places: POSTING_PLACES,
            btc_rounding: "down",
            usdt_decimal_places: POSTING_PLACES,
            usdt_rounding: "half up",
            fill_timing: "next candle open",
            sizing: "floor(purchase_budget / open) to 8 BTC places",
            fee_basis: "fee_rate x rounded purchase_cost",
            drawdown_peak: "highest close since replay start, including the current close",
            valuation_price: "final candle close",
        },
        portfolios: [
            scheduled.into_result(final_candle)?,
            drawdown.into_result(final_candle)?,
        ],
        events: trace.events,
    })
}

fn credit_through(
    time: Timestamp,
    remaining: &mut &[&Contribution],
    portfolios: &mut [Portfolio; 2],
    trace: &mut Trace,
) -> Result<(), ReplayError> {
    while let Some(first) = remaining.first().filter(|first| first.time <= time) {
        let same_time = remaining.partition_point(|entry| entry.time == first.time);
        let (due, later) = remaining.split_at(same_time);
        for portfolio in &mut *portfolios {
            for contribution in due {
                portfolio.credit(contribution, trace)?;
            }
        }
        *remaining = later;
    }
    Ok(())
}

/// The one planned purchase that each contribution creates in a portfolio.
struct PlannedPurchase {
    links: PurchaseLinks,
    budget: Decimal,
    state: PurchaseState,
}

enum PurchaseState {
    Waiting(Option<EventId>),
    BuyRequested(EventId),
    Finished(PurchaseOutcome),
}

impl PlannedPurchase {
    fn into_summary(self) -> PlannedPurchaseSummary {
        let outcome = match self.state {
            PurchaseState::Waiting(last_decision_id) => {
                PurchaseOutcome::WaitingAtEndOfReplay { last_decision_id }
            }
            PurchaseState::Finished(outcome) => outcome,
            PurchaseState::BuyRequested(_) => {
                unreachable!("the next open or final close resolves every buy request")
            }
        };
        PlannedPurchaseSummary {
            links: self.links,
            purchase_budget: self.budget,
            outcome,
        }
    }
}

/// A buy request meeting the next open, shared by its fill or rejection.
struct FillContext<'a> {
    portfolio: StrategyId,
    candle: &'a Candle,
    open_id: EventId,
    purchase: &'a PurchaseLinks,
    decision_id: EventId,
}

struct Portfolio {
    id: StrategyId,
    strategy: Box<dyn Strategy>,
    ledger: Ledger,
    purchases: Vec<PlannedPurchase>,
}

impl Portfolio {
    fn new(strategy: impl Strategy + 'static) -> Self {
        Self {
            id: strategy.id(),
            strategy: Box::new(strategy),
            ledger: Ledger::default(),
            purchases: Vec::new(),
        }
    }

    fn credit(
        &mut self,
        contribution: &Contribution,
        trace: &mut Trace,
    ) -> Result<(), ReplayError> {
        let portfolio = Some(self.id);
        let time = contribution.time;
        let [credit_id, posting_id] = trace.reserve();
        let amount = contribution.amount;
        let posting =
            self.ledger
                .post(Asset::Usdt, amount, PostingCause::Contribution(credit_id))?;
        let links = PurchaseLinks {
            planned_purchase_id: format!("purchase-{}", credit_id.0),
            contribution_id: contribution.id.clone(),
            contribution_event_id: credit_id,
        };
        trace.record_reserved(
            credit_id,
            time,
            portfolio,
            EventKind::ContributionCredited {
                contribution_id: links.contribution_id.clone(),
                planned_purchase_id: links.planned_purchase_id.clone(),
                amount,
                purchase_budget: contribution.purchase_budget,
                posting_id,
            },
        )?;
        trace.record_reserved(posting_id, time, portfolio, EventKind::Posting { posting })?;
        self.purchases.push(PlannedPurchase {
            links,
            budget: contribution.purchase_budget,
            state: PurchaseState::Waiting(None),
        });
        Ok(())
    }

    fn decide_at_close(
        &mut self,
        candle: &Candle,
        close_id: EventId,
        final_close: bool,
        trace: &mut Trace,
    ) -> Result<(), ReplayError> {
        let time = candle.close_time;
        self.strategy.observe_close(candle);
        let mut eligible = self
            .purchases
            .iter_mut()
            .filter(|purchase| matches!(purchase.state, PurchaseState::Waiting(_)))
            .peekable();
        if eligible.peek().is_none() {
            return Ok(());
        }

        let decision = self.strategy.decide(candle)?;
        for purchase in eligible {
            let decision_id = trace.portfolio(
                time,
                self.id,
                EventKind::Decision {
                    purchase: purchase.links.clone(),
                    candle_closed_id: close_id,
                    action: decision.action,
                    reason: decision.reason,
                    observed_close: candle.close,
                    drawdown: decision.drawdown,
                },
            );
            purchase.state = match decision.action {
                DecisionAction::Wait => PurchaseState::Waiting(Some(decision_id)),
                DecisionAction::Buy if final_close => {
                    let unfilled_id = trace.portfolio(
                        time,
                        self.id,
                        EventKind::PurchaseUnfilled {
                            purchase: purchase.links.clone(),
                            decision_id,
                            reason: "Unfilled at end of replay.",
                        },
                    );
                    PurchaseState::Finished(PurchaseOutcome::UnfilledAtEndOfReplay {
                        decision_id,
                        unfilled_id,
                    })
                }
                DecisionAction::Buy => PurchaseState::BuyRequested(decision_id),
            };
        }
        Ok(())
    }

    fn fill_at_open(
        &mut self,
        candle: &Candle,
        open_id: EventId,
        fee_rate: Decimal,
        trace: &mut Trace,
    ) -> Result<(), ReplayError> {
        for purchase in &mut self.purchases {
            let PurchaseState::BuyRequested(decision_id) = purchase.state else {
                continue;
            };
            let context = FillContext {
                portfolio: self.id,
                candle,
                open_id,
                purchase: &purchase.links,
                decision_id,
            };
            let available = self.ledger.cash;
            let outcome = match attempt_fill(purchase.budget, candle.open, available, fee_rate)? {
                FillAttempt::Filled(filled) => {
                    record_fill(&context, &filled, &mut self.ledger, trace)?
                }
                FillAttempt::Rejected {
                    reason,
                    trade,
                    required,
                } => record_rejection(&context, reason, &trade, required, available, trace),
            };
            purchase.state = PurchaseState::Finished(outcome);
        }
        Ok(())
    }

    fn into_result(self, final_candle: &Candle) -> Result<PortfolioResult, ReplayError> {
        let btc_value = round_usdt(self.ledger.btc, final_candle.close)
            .ok_or(ReplayError::Arithmetic("valuing BTC at the final close"))?;
        let equity = add_postings(self.ledger.cash, btc_value)
            .ok_or(ReplayError::Arithmetic("calculating final equity"))?;
        Ok(PortfolioResult {
            strategy: self.id,
            description: self.id.description(),
            summary: PortfolioSummary {
                cash: self.ledger.cash,
                btc: self.ledger.btc,
                final_close_price: final_candle.close,
                final_close_time: final_candle.close_time,
                btc_value,
                equity,
                total_contributed: self.ledger.total_contributed,
                total_fees: self.ledger.total_fees,
                planned_purchases: self
                    .purchases
                    .into_iter()
                    .map(PlannedPurchase::into_summary)
                    .collect(),
            },
        })
    }
}

/// Post the cost, BTC, and fee, then record the fill, its fee, and the
/// three postings.
fn record_fill(
    context: &FillContext<'_>,
    filled: &Trade,
    ledger: &mut Ledger,
    trace: &mut Trace,
) -> Result<PurchaseOutcome, ReplayError> {
    let [
        fill_id,
        fee_id,
        cost_posting_id,
        btc_posting_id,
        fee_posting_id,
    ] = trace.reserve();
    let postings = [
        (
            cost_posting_id,
            ledger.post(Asset::Usdt, -filled.cost, PostingCause::Fill(fill_id))?,
        ),
        (
            btc_posting_id,
            ledger.post(Asset::Btc, filled.quantity, PostingCause::Fill(fill_id))?,
        ),
        (
            fee_posting_id,
            ledger.post(Asset::Usdt, -filled.fee, PostingCause::Fee(fee_id))?,
        ),
    ];
    let time = context.candle.open_time;
    let portfolio = Some(context.portfolio);
    trace.record_reserved(
        fill_id,
        time,
        portfolio,
        EventKind::Fill {
            purchase: context.purchase.clone(),
            decision_id: context.decision_id,
            candle_opened_id: context.open_id,
            price: context.candle.open,
            quantity: filled.quantity,
            purchase_cost: filled.cost,
            fee_id,
            posting_ids: [cost_posting_id, btc_posting_id, fee_posting_id],
        },
    )?;
    trace.record_reserved(
        fee_id,
        time,
        portfolio,
        EventKind::Fee {
            fill_id,
            posting_id: fee_posting_id,
            amount: filled.fee,
            currency: Asset::Usdt,
        },
    )?;
    for (posting_id, posting) in postings {
        trace.record_reserved(posting_id, time, portfolio, EventKind::Posting { posting })?;
    }
    Ok(PurchaseOutcome::Filled {
        decision_id: context.decision_id,
        fill_id,
    })
}

/// Record a final rejection with the attempted trade. It makes no postings.
fn record_rejection(
    context: &FillContext<'_>,
    reason: RejectionReason,
    attempted: &Trade,
    required: Decimal,
    available: Decimal,
    trace: &mut Trace,
) -> PurchaseOutcome {
    let rejection_id = trace.portfolio(
        context.candle.open_time,
        context.portfolio,
        EventKind::PurchaseRejected {
            purchase: context.purchase.clone(),
            decision_id: context.decision_id,
            candle_opened_id: context.open_id,
            reason,
            quantity: attempted.quantity,
            purchase_cost: attempted.cost,
            fee: attempted.fee,
            required,
            available,
        },
    );
    PurchaseOutcome::Rejected {
        decision_id: context.decision_id,
        rejection_id,
    }
}

/// The ordered event list. Each event ID is its one-based position.
#[derive(Default)]
struct Trace {
    events: Vec<Event>,
}

impl Trace {
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "a Vec holds at most isize::MAX events, so len + N + 1 fits in usize"
    )]
    fn upcoming<const N: usize>(&self) -> [EventId; N] {
        std::array::from_fn(|offset| EventId(self.events.len() + offset + 1))
    }

    /// Reserve IDs for a group of events that refer to one another before
    /// they are recorded. Record each with `record_reserved`, in ID order.
    fn reserve<const N: usize>(&self) -> [EventId; N] {
        self.upcoming()
    }

    fn market(&mut self, time: Timestamp, kind: EventKind) -> EventId {
        self.record(time, None, kind)
    }

    fn portfolio(&mut self, time: Timestamp, id: StrategyId, kind: EventKind) -> EventId {
        self.record(time, Some(id), kind)
    }

    fn record(
        &mut self,
        time: Timestamp,
        portfolio: Option<StrategyId>,
        kind: EventKind,
    ) -> EventId {
        let [id] = self.upcoming();
        self.events.push(Event {
            seq: id.0,
            id,
            time,
            portfolio,
            kind,
        });
        id
    }

    /// Record an event under an ID from `reserve`. Fails instead of letting
    /// the links in an out-of-order group point at the wrong events.
    fn record_reserved(
        &mut self,
        id: EventId,
        time: Timestamp,
        portfolio: Option<StrategyId>,
        kind: EventKind,
    ) -> Result<(), ReplayError> {
        if self.upcoming() != [id] {
            return Err(ReplayError::Internal(
                "a reserved event ID was recorded out of order",
            ));
        }
        self.record(time, portfolio, kind);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserved_ids_must_be_recorded_in_order() {
        let time = Timestamp::UNIX_EPOCH;
        let market = || EventKind::CandleOpened {
            candle: "A".into(),
            open: Decimal::ONE,
        };
        let mut trace = Trace::default();
        let [first, second] = trace.reserve();
        assert_eq!(
            trace.record_reserved(second, time, None, market()),
            Err(ReplayError::Internal(
                "a reserved event ID was recorded out of order"
            ))
        );
        assert_eq!(trace.record_reserved(first, time, None, market()), Ok(()));
        assert_eq!(trace.record_reserved(second, time, None, market()), Ok(()));
        assert_eq!(
            trace.record_reserved(second, time, None, market()),
            Err(ReplayError::Internal(
                "a reserved event ID was recorded out of order"
            ))
        );
        assert_eq!(trace.events.len(), 2);
    }
}
