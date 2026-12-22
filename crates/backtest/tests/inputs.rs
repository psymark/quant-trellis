#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::arithmetic_side_effects
)]

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde_json::{Value, json};
use trellis_backtest::{
    CandleFile, Context, DepositFile, Positions, detect_binance_timestamp_unit, import_binance,
    join_candles, read_period_bound, sha256,
};

const CANDLES: &str = include_str!("../../../fixtures/programmable-backtest/candles.json");
const DEPOSITS: &str = include_str!("../../../fixtures/programmable-backtest/deposits.json");
const BINANCE_MS: &[u8] =
    b"1735603200000,10000.00000000,10500.01,9800.00,10001.01,12.54321000,1735689599999,0,0,0,0,0\n";
const BINANCE_US: &[u8] = b"1735689600000000,10000.00000000,10500.01,9800.00,10001.01,12.54321000,1735775999999999,0,0,0,0,0\r\n";

#[test]
fn binance_import_normalizes_inclusive_closes_and_hashes_raw_bytes() {
    for (bytes, unit, open, close) in [
        (
            BINANCE_MS,
            "ms",
            "2024-12-31T00:00:00Z",
            "2025-01-01T00:00:00Z",
        ),
        (
            BINANCE_US,
            "us",
            "2025-01-01T00:00:00Z",
            "2025-01-02T00:00:00Z",
        ),
    ] {
        let imported = import_binance(bytes, "1d", unit).unwrap();
        let normalized = serde_json::to_value(imported).unwrap();
        assert_eq!(
            normalized,
            json!({
                "schema": "quant-trellis.candles.v2",
                "trading_pair": "BTC/USDT",
                "interval": "1d",
                "source": {
                    "kind": "binance_spot_csv",
                    "csv_sha256": sha256(bytes),
                    "timestamp_unit": unit
                },
                "candles": [{
                    "open_time": open,
                    "close_time": close,
                    "open": "10000.00000000",
                    "high": "10500.01",
                    "low": "9800.00",
                    "close": "10001.01",
                    "volume": "12.54321000"
                }]
            })
        );
        let reread: CandleFile = serde_json::from_value(normalized).unwrap();
        assert_eq!(
            reread.validate().unwrap().close_time,
            close.parse().unwrap()
        );
    }
}

#[test]
fn binance_import_rejects_wrong_units_intervals_and_incomplete_rows() {
    assert!(import_binance(BINANCE_MS, "1d", "us").is_err());
    assert!(import_binance(BINANCE_US, "1d", "ms").is_err());
    assert!(import_binance(BINANCE_MS, "1d", "ns").is_err());
    assert!(import_binance(BINANCE_MS, "1h", "ms").is_err());
    assert!(import_binance(BINANCE_MS, "2d", "ms").is_err());
    assert!(import_binance(b"", "1d", "ms").is_err());
    for suffix in [",0,0,0,0\n", ",0,0,0,0,\n", ",0,0,0,0,0,0\n"] {
        let row = format!("1735603200000,10000,10500,9800,10000,12,1735689599999{suffix}");
        let error = import_binance(row.as_bytes(), "1d", "ms").unwrap_err();
        assert!(error.contains("CSV row 1"), "{error}");
        assert!(error.contains("12 nonempty columns"), "{error}");
    }

    let overflow = b"1735603200000,10000,10500,9800,10000,12,9223372036854775807,0,0,0,0,0\n";
    let error = import_binance(overflow, "1d", "ms").unwrap_err();
    assert!(error.contains("CSV row 1: invalid close_time"), "{error}");
}

#[test]
fn binance_import_requires_adjacent_distinct_ordered_candles() {
    let before = "1735516800000,10000,10500,9800,10000,12,1735603199999,0,0,0,0,0\n";
    let first = std::str::from_utf8(BINANCE_MS).unwrap();
    let adjacent = [before, first].concat();
    assert_eq!(
        import_binance(adjacent.as_bytes(), "1d", "ms")
            .unwrap()
            .candles
            .len(),
        2
    );
    let after_gap = "1735776000000,10000,10500,9800,10000,12,1735862399999,0,0,0,0,0\n";
    for second in [first, before, after_gap] {
        let csv = [first, second].concat();
        let error = import_binance(csv.as_bytes(), "1d", "ms").unwrap_err();
        assert!(error.contains("candle row 2"), "{error}");
        assert!(error.contains("previous candle's close_time"), "{error}");
    }
}

#[test]
fn canonical_candles_check_timestamps_and_ohlcv() {
    for (field, value, diagnostic) in [
        ("open_time", "2026-01-01T00:00:00.001Z", "aligned"),
        ("close_time", "2026-01-02T01:00:00Z", "plus one interval"),
        ("open", "0", "open must be positive"),
        ("high", "-1", "high must be positive"),
        ("low", "0", "low must be positive"),
        ("close", "-1", "close must be positive"),
        ("high", "9999", "high must be at or above"),
        ("low", "10001", "low must be at or below"),
        ("volume", "-0.01", "volume must be nonnegative"),
    ] {
        let mut fixture: Value = serde_json::from_str(CANDLES).unwrap();
        fixture["candles"][0][field] = json!(value);
        let market: CandleFile = serde_json::from_value(fixture).unwrap();
        let error = market.validate().unwrap_err().to_string();
        assert!(error.contains("candle row 1"), "{error}");
        assert!(error.contains(diagnostic), "{error}");
    }
}

#[test]
fn canonical_candles_use_strict_decimal_and_timestamp_grammar() {
    for field in ["open", "high", "low", "close", "volume"] {
        let mut fixture: Value = serde_json::from_str(CANDLES).unwrap();
        fixture["candles"][0][field] = json!(10000);
        assert!(
            serde_json::from_value::<CandleFile>(fixture).is_err(),
            "{field}"
        );
    }
    for (field, value) in [
        ("high", json!("1e5")),
        ("low", json!("1_000")),
        ("low", json!("1.123456789")),
        ("close_time", json!("2026-01-02T00:00:00.0000000001Z")),
        ("open_time", json!("2026-01-01T00:00Z")),
        ("open_time", json!("2026-01-01T00:00:00")),
        ("open_time", json!("2026-01-01T00:00:00Z[UTC]")),
        ("open_time", json!("2026-01-01T00:00:00+24:00")),
        ("open_time", json!("2026-01-01T00:00:00+00:60")),
        ("unexpected", json!(true)),
    ] {
        let mut fixture: Value = serde_json::from_str(CANDLES).unwrap();
        fixture["candles"][0][field] = value;
        assert!(
            serde_json::from_value::<CandleFile>(fixture).is_err(),
            "{field}"
        );
    }

    let mut fixture: Value = serde_json::from_str(CANDLES).unwrap();
    let mut invalid_file = fixture.clone();
    invalid_file["unexpected"] = json!(true);
    assert!(serde_json::from_value::<CandleFile>(invalid_file).is_err());
    let mut invalid_source = fixture.clone();
    invalid_source["source"]["unexpected"] = json!(true);
    assert!(serde_json::from_value::<CandleFile>(invalid_source).is_err());
    let zeros = "0".repeat(64);
    fixture["candles"][0]["open"] = json!(format!("{zeros}10000.00000001{zeros}"));
    let market: CandleFile = serde_json::from_value(fixture.clone()).unwrap();
    assert_eq!(market.candles[0].open.to_string(), "10000.00000001");
    fixture["candles"][0]["open"] = json!(format!("10000.{zeros}1"));
    let error = serde_json::from_value::<CandleFile>(fixture).unwrap_err();
    assert!(
        error
            .to_string()
            .contains("candle row 1: open must have at most 8 decimal places"),
        "{error}"
    );
}

#[test]
fn candle_context_has_normalized_utc_and_ohlcv_without_labels() {
    let mut fixture: Value = serde_json::from_str(CANDLES).unwrap();
    fixture["candles"][0]["label"] = json!("First candle");
    fixture["candles"][0]["open_time"] = json!("2026-01-01T01:00:00+01:00");
    fixture["candles"][0]["high"] = json!("10500.000000000");
    let market: CandleFile = serde_json::from_value(fixture).unwrap();
    market.validate().unwrap();
    let context = Context {
        candle_index: 0,
        candle: &market.candles[0],
        portfolio: Positions::default(),
        fee_rate: Decimal::ZERO,
        previous_order: None,
    };
    assert_eq!(
        serde_json::to_value(context).unwrap()["candle"],
        json!({
            "open_time":"2026-01-01T00:00:00Z",
            "close_time":"2026-01-02T00:00:00Z",
            "open":"10000",
            "high":"10500.000000000",
            "low":"9800",
            "close":"10000",
            "volume":"12.5"
        })
    );
    assert_eq!(
        serde_json::to_value(market).unwrap()["candles"][0]["label"],
        "First candle"
    );
}

#[test]
fn deposits_are_independent_credits_through_final_close() {
    let mut fixture: Value = serde_json::from_str(DEPOSITS).unwrap();
    let final_close: Timestamp = "2026-01-05T00:00:00Z".parse().unwrap();
    fixture["deposits"] = json!([]);
    let empty: DepositFile = serde_json::from_value(fixture.clone()).unwrap();
    empty.validate(final_close).unwrap();

    fixture["deposits"] = json!([
        {"id": "final", "time": "2026-01-05T01:00:00+01:00", "amount": "1.25"},
        {"id": "early", "time": "2025-12-30T00:00:00Z", "amount": "50"}
    ]);
    let valid: DepositFile = serde_json::from_value(fixture.clone()).unwrap();
    valid.validate(final_close).unwrap();
    assert_eq!(
        serde_json::to_value(valid).unwrap()["deposits"][0],
        json!({"id": "final", "time": "2026-01-05T00:00:00Z", "amount": "1.25"})
    );

    for (field, value, diagnostic) in [
        ("id", "final", "duplicate deposit id"),
        ("id", "", "id must be nonempty"),
        ("amount", "0", "amount must be positive"),
        ("amount", "-1", "amount must be positive"),
        (
            "time",
            "2026-01-05T00:00:00.000000001Z",
            "after the final candle close",
        ),
    ] {
        let mut invalid = fixture.clone();
        invalid["deposits"][1][field] = json!(value);
        let deposits: DepositFile = serde_json::from_value(invalid).unwrap();
        let error = deposits.validate(final_close).unwrap_err().to_string();
        assert!(error.contains("deposit row 2"), "{error}");
        assert!(error.contains(diagnostic), "{error}");
    }
    fixture["deposits"][0]["extra"] = json!("100");
    assert!(serde_json::from_value::<DepositFile>(fixture).is_err());
}

#[test]
fn deposit_input_errors_identify_the_record_and_field() {
    let mut fixture: Value = serde_json::from_str(DEPOSITS).unwrap();
    for (field, value, diagnostic) in [
        ("time", "2025-12-31T23:59:60Z", "leap second"),
        (
            "time",
            "2026-01-02T00:00:00.0000000001Z",
            "beyond the ninth place",
        ),
        ("amount", "1.000000001", "at most 8 decimal places"),
    ] {
        let mut invalid = fixture.clone();
        invalid["deposits"][0][field] = json!(value);
        let error = serde_json::from_value::<DepositFile>(invalid)
            .unwrap_err()
            .to_string();
        assert!(
            error.contains(&format!("deposit \"d1\": {field}")),
            "{error}"
        );
        assert!(error.contains(diagnostic), "{error}");
    }
    fixture["deposits"][0]["amount"] = json!(250);
    assert!(serde_json::from_value::<DepositFile>(fixture).is_err());
}

#[test]
fn inputs_reject_unsupported_schemas_and_unknown_fields() {
    let mut market: CandleFile = serde_json::from_str(CANDLES).unwrap();
    let final_close = market.validate().unwrap().close_time;
    let mut deposits: DepositFile = serde_json::from_str(DEPOSITS).unwrap();
    market.schema = "quant-trellis.candles.v999".into();
    deposits.schema = "quant-trellis.deposits.v999".into();
    assert!(market.validate().is_err());
    assert!(deposits.validate(final_close).is_err());

    let mut market: Value = serde_json::from_str(CANDLES).unwrap();
    let mut deposits: Value = serde_json::from_str(DEPOSITS).unwrap();
    market["extra"] = json!(true);
    deposits["extra"] = json!(true);
    assert!(serde_json::from_value::<CandleFile>(market).is_err());
    assert!(serde_json::from_value::<DepositFile>(deposits).is_err());
}

#[test]
fn documents_and_rows_require_named_fields() {
    let market: Value = serde_json::from_str(CANDLES).unwrap();
    let deposits: Value = serde_json::from_str(DEPOSITS).unwrap();
    let mut source = market.clone();
    source["source"] = json!(["synthetic", null, null]);
    let mut row = market.clone();
    row["candles"][0] = json!([
        null,
        "2026-01-01T00:00:00Z",
        "2026-01-02T00:00:00Z",
        "10000",
        "10500",
        "9800",
        "10000",
        "12.5"
    ]);
    let file = json!([
        market["schema"],
        "BTC/USDT",
        "1d",
        market["source"],
        null,
        market["candles"]
    ]);
    for malformed in [file, source, row] {
        assert!(serde_json::from_value::<CandleFile>(malformed).is_err());
    }
    let file = json!([deposits["schema"], "USDT", null, deposits["deposits"]]);
    let mut row = deposits;
    row["deposits"][0] = json!(["d1", "2026-01-02T00:00:00Z", "250"]);
    for malformed in [file, row] {
        assert!(serde_json::from_value::<DepositFile>(malformed).is_err());
    }
}

#[test]
fn binance_import_only_emits_supported_utc_years() {
    let csv = |open: i64| format!("{open},1,1,1,1,1,{},0,0,0,0,0\n", open + 86_399_999);
    let first = -62_167_219_200_000_i64; // 0000-01-01 UTC, in milliseconds
    let error = import_binance(csv(first - 86_400_000).as_bytes(), "1d", "ms").unwrap_err();
    assert!(
        error.contains("row 1") && error.contains("open_time"),
        "{error}"
    );
    let accepted = import_binance(csv(first).as_bytes(), "1d", "ms").unwrap();
    let roundtrip: CandleFile =
        serde_json::from_slice(&serde_json::to_vec(&accepted).unwrap()).unwrap();
    roundtrip.validate().unwrap();
}

#[test]
fn deposits_must_still_have_a_four_digit_year_after_utc_conversion() {
    let mut fixture: Value = serde_json::from_str(DEPOSITS).unwrap();
    let final_close: Timestamp = "2026-01-05T00:00:00Z".parse().unwrap();
    fixture["deposits"][0]["time"] = json!("0000-01-01T00:59:59.999999999+01:00");
    let invalid: DepositFile = serde_json::from_value(fixture.clone()).unwrap();
    let error = invalid.validate(final_close).unwrap_err().to_string();
    assert!(
        error.contains("deposit row 1") && error.contains("time precedes"),
        "{error}"
    );

    fixture["deposits"][0]["time"] = json!("0000-01-01T01:00:00+01:00");
    let valid: DepositFile = serde_json::from_value(fixture).unwrap();
    valid.validate(final_close).unwrap();
    let json = serde_json::to_value(valid).unwrap();
    assert_eq!(json["deposits"][0]["time"], "0000-01-01T00:00:00Z");
    serde_json::from_value::<DepositFile>(json)
        .unwrap()
        .validate(final_close)
        .unwrap();
}

#[test]
fn joined_imports_must_be_adjacent_and_keep_each_source() {
    let import = |bytes: &[u8]| {
        let unit = detect_binance_timestamp_unit(bytes).unwrap();
        (unit.to_owned(), import_binance(bytes, "1d", unit).unwrap())
    };
    // The archives change from milliseconds to microseconds between these files.
    let joined = join_candles(vec![import(BINANCE_MS), import(BINANCE_US)]).unwrap();
    let normalized = serde_json::to_value(joined).unwrap();
    assert_eq!(
        normalized["source"],
        json!({
            "kind": "binance_spot_csv",
            "parts": [
                {"csv_sha256": sha256(BINANCE_MS), "timestamp_unit": "ms"},
                {"csv_sha256": sha256(BINANCE_US), "timestamp_unit": "us"}
            ]
        })
    );
    let reread: CandleFile = serde_json::from_value(normalized.clone()).unwrap();
    assert_eq!(reread.candles.len(), 2);
    reread.validate().unwrap();

    let mut invalid = normalized;
    invalid["source"]["parts"][1]["csv_sha256"] = json!("abc");
    let invalid: CandleFile = serde_json::from_value(invalid).unwrap();
    let error = invalid.validate().unwrap_err().to_string();
    assert!(error.contains("source.parts[1].csv_sha256"), "{error}");

    for files in [
        vec![import(BINANCE_US), import(BINANCE_MS)],
        vec![import(BINANCE_MS), import(BINANCE_MS)],
    ] {
        let error = join_candles(files).unwrap_err();
        assert!(error.contains("adjacent files in time order"), "{error}");
    }
    assert!(detect_binance_timestamp_unit(b"open_time,open\n").is_err());
    assert_eq!(
        detect_binance_timestamp_unit(b"").unwrap_err(),
        "CSV is empty"
    );
}

#[test]
fn period_bounds_are_utc_dates_or_timestamps() {
    for value in [
        "2025-01-01",
        "2025-01-01T00:00:00Z",
        "2025-01-01T02:00:00+02:00",
    ] {
        assert_eq!(
            read_period_bound(value).unwrap(),
            "2025-01-01T00:00:00Z".parse().unwrap()
        );
    }
    for value in [
        "",
        "2025",
        "2025-13-01",
        "01/01/2025",
        "2025-01-01T00:00:00",
    ] {
        let error = read_period_bound(value).unwrap_err();
        assert!(error.contains("YYYY-MM-DD"), "{value:?}: {error}");
    }
}
