//! External USDT deposits, independent of trading decisions.

use std::collections::BTreeSet;

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::{Deserialize, Serialize};

use crate::{
    ReplayError,
    arithmetic::check_posting_precision,
    input::{read_decimal, read_timestamp},
    market::serialize_timestamp,
};

const SCHEMA: &str = "quant-trellis.deposits.v1";
const CURRENCY: &str = "USDT";

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct DepositFile {
    pub schema: String,
    pub currency: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    pub deposits: Vec<Deposit>,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(try_from = "DepositInput")]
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

impl TryFrom<DepositInput> for Deposit {
    type Error = String;

    fn try_from(input: DepositInput) -> Result<Self, Self::Error> {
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
            return Err(ReplayError::InvalidInput(format!(
                "expected deposit schema {SCHEMA}, got {:?}",
                self.schema
            )));
        }
        if self.currency != CURRENCY {
            return Err(ReplayError::InvalidInput(format!(
                "expected deposit currency {CURRENCY}, got {:?}",
                self.currency
            )));
        }

        let mut ids = BTreeSet::new();
        for (index, deposit) in self.deposits.iter().enumerate() {
            let error = |message: &str| {
                ReplayError::InvalidInput(format!(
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
