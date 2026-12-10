#![allow(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "the CLI binary prints what the library returns"
)]

mod text;

use std::{
    fs,
    io::{self, Write},
    path::{Path, PathBuf},
    process::ExitCode,
};

use clap::{Parser, Subcommand, ValueEnum};
use serde::de::DeserializeOwned;
use trellis_replay::{CandleFile, ContributionFile, ReplaySettings, replay};

#[derive(Parser)]
#[command(about = "Replay offline BTC/USDT strategies")]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Compare the scheduled and drawdown portfolios.
    Replay {
        #[arg(long)]
        candles: PathBuf,
        #[arg(long)]
        contributions: PathBuf,
        #[arg(long, value_enum, default_value = "text")]
        format: Format,
    },
}

#[derive(Clone, Copy, ValueEnum)]
enum Format {
    Text,
    Json,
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
    let Command::Replay {
        candles,
        contributions,
        format,
    } = command;
    let market: CandleFile = read_json(&candles)?;
    let schedule: ContributionFile = read_json(&contributions)?;
    let result = replay(&market, &schedule, ReplaySettings::default()).map_err(|error| {
        format!(
            "replay failed for candles {} and contributions {}: {error}",
            candles.display(),
            contributions.display()
        )
    })?;

    let mut stdout = io::stdout().lock();
    match format {
        Format::Text => text::render(&mut stdout, &result),
        Format::Json => {
            let json = serde_json::to_string_pretty(&result).map_err(|error| error.to_string())?;
            writeln!(stdout, "{json}")
        }
    }
    .and_then(|()| stdout.flush())
    .map_err(|error| format!("writing replay output: {error}"))
}

fn read_json<T: DeserializeOwned>(path: &Path) -> Result<T, String> {
    let bytes = fs::read(path).map_err(|error| format!("reading {}: {error}", path.display()))?;
    serde_json::from_slice(&bytes).map_err(|error| format!("parsing {}: {error}", path.display()))
}
