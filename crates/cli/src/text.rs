//! Keep field names and event references identical to the machine-readable trace.
use std::io::{self, Write};

use serde_json::Value;

use crate::Report;

pub fn render(out: &mut impl Write, report: &Report) -> io::Result<()> {
    writeln!(
        out,
        "{} | {} | next-open fills",
        report.instrument, report.schema
    )?;
    write!(out, "Settings")?;
    fields(out, &serde_json::to_value(&report.settings)?, &[])?;
    for strategy in &report.strategies {
        writeln!(
            out,
            "Strategy {} v{}",
            strategy["id"],
            strategy["version"].as_str().unwrap_or_default()
        )?;
    }
    writeln!(out)?;
    for event in &report.trace.events {
        let row = serde_json::to_value(event)?;
        write!(
            out,
            "#{:<4} {}  ",
            row["id"],
            row["time"].as_str().unwrap_or_default()
        )?;
        if let Some(name) = row["portfolio"].as_str() {
            write!(out, "{} ", Value::from(name))?;
        }
        write!(out, "{}", row["kind"].as_str().unwrap_or_default())?;
        fields(out, &row, &["id", "time", "kind", "portfolio"])?;
    }
    writeln!(out, "\nFinal balances")?;
    for portfolio in &report.trace.portfolios {
        write!(out, "{}", Value::from(portfolio.strategy_id.as_str()))?;
        fields(out, &serde_json::to_value(&portfolio.summary)?, &[])?;
    }
    Ok(())
}

fn fields(out: &mut impl Write, row: &Value, skip: &[&str]) -> io::Result<()> {
    if let Some(map) = row.as_object() {
        for (key, value) in map {
            if skip.contains(&key.as_str()) {
                continue;
            }
            write!(out, " {key}=")?;
            match value {
                Value::String(s)
                    if s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b)) =>
                {
                    write!(out, "{s}")?;
                }
                Value::Number(id) if key.ends_with("_id") => write!(out, "#{id}")?,
                _ => write!(out, "{value}")?,
            }
        }
    }
    writeln!(out)
}
