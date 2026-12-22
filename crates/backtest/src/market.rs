//! UTC-aligned market candles and conversion from Binance Spot archives.

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::{Deserialize, Deserializer, Serialize, Serializer, de};

use crate::{
    BacktestError,
    arithmetic::check_precision,
    input::{Record, has_rfc3339_year, object, read_decimal, read_timestamp},
    sha256,
};

const SCHEMA: &str = "quant-trellis.candles.v2";
const TRADING_PAIR: &str = "BTC/USDT";

#[derive(Debug, Clone, Serialize)]
pub struct CandleFile {
    pub schema: String,
    pub trading_pair: String,
    pub interval: String,
    pub source: CandleSource,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub candles: Vec<Candle>,
}

#[derive(Debug, Clone, Serialize)]
pub struct CandleSource {
    pub kind: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub csv_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timestamp_unit: Option<String>,
    /// The files joined to make this one, in time order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<SourcePart>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct SourcePart {
    pub csv_sha256: String,
    pub timestamp_unit: String,
}

impl<'de> Deserialize<'de> for CandleFile {
    fn deserialize<D: Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            schema: String,
            trading_pair: String,
            interval: String,
            source: CandleSource,
            label: Option<String>,
            #[serde(deserialize_with = "read_candles")]
            candles: Vec<Candle>,
        }

        let fields: Fields = object(source)?;
        Ok(Self {
            schema: fields.schema,
            trading_pair: fields.trading_pair,
            interval: fields.interval,
            source: fields.source,
            label: fields.label,
            candles: fields.candles,
        })
    }
}

impl<'de> Deserialize<'de> for CandleSource {
    fn deserialize<D: Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            kind: String,
            csv_sha256: Option<String>,
            timestamp_unit: Option<String>,
            #[serde(default)]
            parts: Vec<Record<SourcePart>>,
        }

        let fields: Fields = object(source)?;
        Ok(Self {
            kind: fields.kind,
            csv_sha256: fields.csv_sha256,
            timestamp_unit: fields.timestamp_unit,
            parts: fields.parts.into_iter().map(|Record(part)| part).collect(),
        })
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct Candle {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    #[serde(serialize_with = "serialize_timestamp")]
    pub open_time: Timestamp,
    #[serde(serialize_with = "serialize_timestamp")]
    pub close_time: Timestamp,
    pub open: Decimal,
    pub high: Decimal,
    pub low: Decimal,
    pub close: Decimal,
    pub volume: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CandleInput {
    label: Option<String>,
    open_time: String,
    close_time: String,
    open: String,
    high: String,
    low: String,
    close: String,
    volume: String,
}

impl CandleInput {
    fn into_candle(self, index: usize) -> Result<Candle, String> {
        let subject = candle_subject(index, self.label.as_deref());
        Ok(Candle {
            label: self.label,
            open_time: read_timestamp(&self.open_time, &subject, "open_time")?,
            close_time: read_timestamp(&self.close_time, &subject, "close_time")?,
            open: read_decimal(&self.open, &subject, "open")?,
            high: read_decimal(&self.high, &subject, "high")?,
            low: read_decimal(&self.low, &subject, "low")?,
            close: read_decimal(&self.close, &subject, "close")?,
            volume: read_decimal(&self.volume, &subject, "volume")?,
        })
    }
}

fn read_candles<'de, D: Deserializer<'de>>(source: D) -> Result<Vec<Candle>, D::Error> {
    struct Candles;

    impl<'de> de::Visitor<'de> for Candles {
        type Value = Vec<Candle>;

        fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("an array of candles")
        }

        fn visit_seq<A: de::SeqAccess<'de>>(self, mut rows: A) -> Result<Self::Value, A::Error> {
            let mut candles = Vec::new();
            while let Some(Record(row)) = rows.next_element::<Record<CandleInput>>()? {
                candles.push(row.into_candle(candles.len()).map_err(de::Error::custom)?);
            }
            Ok(candles)
        }
    }

    source.deserialize_seq(Candles)
}

impl CandleFile {
    pub fn validate(&self) -> Result<&Candle, BacktestError> {
        if self.schema != SCHEMA {
            return Err(BacktestError::InvalidCandles(format!(
                "expected candle schema {SCHEMA}, got {:?}",
                self.schema
            )));
        }
        if self.trading_pair != TRADING_PAIR {
            return Err(BacktestError::InvalidCandles(format!(
                "expected trading_pair {TRADING_PAIR}, got {:?}",
                self.trading_pair
            )));
        }
        self.source
            .validate()
            .map_err(BacktestError::InvalidCandles)?;
        let interval = interval_seconds(&self.interval).map_err(BacktestError::InvalidCandles)?;
        let last = self
            .candles
            .last()
            .ok_or_else(|| BacktestError::InvalidCandles("candle list is empty".into()))?;

        let mut previous_close = None;
        for (index, candle) in self.candles.iter().enumerate() {
            let error = |message: &str| {
                BacktestError::InvalidCandles(format!(
                    "{}: {message}",
                    candle_subject(index, candle.label.as_deref())
                ))
            };
            if !has_rfc3339_year(candle.open_time) {
                return Err(error("open_time precedes 0000-01-01 UTC"));
            }
            if candle.open_time.subsec_nanosecond() != 0
                || candle.open_time.as_second().checked_rem(interval) != Some(0)
            {
                return Err(error("open_time must be aligned to the UTC interval"));
            }
            let expected_close = candle
                .open_time
                .as_second()
                .checked_add(interval)
                .and_then(|second| Timestamp::from_second(second).ok())
                .ok_or_else(|| error("close_time is outside the supported timestamp range"))?;
            if candle.close_time != expected_close {
                return Err(error("close_time must equal open_time plus one interval"));
            }
            if previous_close.is_some_and(|close| candle.open_time != close) {
                return Err(error(
                    "open_time must equal the previous candle's close_time",
                ));
            }
            candle
                .validate_values()
                .map_err(|message| error(&message))?;
            previous_close = Some(candle.close_time);
        }
        Ok(last)
    }
}

impl CandleSource {
    fn validate(&self) -> Result<(), String> {
        if self.kind.is_empty() {
            return Err("source.kind must be nonempty".into());
        }
        if let Some(digest) = &self.csv_sha256 {
            check_digest(digest).map_err(|message| format!("source.{message}"))?;
        }
        if let Some(unit) = &self.timestamp_unit {
            timestamp_parser(unit).map_err(|message| format!("source.{message}"))?;
        }
        for (index, part) in self.parts.iter().enumerate() {
            check_digest(&part.csv_sha256)
                .and_then(|()| timestamp_parser(&part.timestamp_unit).map(|_| ()))
                .map_err(|message| format!("source.parts[{index}].{message}"))?;
        }
        Ok(())
    }
}

fn check_digest(digest: &str) -> Result<(), String> {
    if digest.len() == 64 && digest.bytes().all(|digit| digit.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err("csv_sha256 must contain 64 hexadecimal digits".into())
    }
}

impl Candle {
    fn validate_values(&self) -> Result<(), String> {
        for (field, price) in [
            ("open", self.open),
            ("high", self.high),
            ("low", self.low),
            ("close", self.close),
        ] {
            check_precision(field, price)?;
            if price <= Decimal::ZERO {
                return Err(format!("{field} must be positive"));
            }
        }
        if self.high < self.open.max(self.close) {
            return Err("high must be at or above open and close".into());
        }
        if self.low > self.open.min(self.close) {
            return Err("low must be at or below open and close".into());
        }
        check_precision("volume", self.volume)?;
        if self.volume < Decimal::ZERO {
            return Err("volume must be nonnegative".into());
        }
        Ok(())
    }

    pub(crate) fn name(&self, index: usize) -> String {
        self.label.clone().unwrap_or_else(|| index.to_string())
    }
}

fn interval_seconds(interval: &str) -> Result<i64, String> {
    match interval {
        "1m" => Ok(60),
        "1h" => Ok(3_600),
        "1d" => Ok(86_400),
        _ => Err(format!("expected interval 1m, 1h, or 1d, got {interval:?}")),
    }
}

fn candle_subject(index: usize, label: Option<&str>) -> String {
    let row = index.saturating_add(1);
    match label {
        Some(label) => format!("candle row {row} ({label:?})"),
        None => format!("candle row {row}"),
    }
}

pub(crate) fn serialize_timestamp<S: Serializer>(
    time: &Timestamp,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    serializer.collect_str(time)
}

pub(crate) fn serialize_context_candle<S: Serializer>(
    candle: &Candle,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    Candle {
        label: None,
        ..candle.clone()
    }
    .serialize(serializer)
}

type TimestampParser = fn(i64) -> Result<Timestamp, jiff::Error>;

fn timestamp_parser(unit: &str) -> Result<TimestampParser, String> {
    match unit {
        "ms" => Ok(Timestamp::from_millisecond),
        "us" => Ok(Timestamp::from_microsecond),
        _ => Err(format!("timestamp_unit must be ms or us, got {unit:?}")),
    }
}

/// Convert an extracted Binance Vision BTCUSDT Spot kline CSV to canonical candles.
pub fn import_binance(bytes: &[u8], interval: &str, unit: &str) -> Result<CandleFile, String> {
    interval_seconds(interval)?;
    let parse_time = timestamp_parser(unit)?;
    let data = std::str::from_utf8(bytes).map_err(|error| format!("CSV is not UTF-8: {error}"))?;
    let candles = data
        .lines()
        .enumerate()
        .map(|(index, row)| parse_binance_row(index, row, parse_time))
        .collect::<Result<Vec<_>, _>>()?;
    let market = CandleFile {
        schema: SCHEMA.into(),
        trading_pair: TRADING_PAIR.into(),
        interval: interval.into(),
        source: CandleSource {
            kind: "binance_spot_csv".into(),
            csv_sha256: Some(sha256(bytes)),
            timestamp_unit: Some(unit.into()),
            parts: Vec::new(),
        },
        label: None,
        candles,
    };
    market.validate().map_err(|error| error.to_string())?;
    Ok(market)
}

/// Tell milliseconds from microseconds by the first open time. Millisecond
/// values stay below the limit until the year 5138, and microsecond values
/// have been above it since 1973.
pub fn detect_binance_timestamp_unit(bytes: &[u8]) -> Result<&'static str, String> {
    const FIRST_MICROSECOND_VALUE: i64 = 100_000_000_000_000;
    if bytes.is_empty() {
        return Err("CSV is empty".into());
    }
    let digits = bytes.split(|byte| *byte == b',').next().unwrap_or_default();
    let open_time = std::str::from_utf8(digits)
        .ok()
        .and_then(|text| text.parse::<i64>().ok())
        .ok_or("CSV row 1: open_time must be an integer to detect its timestamp unit")?;
    Ok(if open_time < FIRST_MICROSECOND_VALUE {
        "ms"
    } else {
        "us"
    })
}

/// Join imported files given in time order, each with a name for errors. The first candle of each must open
/// when the last candle of the one before it closes.
pub fn join_candles(files: Vec<(String, CandleFile)>) -> Result<CandleFile, String> {
    let mut files = files.into_iter();
    let (mut previous_name, mut joined) = files.next().ok_or("no candle files to join")?;
    if files.len() == 0 {
        return Ok(joined);
    }
    joined.source.parts = vec![source_part(&mut joined.source)?];
    for (name, mut file) in files {
        let (previous, next) = (joined.candles.last(), file.candles.first());
        if let (Some(previous), Some(next)) = (previous, next)
            && previous.close_time != next.open_time
        {
            return Err(format!(
                "{name} opens at {} but {previous_name} closes at {}, expected adjacent files in time order",
                next.open_time, previous.close_time
            ));
        }
        joined.source.parts.push(source_part(&mut file.source)?);
        joined.candles.append(&mut file.candles);
        previous_name = name;
    }
    joined.validate().map_err(|error| error.to_string())?;
    Ok(joined)
}

fn source_part(source: &mut CandleSource) -> Result<SourcePart, String> {
    let (Some(csv_sha256), Some(timestamp_unit)) =
        (source.csv_sha256.take(), source.timestamp_unit.take())
    else {
        return Err("only files imported from CSV can be joined".into());
    };
    Ok(SourcePart {
        csv_sha256,
        timestamp_unit,
    })
}

fn parse_binance_row(
    index: usize,
    row: &str,
    parse_time: TimestampParser,
) -> Result<Candle, String> {
    // Binance writes unquoted numeric fields. Check completeness before reading
    // just the timestamp and OHLCV columns.
    let subject = format!("CSV row {}", index.saturating_add(1));
    let mut fields = row.split(',');
    let prefix = std::array::from_fn(|_| fields.next());
    let [
        Some(open_time),
        Some(open),
        Some(high),
        Some(low),
        Some(close),
        Some(volume),
        Some(close_time),
    ] = prefix
    else {
        return Err(format!("{subject}: expected 12 nonempty columns"));
    };
    let suffix = std::array::from_fn::<_, 5, _>(|_| fields.next());
    if suffix
        .into_iter()
        .any(|field| field.is_none_or(|value| value.trim().is_empty()))
        || fields.next().is_some()
    {
        return Err(format!("{subject}: expected 12 nonempty columns"));
    }
    let timestamp = |field: &str, text: &str, extra_tick: i64| {
        let invalid = || format!("{subject}: invalid {field} for the selected timestamp unit");
        let tick = text.parse::<i64>().map_err(|_| invalid())?;
        let exclusive = tick.checked_add(extra_tick).ok_or_else(invalid)?;
        parse_time(exclusive).map_err(|_| invalid())
    };
    Ok(Candle {
        label: None,
        open_time: timestamp("open_time", open_time, 0)?,
        close_time: timestamp("close_time", close_time, 1)?,
        open: read_decimal(open, &subject, "open")?,
        high: read_decimal(high, &subject, "high")?,
        low: read_decimal(low, &subject, "low")?,
        close: read_decimal(close, &subject, "close")?,
        volume: read_decimal(volume, &subject, "volume")?,
    })
}
