//! Choose, start and name the strategies a backtest compares.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
};

use clap::Args;
use rust_decimal::Decimal;
use serde::Serialize;
use trellis_backtest::{
    BacktestError, BuiltinIdentity, Drawdown, DrawdownSettings, Scheduled, ScheduledSettings,
    Strategy, StrategyRun,
};

use crate::{
    decimal,
    python::{Identity, Provenance, Worker},
    read,
};

#[derive(Args)]
pub struct StrategyArgs {
    /// Python file, builtin:scheduled or builtin:drawdown. Repeat to compare several
    /// (default both built-ins). Python files run with your user privileges.
    #[arg(long, value_name = "STRATEGY")]
    strategy: Vec<PathBuf>,
    #[arg(help = "CPython 3.11+ executable (default python3)")]
    #[arg(long)]
    python: Option<PathBuf>,
    /// Pre-fee amount per built-in buy (default 100).
    #[arg(long, value_parser = decimal)]
    requested_notional_usdt: Option<Decimal>,
    /// Scheduled cadence in candles, starting at the first close (default 7).
    #[arg(long)]
    scheduled_every: Option<usize>,
    /// Drawdown trigger as a fraction below the running peak (default 0.10).
    #[arg(long, value_parser = decimal)]
    price_drawdown_threshold: Option<Decimal>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Choice<'a> {
    Scheduled,
    Drawdown,
    Python(&'a Path),
}

impl<'a> Choice<'a> {
    fn new(value: &'a Path) -> Result<Self, String> {
        match value
            .to_str()
            .and_then(|text| text.strip_prefix("builtin:"))
        {
            None => Ok(Self::Python(value)),
            Some("scheduled") => Ok(Self::Scheduled),
            Some("drawdown") => Ok(Self::Drawdown),
            Some(name) => Err(format!(
                "unknown built-in strategy {name:?}, expected scheduled or drawdown"
            )),
        }
    }
}

impl StrategyArgs {
    /// Read the selection without opening a file. A setting that no selected
    /// strategy uses is an error, because it would silently change nothing.
    pub fn choices(&self) -> Result<Vec<Choice<'_>>, String> {
        let choices = if self.strategy.is_empty() {
            vec![Choice::Scheduled, Choice::Drawdown]
        } else {
            self.strategy
                .iter()
                .map(|value| Choice::new(value))
                .collect::<Result<_, _>>()?
        };
        let scheduled = choices.contains(&Choice::Scheduled);
        let drawdown = choices.contains(&Choice::Drawdown);
        let python = choices
            .iter()
            .any(|choice| matches!(choice, Choice::Python(_)));
        for (flag, given, used, user) in [
            ("--python", self.python.is_some(), python, "a Python file"),
            (
                "--requested-notional-usdt",
                self.requested_notional_usdt.is_some(),
                scheduled || drawdown,
                "a built-in strategy",
            ),
            (
                "--scheduled-every",
                self.scheduled_every.is_some(),
                scheduled,
                "builtin:scheduled",
            ),
            (
                "--price-drawdown-threshold",
                self.price_drawdown_threshold.is_some(),
                drawdown,
                "builtin:drawdown",
            ),
        ] {
            if given && !used {
                return Err(format!("{flag} applies only when comparing {user}"));
            }
        }
        Ok(choices)
    }

    /// Start every strategy. Portfolios take their strategy's ID, numbered when
    /// several strategies share it.
    pub fn load(&self, choices: &[Choice<'_>]) -> Result<Vec<Entry>, String> {
        let mut entries = choices
            .iter()
            .map(|choice| self.start(*choice))
            .collect::<Result<Vec<_>, _>>()?;
        let mut shared = BTreeMap::<_, usize>::new();
        for entry in &entries {
            let count = shared.entry(entry.metadata.id.clone()).or_default();
            *count = count.saturating_add(1);
        }
        shared.retain(|_, count| *count > 1);
        // Number from the last entry down, reusing each count as the next number.
        for entry in entries.iter_mut().rev() {
            if let Some(number) = shared.get_mut(&entry.metadata.id) {
                entry.metadata.portfolio = format!("{}#{number}", entry.metadata.id);
                *number = number.saturating_sub(1);
            }
        }
        check_names(&entries)?;
        Ok(entries)
    }

    fn start(&self, choice: Choice<'_>) -> Result<Entry, String> {
        let requested_notional_usdt = self.requested_notional_usdt.unwrap_or(Decimal::ONE_HUNDRED);
        let invalid = |error: BacktestError| error.to_string();
        match choice {
            Choice::Scheduled => {
                let settings = ScheduledSettings {
                    requested_notional_usdt,
                    scheduled_every: self.scheduled_every.unwrap_or(7),
                };
                let strategy = Scheduled::new(settings).map_err(invalid)?;
                Ok(Entry::new(
                    Scheduled::IDENTITY.into(),
                    Details::Scheduled { settings },
                    Runner::Builtin(Box::new(strategy)),
                ))
            }
            Choice::Drawdown => {
                let settings = DrawdownSettings {
                    requested_notional_usdt,
                    price_drawdown_threshold: self
                        .price_drawdown_threshold
                        .unwrap_or(Decimal::new(10, 2)),
                };
                let strategy = Drawdown::new(settings).map_err(invalid)?;
                Ok(Entry::new(
                    Drawdown::IDENTITY.into(),
                    Details::Drawdown { settings },
                    Runner::Builtin(Box::new(strategy)),
                ))
            }
            Choice::Python(path) => {
                let python = self.python.as_deref().unwrap_or(Path::new("python3"));
                let (worker, identity, provenance) = Worker::start(python, &read(path)?)
                    .map_err(|error| format!("{}: {error}", path.display()))?;
                Ok(Entry::new(
                    identity,
                    Details::Python(provenance),
                    Runner::Python(worker),
                ))
            }
        }
    }
}

/// An author can choose an ID that looks like a numbered one.
fn check_names(entries: &[Entry]) -> Result<(), String> {
    let mut ids = BTreeMap::new();
    for Entry { metadata, .. } in entries {
        if let Some(other) = ids.insert(&metadata.portfolio, &metadata.id) {
            return Err(format!(
                "strategy IDs {other:?} and {:?} both need the portfolio name {:?}, change one STRATEGY_ID",
                metadata.id, metadata.portfolio
            ));
        }
    }
    Ok(())
}

impl From<BuiltinIdentity> for Identity {
    fn from(builtin: BuiltinIdentity) -> Self {
        Self {
            id: builtin.id.into(),
            version: builtin.version.into(),
        }
    }
}

/// How the result describes one strategy. `portfolio` is its name in the trace.
#[derive(Serialize)]
pub struct StrategyMetadata {
    pub portfolio: String,
    pub id: String,
    pub version: String,
    #[serde(flatten)]
    pub details: Details,
}

#[derive(Serialize)]
#[serde(untagged)]
pub enum Details {
    Scheduled { settings: ScheduledSettings },
    Drawdown { settings: DrawdownSettings },
    Python(Provenance),
}

/// A started strategy, ready to run.
pub struct Entry {
    metadata: StrategyMetadata,
    runner: Runner,
}

enum Runner {
    Builtin(Box<dyn Strategy>),
    Python(Worker),
}

impl Entry {
    fn new(identity: Identity, details: Details, runner: Runner) -> Self {
        Self {
            metadata: StrategyMetadata {
                portfolio: identity.id.clone(),
                id: identity.id,
                version: identity.version,
                details,
            },
            runner,
        }
    }

    pub fn as_run(&mut self) -> StrategyRun<'_> {
        StrategyRun {
            portfolio: &self.metadata.portfolio,
            strategy: match &mut self.runner {
                Runner::Builtin(strategy) => strategy.as_mut(),
                Runner::Python(worker) => worker,
            },
        }
    }

    /// Stop the strategy. A result counts only if every worker shuts down cleanly.
    pub fn finish(self) -> Result<StrategyMetadata, String> {
        if let Runner::Python(worker) = self.runner {
            worker
                .finish()
                .map_err(|error| format!("strategy {:?}: {error}", self.metadata.portfolio))?;
        }
        Ok(self.metadata)
    }
}
