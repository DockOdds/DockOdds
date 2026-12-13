//! ============================================================================
//! Module:      crate::tasks::requirements
//! Purpose:     Offer eligibility filters and task plan validation.
//! Details:     Enforces decimal odds, liability, and lay liquidity bounds when
//!              evaluating candidate matches against a to-do's requirements.
//! ============================================================================

use chrono::NaiveDate;
use serde::{Deserialize, Serialize};

#[cfg(test)]
use crate::football::league_name;
use crate::{
    calculator::{Calculation, Prices, pence},
    server::{Error, Result},
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Filters {
    pub min_back: Option<f64>,
    pub max_back: Option<f64>,
    pub max_liability: Option<f64>,
    pub min_liquidity: Option<f64>,
}

impl Filters {
    /// Validates optional odds, liability, and liquidity bounds.
    pub fn validate(self) -> Result<()> {
        if [self.min_back, self.max_back]
            .into_iter()
            .flatten()
            .any(|value| !(1.01..=10_000.0).contains(&value))
            || self
                .min_back
                .zip(self.max_back)
                .is_some_and(|(min, max)| min > max)
        {
            return Err(Error::bad("Enter a valid decimal back-odds range."));
        }
        if [self.max_liability, self.min_liquidity]
            .into_iter()
            .flatten()
            .any(|value| !(0.01..=10_000_000.0).contains(&value))
        {
            return Err(Error::bad(
                "Enter a positive liability or liquidity limit up to £10,000,000.",
            ));
        }
        Ok(())
    }

    /// Checks whether a candidate price and hedge result satisfy all configured filters.
    pub fn allows_prices(self, prices: Prices, result: &Calculation) -> bool {
        self.min_back.is_none_or(|min| prices.back >= min)
            && self.max_back.is_none_or(|max| prices.back <= max)
            && self
                .max_liability
                .is_none_or(|max| pence(result.liability) <= pence(max))
    }

    /// Returns the minimum required exchange lay liquidity in pounds.
    pub fn required_size(self, result: &Calculation) -> f64 {
        result.lay_stake.max(self.min_liquidity.unwrap_or_default())
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Plan {
    pub league: Option<String>,
    pub due: Option<NaiveDate>,
    pub offer_id: Option<String>,
    #[serde(default)]
    pub filters: Filters,
    #[serde(default)]
    pub free_stake_returned: bool,
}

impl Plan {
    /// Validates the plan against the built-in default league table (unit tests only).
    #[cfg(test)]
    pub fn validate(&self) -> Result<()> {
        self.validate_with(|id| league_name(id).is_some())
    }

    /// Validates the plan's optional league using `allowed` and checks all numeric filters.
    pub fn validate_with(&self, allowed: impl Fn(&str) -> bool) -> Result<()> {
        if self.league.as_deref().is_some_and(|id| !allowed(id)) {
            return Err(Error::bad("Choose a supported sport league."));
        }
        self.filters.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculator::{Mode, calculate};

    #[test]
    fn validates_filter_ranges_and_bounds() {
        let ok = Filters {
            min_back: Some(2.0),
            max_back: Some(5.0),
            max_liability: Some(50.0),
            min_liquidity: Some(15.0),
        };
        assert!(ok.validate().is_ok());

        assert!(
            Filters {
                min_back: Some(5.0),
                max_back: Some(2.0),
                ..Filters::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Filters {
                min_back: Some(1.0),
                ..Filters::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Filters {
                max_liability: Some(0.0),
                ..Filters::default()
            }
            .validate()
            .is_err()
        );
        assert!(
            Filters {
                min_liquidity: Some(10_000_001.0),
                ..Filters::default()
            }
            .validate()
            .is_err()
        );
    }

    #[test]
    fn filters_prices_and_calculates_required_lay_size() {
        let prices = Prices {
            back: 3.0,
            lay: 3.1,
            stake: 10.0,
            commission: 2.0,
            mode: Mode::Qualifying,
            stake_returned: false,
        };
        let result = calculate(prices).unwrap();
        let filters = Filters {
            min_back: Some(2.5),
            max_back: Some(3.5),
            max_liability: Some(25.0),
            min_liquidity: Some(12.0),
        };
        assert!(filters.allows_prices(prices, &result));
        assert_eq!(filters.required_size(&result), 12.0);

        let tight_liability = Filters {
            max_liability: Some(10.0),
            ..filters
        };
        assert!(!tight_liability.allows_prices(prices, &result));
    }

    #[test]
    fn plan_validates_league_keys() {
        let valid = Plan {
            league: Some("soccer_epl".into()),
            ..Plan::default()
        };
        assert!(valid.validate().is_ok());

        let invalid = Plan {
            league: Some("unknown_league".into()),
            ..Plan::default()
        };
        assert!(invalid.validate().is_err());
    }
}
