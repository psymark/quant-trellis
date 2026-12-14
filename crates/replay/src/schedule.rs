//! External USDT deposits, independent of trading decisions.

use std::collections::BTreeSet;

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{
    ReplayError,
    arithmetic::check_posting_precision,
    input::{Record, has_rfc3339_year, object, read_decimal, read_timestamp},
    market::serialize_timestamp,
};

const SCHEMA: &str = "quant-trellis.deposits.v1";
const CURRENCY: &str = "USDT";

#[derive(Debug, Clone, Serialize)]
pub struct DepositFile {
    pub schema: String,
    pub currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub deposits: Vec<Deposit>,
}

impl<'de> Deserialize<'de> for DepositFile {
    fn deserialize<D: serde::Deserializer<'de>>(source: D) -> Result<Self, D::Error> {
        #[derive(Deserialize)]
        #[serde(deny_unknown_fields)]
        struct Fields {
            schema: String,
            currency: String,
            label: Option<String>,
            deposits: Vec<Deposit>,
        }

        let fields: Fields = object(source)?;
        Ok(Self {
            schema: fields.schema,
            currency: fields.currency,
            label: fields.label,
            deposits: fields.deposits,
        })
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(try_from = "Record<DepositInput>")]
pub struct Deposit {
    pub id: String,
    #[serde(serialize_with = "serialize_timestamp")]
    pub time: Timestamp,
    pub amount: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DepositInput {
    id: String,
    time: String,
    amount: String,
}

impl TryFrom<Record<DepositInput>> for Deposit {
    type Error = String;

    fn try_from(Record(input): Record<DepositInput>) -> Result<Self, Self::Error> {
        let subject = format!("deposit {:?}", input.id);
        Ok(Self {
            id: input.id,
            time: read_timestamp(&input.time, &subject, "time")?,
            amount: read_decimal(&input.amount, &subject, "amount")?,
        })
    }
}

impl DepositFile {
    pub fn validate(&self, final_close: Timestamp) -> Result<(), ReplayError> {
        if self.schema != SCHEMA {
            return Err(ReplayError::InvalidDeposits(format!(
                "expected deposit schema {SCHEMA}, got {:?}",
                self.schema
            )));
        }
        if self.currency != CURRENCY {
            return Err(ReplayError::InvalidDeposits(format!(
                "expected deposit currency {CURRENCY}, got {:?}",
                self.currency
            )));
        }

        let mut ids = BTreeSet::new();
        for (index, deposit) in self.deposits.iter().enumerate() {
            let error = |message: &str| {
                ReplayError::InvalidDeposits(format!(
                    "deposit row {} ({:?}): {message}",
                    index.saturating_add(1),
                    deposit.id
                ))
            };
            if deposit.id.is_empty() {
                return Err(error("id must be nonempty"));
            }
            if deposit.amount <= Decimal::ZERO {
                return Err(error("amount must be positive"));
            }
            check_posting_precision("amount", deposit.amount).map_err(|message| error(&message))?;
            if !ids.insert(&deposit.id) {
                return Err(error("duplicate deposit id"));
            }
            if !has_rfc3339_year(deposit.time) {
                return Err(error("time precedes 0000-01-01 UTC"));
            }
            if deposit.time > final_close {
                return Err(error("time is after the final candle close"));
            }
        }
        Ok(())
    }

    /// Credit by time. The stable sort keeps input order for equal times.
    pub(crate) fn credit_order(&self) -> Vec<&Deposit> {
        let mut ordered = self.deposits.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|deposit| deposit.time);
        ordered
    }
}
