//! ============================================================================
//! Module:      crate::odds::accas::combinations
//! Purpose:     Rank distinct-fixture accumulators by combined decimal odds gap.
//! Details:     Search close legs first, retain only the best requested rows and
//!              report incomplete searches when the work budget is exhausted.
//! ============================================================================

use std::cmp::Ordering;

use serde::Serialize;

use super::{Leg, Request, gap};

const MAX_VISITS: usize = 5_000_000;

#[derive(Serialize)]
pub(super) struct Acca {
    legs: Vec<Leg>,
    back: f64,
    lay_product: f64,
    gap: f64,
    mapped_from: Option<String>,
    #[serde(skip)]
    unchecked: usize,
}

struct Finder<'a> {
    input: &'a Request,
    limit: usize,
    visits_left: usize,
    monotone: bool,
    best: Vec<Acca>,
}

/// Compare eligible quotes up to the configured result limit.
/// Returns the closest combinations and whether the search ended early.
pub(super) fn closest(mut quotes: Vec<Leg>, input: &Request, limit: usize) -> (Vec<Acca>, bool) {
    quotes.sort_by(|a, b| {
        gap(a.back, a.lay)
            .total_cmp(&gap(b.back, b.lay))
            .then_with(|| a.available.is_none().cmp(&b.available.is_none()))
            .then_with(|| a.fixture.starts_at.cmp(&b.fixture.starts_at))
            .then_with(|| a.fixture.id.cmp(&b.fixture.id))
            .then_with(|| a.selection.cmp(&b.selection))
    });
    // A crossed price can cancel an earlier spread. Only prune partial gaps
    // when every remaining multiplication moves the products further apart.
    let monotone = quotes.iter().all(|leg| leg.lay >= leg.back)
        || quotes.iter().all(|leg| leg.lay <= leg.back);
    let mut finder = Finder {
        input,
        limit,
        visits_left: MAX_VISITS,
        monotone,
        best: Vec::with_capacity(limit),
    };
    let mut picked = Vec::with_capacity(input.legs);
    let complete = finder.extend(&quotes, &mut picked, 1.0, 1.0);
    (finder.best, !complete)
}

impl Finder<'_> {
    /// Extend a partial product using only earlier quotes to avoid permutations.
    /// Depth is bounded by the validated leg count. False signals an exhausted budget.
    fn extend<'a>(
        &mut self,
        pool: &'a [Leg],
        picked: &mut Vec<&'a Leg>,
        back: f64,
        lay: f64,
    ) -> bool {
        let needed = self.input.legs.saturating_sub(picked.len());
        for (index, leg) in pool.iter().enumerate().skip(needed.saturating_sub(1)) {
            if self.visits_left == 0 {
                return false;
            }
            self.visits_left -= 1;
            let cutoff = self.cutoff();
            if self.monotone && gap(leg.back, leg.lay) > cutoff {
                break;
            }
            if picked
                .iter()
                .any(|other| other.feed != leg.feed || other.fixture.id == leg.fixture.id)
            {
                continue;
            }
            let next_back = back * leg.back;
            let next_lay = lay * leg.lay;
            if self.monotone && gap(next_back, next_lay) > cutoff {
                continue;
            }
            picked.push(leg);
            if needed == 1 {
                self.consider(picked, next_back, next_lay);
            } else if let Some(earlier) = pool.get(..index)
                && !self.extend(earlier, picked, next_back, next_lay)
            {
                return false;
            }
            picked.pop();
        }
        true
    }

    /// Tighten the requested maximum once all result slots have been filled.
    fn cutoff(&self) -> f64 {
        let maximum = self.input.max_gap.unwrap_or(f64::INFINITY);
        if self.best.len() == self.limit
            && let Some(last) = self.best.last()
        {
            return maximum.min(last.gap);
        }
        maximum
    }

    /// Keep qualifying products in gap order, favouring known depth on ties.
    /// Clone and order legs by kickoff only when the row will be displayed.
    fn consider(&mut self, picked: &[&Leg], back: f64, lay_product: f64) {
        let difference = gap(back, lay_product);
        if difference > self.cutoff()
            || (back < self.input.min_combined && gap(back, self.input.min_combined) > 0.0)
        {
            return;
        }
        let unchecked = picked.iter().filter(|leg| leg.available.is_none()).count();
        let position = self.best.partition_point(|row| {
            row.gap
                .total_cmp(&difference)
                .then(row.unchecked.cmp(&unchecked))
                != Ordering::Greater
        });
        if position >= self.limit {
            return;
        }
        if self.best.len() == self.limit {
            self.best.pop();
        }
        let mut legs: Vec<Leg> = picked.iter().copied().cloned().collect();
        legs.sort_by_key(|leg| leg.fixture.starts_at);
        self.best.insert(
            position,
            Acca {
                mapped_from: legs.first().and_then(|leg| leg.mapped_from.clone()),
                legs,
                back,
                lay_product,
                gap: difference,
                unchecked,
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use chrono::Utc;
    use serde_json::json;

    use super::*;
    use crate::ledger::Fixture;

    /// Build a saved selection with known liquidity on the same bookmaker feed.
    fn leg(id: &str, back: f64, lay: f64) -> Leg {
        Leg {
            fixture: Fixture {
                id: id.into(),
                league: "soccer_epl".into(),
                starts_at: Utc::now(),
            },
            event: id.into(),
            selection: "Home".into(),
            back,
            lay,
            available: Some(25.0),
            feed: "coral".into(),
            mapped_from: None,
        }
    }

    #[test]
    fn crossed_prices_can_cancel_a_spread_outside_the_singles_cutoff() {
        let request = serde_json::from_value(json!({
            "book": "coral", "legs": 2, "max_gap": 0.0, "min_combined": 6.0
        }))
        .unwrap();
        let quotes = vec![
            leg("a", 2.0, 2.01),
            leg("b", 1.5, 1.51),
            leg("c", 2.0, 2.4),
            leg("d", 3.0, 2.5),
        ];
        let (best, limited) = closest(quotes, &request, 1);
        assert!(!limited);
        assert_eq!(best.len(), 1);
        assert_eq!(best[0].back, 6.0);
        assert_eq!(best[0].lay_product, 6.0);
        assert_eq!(best[0].gap, 0.0);
    }

    #[test]
    fn never_combine_two_outcomes_of_one_fixture_or_mix_feeds() {
        let request = serde_json::from_value(json!({"book": "coral", "legs": 2})).unwrap();
        let mut away = leg("a", 2.0, 2.0);
        away.selection = "Away".into();
        let mut mapped = leg("b", 2.0, 2.0);
        mapped.feed = "skybet".into();
        let quotes = vec![leg("a", 2.0, 2.0), away, mapped, leg("c", 1.5, 1.6)];
        let (best, _) = closest(quotes, &request, 10);
        assert_eq!(best.len(), 2);
        assert!(best.iter().all(|row| row.gap == 0.2));
    }

    #[test]
    fn rank_complete_products_before_limiting_and_prefer_known_depth_on_ties() {
        let request = serde_json::from_value(json!({"book": "coral", "legs": 2})).unwrap();
        let mut unknown = leg("a", 8.0, 8.0);
        unknown.available = None;
        let quotes = vec![
            unknown,
            leg("b", 2.0, 2.01),
            leg("c", 1.5, 1.52),
            leg("d", 1.97, 2.0),
        ];
        let (best, _) = closest(quotes, &request, 2);
        assert_eq!(best.len(), 2);
        assert_eq!(best[0].gap, 0.0552);
        assert_eq!(best[1].gap, 0.08);
        assert_eq!(best[1].unchecked, 0);
    }
}
