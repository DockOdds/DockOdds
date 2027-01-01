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
    calculator::{Calculation, Prices, pence, valid_boost_pct},
    server::{Error, Result},
    settings::MAX_ODDS_BOUND,
};

const MIN_LEGS: usize = 2;
const MAX_LEGS: usize = 6;
const MIN_ODDS: f64 = 1.0;

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct AccaRules {
    pub legs: usize,
    #[serde(default = "minimum")]
    pub min_leg: f64,
    #[serde(default = "minimum")]
    pub min_combined: f64,
    pub max_leg_gap: Option<f64>,
    pub max_gap: Option<f64>,
    #[serde(default)]
    pub verified_only: bool,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Serialize)]
pub struct Filters {
    pub min_back: Option<f64>,
    pub max_back: Option<f64>,
    pub max_liability: Option<f64>,
    pub min_liquidity: Option<f64>,
}

/// Default to the lowest permitted filter value for either back-odds minimum.
fn minimum() -> f64 {
    MIN_ODDS
}

impl AccaRules {
    /// Validate both saved offer requirements and standalone search limits.
    /// Returns HTTP 400 for unbounded leg counts, minimum odds or spreads.
    pub fn validate(self) -> Result<()> {
        if !(MIN_LEGS..=MAX_LEGS).contains(&self.legs) {
            return Err(Error::bad("Choose between 2 and 6 legs."));
        }
        if !(MIN_ODDS..=MAX_ODDS_BOUND).contains(&self.min_leg)
            || !(MIN_ODDS..=MAX_ODDS_BOUND).contains(&self.min_combined)
        {
            return Err(Error::bad("Minimum odds must be between 1 and 10,000."));
        }
        for gap in [self.max_leg_gap, self.max_gap].into_iter().flatten() {
            if !(0.0..=MAX_ODDS_BOUND).contains(&gap) {
                return Err(Error::bad("Maximum gaps must be between 0 and 10,000."));
            }
        }
        Ok(())
    }

    /// Allow a narrower search while keeping every saved accumulator requirement.
    pub fn permits(self, requested: Self) -> bool {
        self.legs == requested.legs
            && requested.min_leg >= self.min_leg
            && requested.min_combined >= self.min_combined
            && self
                .max_leg_gap
                .is_none_or(|limit| requested.max_leg_gap.is_some_and(|gap| gap <= limit))
            && self
                .max_gap
                .is_none_or(|limit| requested.max_gap.is_some_and(|gap| gap <= limit))
            && (!self.verified_only || requested.verified_only)
    }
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
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub boost_pct: Option<f64>,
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
        if self.boost_pct.is_some_and(|pct| !valid_boost_pct(pct)) {
            return Err(Error::bad(
                "Enter a profit boost percentage above 0% and up to 1,000%.",
            ));
        }
        self.filters.validate()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculator::{Mode, calculate};

    #[test]
    fn saved_acca_rules_allow_only_tighter_filters() {
        let rules = AccaRules {
            legs: 3,
            min_leg: 1.0,
            min_combined: 4.0,
            max_leg_gap: Some(0.05),
            max_gap: Some(0.25),
            verified_only: true,
        };
        assert!(rules.validate().is_ok());
        assert!(rules.permits(AccaRules {
            max_gap: Some(0.0),
            ..rules
        }));
        assert!(!rules.permits(AccaRules { legs: 2, ..rules }));
        assert!(!rules.permits(AccaRules {
            min_combined: 3.0,
            ..rules
        }));
        assert!(!rules.permits(AccaRules {
            max_leg_gap: None,
            ..rules
        }));
        assert!(!rules.permits(AccaRules {
            verified_only: false,
            ..rules
        }));
    }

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
            boost_pct: 0.0,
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
