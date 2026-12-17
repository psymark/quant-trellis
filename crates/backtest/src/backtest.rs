//! Merge deposits, market events, and strategy decisions in event time.

use std::{error::Error, fmt, sync::Arc};

use jiff::Timestamp;
use rust_decimal::Decimal;

use crate::{
    Candle, CandleFile, Context, Deposit, DepositFile, Outcome, Strategies,
    arithmetic::{add_exact, check_precision, round_usdt},
    execution::{FillAttempt, Order, Trade, attempt_fill},
    ledger::Ledger,
    result::{Asset, BacktestResult, Event, EventId, EventKind, PortfolioResult, PortfolioSummary},
    strategy::{Runner, to_order},
};

#[derive(Debug, PartialEq, Eq)]
pub enum BacktestError {
    InvalidCandles(String),
    InvalidDeposits(String),
    InvalidInput(String),
    Arithmetic(&'static str),
    /// The engine broke one of its own invariants.
    Internal(&'static str),
}

impl fmt::Display for BacktestError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCandles(message)
            | Self::InvalidDeposits(message)
            | Self::InvalidInput(message) => formatter.write_str(message),
            Self::Arithmetic(operation) => {
                write!(formatter, "decimal arithmetic failed while {operation}")
            }
            Self::Internal(invariant) => write!(formatter, "internal backtest error: {invariant}"),
        }
    }
}

impl Error for BacktestError {}

/// Validate the inputs and run each strategy over its own independent portfolio.
pub fn backtest(
    market: &CandleFile,
    schedule: &DepositFile,
    fee_rate: Decimal,
    strategies: Strategies<'_>,
) -> Result<BacktestResult, BacktestError> {
    BacktestInputs::new(market, schedule, fee_rate)?.run(strategies)
}

/// Validated, borrowed inputs can be reused across runs. The CLI constructs these
/// before starting a worker so invalid files never execute a strategy.
pub struct BacktestInputs<'a> {
    candles: &'a [Candle],
    final_candle: &'a Candle,
    deposits: Vec<&'a Deposit>,
    fee_rate: Decimal,
}

impl<'a> BacktestInputs<'a> {
    pub fn new(
        market: &'a CandleFile,
        schedule: &'a DepositFile,
        fee_rate: Decimal,
    ) -> Result<Self, BacktestError> {
        let final_candle = market.validate()?;
        schedule.validate(final_candle.close_time)?;
        check_precision("fee_rate", fee_rate).map_err(BacktestError::InvalidInput)?;
        if !(Decimal::ZERO..Decimal::ONE).contains(&fee_rate) {
            return Err(BacktestError::InvalidInput(
                "fee_rate must be non-negative and less than one".into(),
            ));
        }

        Ok(Self {
            candles: &market.candles,
            final_candle,
            deposits: schedule.credit_order(),
            fee_rate,
        })
    }

    pub fn run(&self, strategies: Strategies<'_>) -> Result<BacktestResult, BacktestError> {
        let fee_rate = self.fee_rate;
        let final_candle = self.final_candle;
        let mut portfolios: Vec<_> = Runner::new(strategies)?
            .into_iter()
            .map(Portfolio::new)
            .collect();
        let mut remaining = self.deposits.as_slice();
        let mut trace = Trace::default();

        for (index, candle) in self.candles.iter().enumerate() {
            credit_through(
                candle.open_time,
                &mut remaining,
                &mut portfolios,
                &mut trace,
            )?;
            let name = candle.name(index);
            let open_id = trace.record(
                candle.open_time,
                None,
                EventKind::CandleOpen {
                    candle_index: index,
                    candle: name.clone(),
                    open: candle.open,
                },
            );
            for portfolio in &mut portfolios {
                portfolio.fill_at_open(candle, open_id, fee_rate, &mut trace)?;
            }

            credit_through(
                candle.close_time,
                &mut remaining,
                &mut portfolios,
                &mut trace,
            )?;
            let close_id = trace.record(
                candle.close_time,
                None,
                EventKind::CandleClose {
                    candle_index: index,
                    candle: name,
                    open_time: candle.open_time,
                    open: candle.open,
                    high: candle.high,
                    low: candle.low,
                    close: candle.close,
                    volume: candle.volume,
                },
            );
            for portfolio in &mut portfolios {
                portfolio.decide_at_close(index, candle, close_id, fee_rate, &mut trace)?;
            }
        }

        for portfolio in &mut portfolios {
            portfolio.end(final_candle.close_time, &mut trace);
        }
        let portfolios = portfolios
            .into_iter()
            .map(|portfolio| portfolio.into_result(final_candle.close))
            .collect::<Result<_, _>>()?;
        Ok(BacktestResult {
            events: trace.events,
            portfolios,
        })
    }
}

fn credit_through(
    time: Timestamp,
    remaining: &mut &[&Deposit],
    portfolios: &mut [Portfolio<'_>],
    trace: &mut Trace,
) -> Result<(), BacktestError> {
    while let Some((deposit, later)) = remaining
        .split_first()
        .filter(|(entry, _)| entry.time <= time)
    {
        for portfolio in &mut *portfolios {
            portfolio.credit(deposit, trace)?;
        }
        *remaining = later;
    }
    Ok(())
}

struct Portfolio<'a> {
    id: Arc<str>,
    strategy: Runner<'a>,
    ledger: Ledger,
    pending: Option<(EventId, Order)>,
    previous_order: Option<Outcome>,
}

impl<'a> Portfolio<'a> {
    fn new(strategy: Runner<'a>) -> Self {
        Self {
            id: Arc::from(strategy.id()),
            strategy,
            ledger: Ledger::default(),
            pending: None,
            previous_order: None,
        }
    }

    fn credit(&mut self, deposit: &Deposit, trace: &mut Trace) -> Result<(), BacktestError> {
        let [deposit_id, ledger_entry_id] = trace.next_ids();
        let ledger_entry = self.ledger.deposit(deposit.amount, deposit_id)?;
        trace.record_group(
            deposit.time,
            &self.id,
            [
                EventKind::Deposit {
                    deposit_id: deposit.id.clone(),
                    amount: deposit.amount,
                    ledger_entry_id,
                },
                EventKind::LedgerEntry { ledger_entry },
            ],
        );
        Ok(())
    }

    fn decide_at_close(
        &mut self,
        candle_index: usize,
        candle: &Candle,
        candle_close_id: EventId,
        fee_rate: Decimal,
        trace: &mut Trace,
    ) -> Result<(), BacktestError> {
        let context = Context {
            candle_index,
            candle,
            portfolio: self.ledger.positions,
            fee_rate,
            previous_order: self.previous_order.as_ref(),
        };
        let decision = self.strategy.decide(&context)?;
        let id = &self.id;
        let order = to_order(&decision, id, &context)?;
        let decision_id = trace.record(
            candle.close_time,
            Some(id),
            EventKind::Decision {
                candle_close_id,
                decision,
            },
        );
        self.pending = order.map(|order| (decision_id, order));
        Ok(())
    }

    fn fill_at_open(
        &mut self,
        candle: &Candle,
        candle_open_id: EventId,
        fee_rate: Decimal,
        events: &mut Trace,
    ) -> Result<(), BacktestError> {
        let Some((decision_id, order)) = self.pending.take() else {
            self.previous_order = None;
            return Ok(());
        };
        let price = candle.open;
        let time = candle.open_time;
        self.previous_order = Some(
            match attempt_fill(order, price, self.ledger.positions, fee_rate)? {
                FillAttempt::Filled(trade) => {
                    self.record_fill(time, candle_open_id, decision_id, price, &trade, events)?
                }
                FillAttempt::Rejected {
                    trade,
                    reason,
                    asset,
                    required,
                    available,
                } => {
                    events.record(
                        time,
                        Some(&self.id),
                        EventKind::Rejection {
                            decision_id,
                            candle_open_id,
                            side: trade.side,
                            price,
                            reason,
                            asset,
                            required,
                            available,
                            quantity_btc: trade.quantity_btc,
                            gross_notional_usdt: trade.gross_notional_usdt,
                            fee_usdt: trade.fee_usdt,
                        },
                    );
                    Outcome::Rejected {
                        side: trade.side,
                        reason,
                    }
                }
            },
        );
        Ok(())
    }

    fn record_fill(
        &mut self,
        time: Timestamp,
        candle_open_id: EventId,
        decision_id: EventId,
        price: Decimal,
        trade: &Trade,
        events: &mut Trace,
    ) -> Result<Outcome, BacktestError> {
        let [
            fill_id,
            fee_id,
            usdt_ledger_entry_id,
            btc_ledger_entry_id,
            fee_ledger_entry_id,
        ] = events.next_ids();
        let [usdt_entry, btc_entry, fee_entry] = self.ledger.fill(trade, fill_id, fee_id)?;
        events.record_group(
            time,
            &self.id,
            [
                EventKind::Fill {
                    decision_id,
                    candle_open_id,
                    side: trade.side,
                    price,
                    quantity_btc: trade.quantity_btc,
                    gross_notional_usdt: trade.gross_notional_usdt,
                    fee_id,
                    usdt_ledger_entry_id,
                    btc_ledger_entry_id,
                },
                EventKind::Fee {
                    fill_id,
                    ledger_entry_id: fee_ledger_entry_id,
                    amount: trade.fee_usdt,
                    asset: Asset::Usdt,
                },
                EventKind::LedgerEntry {
                    ledger_entry: usdt_entry,
                },
                EventKind::LedgerEntry {
                    ledger_entry: btc_entry,
                },
                EventKind::LedgerEntry {
                    ledger_entry: fee_entry,
                },
            ],
        );
        Ok(Outcome::Filled {
            side: trade.side,
            price,
            quantity_btc: trade.quantity_btc,
            gross_notional_usdt: trade.gross_notional_usdt,
            fee_usdt: trade.fee_usdt,
        })
    }

    fn end(&mut self, time: Timestamp, trace: &mut Trace) {
        if let Some((decision_id, order)) = self.pending.take() {
            trace.record(
                time,
                Some(&self.id),
                EventKind::Unfilled {
                    decision_id,
                    side: order.side(),
                },
            );
        }
    }

    fn into_result(self, final_close: Decimal) -> Result<PortfolioResult, BacktestError> {
        let crate::Positions {
            position_usdt,
            position_btc,
        } = self.ledger.positions;
        let btc_position_value_usdt = round_usdt(position_btc, final_close)
            .ok_or(BacktestError::Arithmetic("valuing BTC at the final close"))?;
        let equity_usdt = add_exact(position_usdt, btc_position_value_usdt)
            .ok_or(BacktestError::Arithmetic("calculating final equity"))?;
        Ok(PortfolioResult {
            strategy_id: self.id.to_string(),
            summary: PortfolioSummary {
                position_usdt,
                position_btc,
                btc_position_value_usdt,
                equity_usdt,
                total_deposited_usdt: self.ledger.total_deposited_usdt,
                total_fees_usdt: self.ledger.total_fees_usdt,
            },
        })
    }
}

/// The ordered event list. Each event ID is its one-based position.
#[derive(Default)]
struct Trace {
    events: Vec<Event>,
}

impl Trace {
    /// Predict a group's IDs so its events can link to one another.
    #[allow(
        clippy::arithmetic_side_effects,
        reason = "a Vec holds at most isize::MAX events, and groups have at most five events"
    )]
    fn next_ids<const N: usize>(&self) -> [EventId; N] {
        std::array::from_fn(|offset| EventId(self.events.len() + offset + 1))
    }

    fn record(
        &mut self,
        time: Timestamp,
        portfolio: Option<&Arc<str>>,
        kind: EventKind,
    ) -> EventId {
        let [id] = self.next_ids();
        self.events.push(Event {
            id,
            time,
            portfolio: portfolio.cloned(),
            kind,
        });
        id
    }

    fn record_group<const N: usize>(
        &mut self,
        time: Timestamp,
        portfolio: &Arc<str>,
        kinds: [EventKind; N],
    ) {
        for kind in kinds {
            self.record(time, Some(portfolio), kind);
        }
    }
}
