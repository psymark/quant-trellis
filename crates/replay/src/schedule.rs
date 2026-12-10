//! The contribution schedule. Each contribution credits cash and creates one
//! planned purchase per portfolio.

use std::collections::BTreeSet;

use jiff::Timestamp;
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::{
    ReplayError,
    arithmetic::check_posting_precision,
    input::{read_decimal, read_timestamp},
};

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ContributionFile {
    pub label: String,
    pub currency: String,
    pub contributions: Vec<Contribution>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(try_from = "ContributionInput")]
pub struct Contribution {
    pub id: String,
    pub time: Timestamp,
    pub amount: Decimal,
    pub purchase_budget: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContributionInput {
    id: String,
    time: String,
    amount: String,
    purchase_budget: String,
}

impl TryFrom<ContributionInput> for Contribution {
    type Error = String;

    fn try_from(input: ContributionInput) -> Result<Self, Self::Error> {
        let subject = format!("contribution {:?}", input.id);
        Ok(Self {
            id: input.id,
            time: read_timestamp(&input.time, &subject, "time")?,
            amount: read_decimal(&input.amount, &subject, "amount")?,
            purchase_budget: read_decimal(&input.purchase_budget, &subject, "purchase_budget")?,
        })
    }
}

impl ContributionFile {
    pub(crate) fn validate(&self, final_close: Timestamp) -> Result<(), ReplayError> {
        if self.currency != "USDT" {
            return Err(ReplayError::InvalidInput(format!(
                "expected contribution currency USDT, got {:?}",
                self.currency
            )));
        }

        let mut ids = BTreeSet::new();
        for contribution in &self.contributions {
            let error = |message: &str| {
                ReplayError::InvalidInput(format!("contribution {:?}: {message}", contribution.id))
            };
            if contribution.amount <= Decimal::ZERO {
                return Err(error("amount must be positive"));
            }
            if contribution.purchase_budget <= Decimal::ZERO {
                return Err(error("purchase_budget must be positive"));
            }
            for (field, value) in [
                ("amount", contribution.amount),
                ("purchase_budget", contribution.purchase_budget),
            ] {
                check_posting_precision(field, value).map_err(|message| error(&message))?;
            }
            if contribution.purchase_budget > contribution.amount {
                return Err(error("purchase_budget exceeds amount"));
            }
            if !ids.insert(&contribution.id) {
                return Err(error("duplicate contribution id"));
            }
            if contribution.time > final_close {
                return Err(error("time is after the final candle close"));
            }
        }
        Ok(())
    }

    /// Credit by time. The stable sort keeps input order for equal times.
    pub(crate) fn credit_order(&self) -> Vec<&Contribution> {
        let mut ordered = self.contributions.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|contribution| contribution.time);
        ordered
    }
}
