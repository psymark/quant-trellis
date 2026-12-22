#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the CLI binary prints what the library returns"
)]

mod python;
mod strategies;
mod text;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Args, Parser, Subcommand, ValueEnum};
use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::{Serialize, de::DeserializeOwned};
use trellis_backtest::{
    BacktestError, BacktestInputs, BacktestResult, CandleFile, DepositFile, Period,
    detect_binance_timestamp_unit, import_binance, join_candles, read_decimal, read_period_bound,
    sha256,
};

use strategies::{StrategyArgs, StrategyMetadata};

#[derive(Parser)]
#[command(about = "Backtest offline BTC/USDT strategies")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare strategies on the same candles and deposits.
    Backtest(BacktestArgs),
    /// Convert local market data to the backtest candle format.
    #[command(subcommand)]
    ImportCandles(Import),
}

#[derive(Subcommand)]
enum Import {
    /// Read headerless BTCUSDT Spot kline archive CSVs.
    BinanceSpot {
        /// One or more CSVs in time order. Each must start where the previous one ends.
        #[arg(long, required = true, num_args = 1..)]
        csv: Vec<PathBuf>,
        #[arg(long, value_parser = ["1m", "1h", "1d"])]
        interval: String,
        /// Unit of the CSV timestamps. Use auto to detect it for each file.
        #[arg(long, value_parser = ["ms", "us", "auto"])]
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
    #[command(flatten)]
    strategies: StrategyArgs,
    /// Start at this candle open, a UTC date or RFC 3339 timestamp (default first open).
    #[arg(long, value_parser = read_period_bound)]
    from: Option<Timestamp>,
    /// End at this candle close, which the period excludes (default last close).
    #[arg(long, value_parser = read_period_bound)]
    to: Option<Timestamp>,
    /// Fraction of gross notional charged on buys and sells, between 0 and 1 exclusive of 1.
    #[arg(long, default_value = "0.01", value_parser = decimal)]
    fee_rate: Decimal,
    #[arg(long, value_enum, default_value = "text")]
    format: Format,
}

pub(crate) fn decimal(value: &str) -> Result<Decimal, String> {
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
struct Settings {
    fee_rate: Decimal,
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
            let files = csv
                .iter()
                .map(|path| {
                    let name = path.display().to_string();
                    match import_csv(&read(path)?, &interval, &timestamp_unit) {
                        Ok(candles) => Ok((name, candles)),
                        Err(error) => Err(format!("{name}: {error}")),
                    }
                })
                .collect::<Result<_, _>>()?;
            write_json(&mut out, &join_candles(files)?)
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

fn import_csv(bytes: &[u8], interval: &str, unit: &str) -> Result<CandleFile, String> {
    let unit = match unit {
        "auto" => detect_binance_timestamp_unit(bytes)?,
        unit => unit,
    };
    import_binance(bytes, interval, unit)
}

fn simulate(args: &BacktestArgs) -> Result<Report, String> {
    let choices = args.strategies.choices()?;
    let (market, candles_sha256) = read_json::<CandleFile>(&args.candles)?;
    let (schedule, deposits_sha256) = read_json::<DepositFile>(&args.deposits)?;
    let fee_rate = args.fee_rate;
    let period = Period {
        from: args.from,
        to: args.to,
    };
    let inputs =
        BacktestInputs::new(&market, &schedule, fee_rate, period).map_err(|error| match error {
            BacktestError::InvalidCandles(_) => format!("{}: {error}", args.candles.display()),
            BacktestError::InvalidDeposits(_) => format!("{}: {error}", args.deposits.display()),
            _ => error.to_string(),
        })?;
    let mut entries = args.strategies.load(&choices)?;
    let trace = inputs
        .run(entries.iter_mut().map(strategies::Entry::as_run).collect())
        .map_err(|error| error.to_string())?;
    let strategies = entries
        .into_iter()
        .map(strategies::Entry::finish)
        .collect::<Result<_, _>>()?;
    // On Linux the running image remains available even if a rebuild replaced its path.
    let executable = if cfg!(target_os = "linux") && Path::new("/proc/self/exe").exists() {
        PathBuf::from("/proc/self/exe")
    } else {
        std::env::current_exe().map_err(|e| format!("finding executable: {e}"))?
    };
    Ok(Report {
        schema: "quant-trellis.backtest.v4",
        trading_pair: "BTC/USDT",
        settings: Settings { fee_rate },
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
