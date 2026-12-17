#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the CLI binary prints what the library returns"
)]

mod python;
mod text;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use rust_decimal::Decimal;
use serde::{Serialize, de::DeserializeOwned};
use trellis_backtest::{
    BUILTIN_STRATEGIES, BacktestError, BacktestInputs, BacktestResult, BuiltinIdentity, Builtins,
    CandleFile, DepositFile, Strategies, import_binance, read_decimal, sha256,
};

#[derive(Parser)]
#[command(about = "Backtest offline BTC/USDT strategies")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare two built-ins or run one trusted Python strategy.
    Backtest(BacktestArgs),
    /// Convert local market data to the backtest candle format.
    #[command(subcommand)]
    ImportCandles(Import),
}

#[derive(Subcommand)]
enum Import {
    /// Read a headerless BTCUSDT Spot kline archive CSV.
    BinanceSpot {
        #[arg(long)]
        csv: PathBuf,
        #[arg(long, value_parser = ["1m", "1h", "1d"])]
        interval: String,
        #[arg(long, value_parser = ["ms", "us"])]
        timestamp_unit: String,
    },
}

#[derive(Args)]
struct BacktestArgs {
    /// Local BTC/USDT OHLCV candle JSON.
    #[arg(long)]
    candles: PathBuf,
    /// Local USDT deposit JSON.
    #[arg(long)]
    deposits: PathBuf,
    /// Execute trusted local code with your user privileges.
    #[arg(long, conflicts_with_all = ["requested_notional_usdt", "scheduled_every", "price_drawdown_threshold"])]
    strategy: Option<PathBuf>,
    #[arg(help = "CPython 3.11+ executable (default python3)")]
    #[arg(long, requires = "strategy")]
    python: Option<PathBuf>,
    /// Fraction of gross notional charged on buys and sells, between 0 and 1 exclusive of 1.
    #[arg(long, default_value = "0.01", value_parser = decimal)]
    fee_rate: Decimal,
    /// Pre-fee amount per built-in buy (default 100).
    #[arg(long, value_parser = decimal)]
    requested_notional_usdt: Option<Decimal>,
    /// Built-in cadence in candles, starting at the first close (default 7).
    #[arg(long)]
    scheduled_every: Option<usize>,
    /// Fraction below the running peak (default 0.10).
    #[arg(long, value_parser = decimal)]
    price_drawdown_threshold: Option<Decimal>,
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
}

fn decimal(value: &str) -> Result<Decimal, String> {
    read_decimal(value, "argument", "value")
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
}

#[derive(Serialize)]
struct Report {
    schema: &'static str,
    trading_pair: &'static str,
    settings: Settings,
    engine: EngineIdentity,
    candles_sha256: String,
    deposits_sha256: String,
    strategies: Vec<StrategyMetadata>,
    #[serde(flatten)]
    trace: BacktestResult,
}

#[derive(Serialize)]
struct EngineIdentity {
    executable_sha256: String,
    version: &'static str,
}

#[derive(Serialize)]
#[serde(untagged)]
enum StrategyMetadata {
    Builtin(BuiltinIdentity),
    Python(python::Metadata),
}

#[derive(Serialize)]
struct Settings {
    fee_rate: Decimal,
    #[serde(flatten)]
    builtins: Option<Builtins>,
}

fn main() -> ExitCode {
    match run(Cli::parse().command) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}

fn run(command: Command) -> Result<(), String> {
    let mut out = io::BufWriter::new(io::stdout());
    match command {
        Command::ImportCandles(Import::BinanceSpot {
            csv,
            interval,
            timestamp_unit,
        }) => {
            let candles = import_binance(&read(&csv)?, &interval, &timestamp_unit)
                .map_err(|e| format!("{}: {e}", csv.display()))?;
            write_json(&mut out, &candles)
        }
        Command::Backtest(args) => {
            let report = simulate(&args)?;
            match args.format {
                Format::Text => text::render(&mut out, &report),
                Format::Json => write_json(&mut out, &report),
            }
        }
    }
    .and_then(|()| out.flush())
    .map_err(|error| format!("writing output: {error}"))
}

fn simulate(args: &BacktestArgs) -> Result<Report, String> {
    let (market, candles_sha256) = read_json::<CandleFile>(&args.candles)?;
    let (schedule, deposits_sha256) = read_json::<DepositFile>(&args.deposits)?;
    let fee_rate = args.fee_rate;
    let inputs =
        BacktestInputs::new(&market, &schedule, fee_rate).map_err(|error| match error {
            BacktestError::InvalidCandles(_) => format!("{}: {error}", args.candles.display()),
            BacktestError::InvalidDeposits(_) => format!("{}: {error}", args.deposits.display()),
            _ => error.to_string(),
        })?;
    let run = |strategies| inputs.run(strategies).map_err(|e| e.to_string());
    let (trace, strategies, builtins) = if let Some(path) = &args.strategy {
        let python = args.python.as_deref().unwrap_or(Path::new("python3"));
        let (mut worker, metadata) = python::Worker::start(python, &read(path)?)?;
        let trace = run(Strategies::Custom {
            id: &metadata.id,
            strategy: &mut worker,
        })?;
        worker.finish()?;
        (trace, vec![StrategyMetadata::Python(metadata)], None)
    } else {
        let settings = Builtins {
            requested_notional_usdt: args.requested_notional_usdt.unwrap_or(Decimal::ONE_HUNDRED),
            scheduled_every: args.scheduled_every.unwrap_or(7),
            price_drawdown_threshold: args.price_drawdown_threshold.unwrap_or(Decimal::new(10, 2)),
        };
        let strategies = BUILTIN_STRATEGIES.map(StrategyMetadata::Builtin);
        (
            run(Strategies::Builtins(settings))?,
            strategies.into(),
            Some(settings),
        )
    };
    // On Linux the running image remains available even if a rebuild replaced its path.
    let executable = if cfg!(target_os = "linux") && Path::new("/proc/self/exe").exists() {
        PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe().map_err(|e| format!("finding executable: {e}"))?
    };
    Ok(Report {
        schema: "quant-trellis.backtest.v3",
        trading_pair: "BTC/USDT",
        settings: Settings { fee_rate, builtins },
        engine: EngineIdentity {
            version: env!("CARGO_PKG_VERSION"),
            executable_sha256: sha256(&read(&executable)?),
        },
        candles_sha256,
        deposits_sha256,
        strategies,
        trace,
    })
}

fn write_json(out: &mut impl Write, value: &impl Serialize) -> io::Result<()> {
    serde_json::to_writer_pretty(&mut *out, value)?;
    writeln!(out)
}

fn read(path: &Path) -> Result<Vec<u8>, String> {
    fs::read(path).map_err(|error| format!("reading {}: {error}", path.display()))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<(T, String), String> {
    let bytes = read(path)?;
    let mut deserializer = serde_json::Deserializer::from_slice(&bytes);
    let input = serde_path_to_error::deserialize(&mut deserializer)
        .map_err(|error| format!("parsing {}: {error}", path.display()))?;
    deserializer
        .end()
        .map_err(|error| format!("parsing {}: {error}", path.display()))?;
    Ok((input, sha256(&bytes)))
}
