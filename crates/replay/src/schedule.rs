//! Contribution credits and the one planned purchase each credit creates.
//!
//! Entries are credited by time, using input order to break ties. Each
//! purchase uses its own budget for sizing, while the portfolio's current cash
//! covers the cost and the fee.

use std::collections::BTreeSet;

use chrono::{DateTime, Utc};
use rust_decimal::Decimal;
use serde::Deserialize;

use crate::{
    ReplayError,
    arithmetic::has_posting_precision,
    input::{read_decimal, read_timestamp},
    result::{EventId, PlannedPurchaseSummary, PurchaseLinks, PurchaseOutcome},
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
    pub time: DateTime<Utc>,
    pub amount: Decimal,
    pub purchase_budget: Decimal,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ContributionInput {
    id: String,
    #[serde(deserialize_with = "read_timestamp")]
    time: DateTime<Utc>,
    amount: String,
    purchase_budget: String,
}

impl TryFrom<ContributionInput> for Contribution {
    type Error = String;

    fn try_from(input: ContributionInput) -> Result<Self, Self::Error> {
        let subject = format!("contribution {:?}", input.id);
        Ok(Self {
            id: input.id,
            time: input.time,
            amount: read_decimal(&input.amount, &subject, "amount")?,
            purchase_budget: read_decimal(&input.purchase_budget, &subject, "purchase_budget")?,
        })
    }
}

impl ContributionFile {
    pub(crate) fn credit_order(
        &self,
        final_close: DateTime<Utc>,
    ) -> Result<Vec<&Contribution>, ReplayError> {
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
                if !has_posting_precision(value) {
                    return Err(error(&format!(
                        "{field} must have at most 8 decimal places"
                    )));
                }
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
        let mut ordered = self.contributions.iter().collect::<Vec<_>>();
        ordered.sort_by_key(|contribution| contribution.time);
        Ok(ordered)
    }
}

pub(crate) struct PlannedPurchase {
    pub links: PurchaseLinks,
    pub budget: Decimal,
    pub state: PurchaseState,
}

pub(crate) enum PurchaseState {
    Waiting(Option<EventId>),
    BuyRequested(EventId),
    Finished(PurchaseOutcome),
}

impl PlannedPurchase {
    pub fn into_summary(self) -> PlannedPurchaseSummary {
        let outcome = match self.state {
            PurchaseState::Waiting(last_decision_id) => {
                PurchaseOutcome::WaitingAtEndOfReplay { last_decision_id }
            }
            PurchaseState::Finished(outcome) => outcome,
            PurchaseState::BuyRequested(_) => {
                unreachable!("the next open or final close resolves every buy request")
            }
        };
        PlannedPurchaseSummary {
            links: self.links,
            purchase_budget: self.budget,
            outcome,
        }
    }
}
