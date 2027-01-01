import {
  $, amountClass, badge, button, copyText, dateTime, element, money, newRequestId, notice, number,
  run, setCountBadge, signedMoney,
} from "./ui.js";

const odds = new Intl.NumberFormat("en-GB", {
  minimumFractionDigits: 2, maximumFractionDigits: 6,
});

// Reuse the same inputs and bounds for the search and each type of to-do.
export function accaRules(prefix = "") {
  return {
    legs: Number($(prefix + "acca-legs").value),
    min_leg: number(prefix + "acca-min-leg"),
    min_combined: number(prefix + "acca-min-combined"),
    max_leg_gap: number(prefix + "acca-leg-gap"),
    max_gap: number(prefix + "acca-gap"),
    verified_only: $(prefix + "acca-verified").checked,
  };
}

// Task limits can be tightened during a search. Restore all bounds on close.
export function setAccaRules(rules) {
  $("acca-legs").value = String(rules?.legs ?? 3);
  $("acca-legs").disabled = Boolean(rules);
  for (const [id, value] of [["acca-min-leg", rules?.min_leg], ["acca-min-combined", rules?.min_combined]]) {
    $(id).min = value ?? 1;
    $(id).value = value ?? "1.0";
  }
  for (const [id, value] of [["acca-leg-gap", rules?.max_leg_gap], ["acca-gap", rules?.max_gap]]) {
    $(id).max = value ?? 10000;
    $(id).value = value ?? "";
    $(id).required = value != null;
  }
  $("acca-verified").checked = Boolean(rules?.verified_only);
  $("acca-verified").disabled = Boolean(rules?.verified_only);
}

export function accaRequest({ book, sport, league, stake, task_id, mode, boost_pct }) {
  const isBoost = mode === "boost";
  const moneyBackEnabled = !isBoost && $("acca-money-back")?.checked;
  const money_back = moneyBackEnabled ? {
    refund_amount: number("acca-mb-refund") ?? stake ?? 10,
    retention_pct: number("acca-mb-retention") ?? 75,
    trigger_probability_pct: null,
    sequential_only: Boolean($("acca-mb-sequential")?.checked),
  } : null;
  return {
    book,
    sport,
    league,
    stake,
    task_id,
    mode: isBoost ? "boost" : (mode === "freebet" ? "freebet" : "qualifying"),
    boost_pct: isBoost ? boost_pct : null,
    money_back,
    ...accaRules(),
  };
}

export function clearAccas() {
  $("acca-list").replaceChildren();
  setCountBadge("acca-count", 0);
  notice("acca-status");
}

export function showAccas(board, leagueLabel, log, openInCatcher = null, { synced = false, providerLabel = "" } = {}) {
  const {
    accas,
    fixtures,
    limited,
    provider,
    exchange_linked,
    mapped_exchange,
    feed_linked,
    mapped_from,
    deadline_passed,
    saved_snapshots = 0,
    fresh_snapshots = 0,
    expired_fixtures = 0,
    filtered_fixtures = 0,
  } = board;
  const mbActive = Boolean($("acca-money-back")?.checked) && $("match-mode")?.value !== "boost";
  const boostActive = $("match-mode")?.value === "boost";
  const legsNeeded = Number($("acca-legs").value);
  $("acca-title").textContent = mbActive
    ? "Best Money Back accas"
    : boostActive
      ? "Highest-profit boosted accas"
      : "Closest accas";
  setCountBadge("acca-count", accas.length);
  $("acca-list").replaceChildren(...accas.map((acca, index) => accaRow(acca, leagueLabel, index === 0, log, openInCatcher)));

  if (deadline_passed) {
    notice("acca-status", "This to-do's deadline has passed.", true);
    return;
  }
  if (provider === "manual") {
    notice("acca-status", "Manual entry mode has no saved odds. Choose an odds provider in Settings to search accas.", "info");
    return;
  }
  if (exchange_linked === false) {
    notice("acca-status", (providerLabel || "This provider") + " has no feed for your lay exchange. Choose a matched exchange or switch odds supplier on the left.", "info");
    return;
  }
  if (feed_linked === false) {
    notice("acca-status", "No direct feed for this bookmaker and sport. Link a similar bookmaker or switch odds supplier on the left.", "info");
    return;
  }

  const messages = [
    (synced && accas.length ? "Synced — " : "")
    + fixtures + (fixtures === 1 ? " eligible fixture." : " eligible fixtures."),
  ];
  if (mapped_from) messages.push("Back prices from " + mapped_from + ".");
  if (mapped_exchange) messages.push("Lay prices from " + mapped_exchange + ".");
  if (mbActive) messages.push("Ranked by highest sequential Lock-In profit & No-Lay EV.");
  if (boostActive) messages.push("Ranked by highest guaranteed sequential boosted profit.");
  if (limited) messages.push("Partial results. Choose a league or tighten the per-leg filters to narrow the search.");

  if (fixtures === 0) {
    if (filtered_fixtures > 0) {
      messages.push(
        filtered_fixtures + (filtered_fixtures === 1 ? " fresh fixture was" : " fresh fixtures were")
        + " excluded by your acca filters. Lower min leg odds, widen max leg gap, or uncheck confirmed liquidity.",
      );
    } else if (expired_fixtures > 0 || (saved_snapshots > 0 && fresh_snapshots === 0)) {
      messages.push("Saved odds have expired. Click Get fresh matches to refresh current prices.");
    } else {
      const via = providerLabel ? " on " + providerLabel : "";
      messages.push(
        (synced ? "Synced — no upcoming paired prices found" : "No saved odds found")
        + via + " yet. Click Get fresh matches to fetch current prices, or pick a similar bookmaker / supplier on the left.",
      );
    }
  } else if (fixtures < legsNeeded) {
    messages.push(
      "Too few distinct fixtures with current saved prices for " + legsNeeded
      + " legs. Try choosing all leagues or clicking Get fresh matches.",
    );
  } else if (!accas.length) {
    messages.push(mbActive && $("acca-mb-sequential")?.checked
      ? "No non-overlapping combinations met these filters. Uncheck non-overlapping kickoffs or widen filters."
      : "No combinations met these filters at one bookmaker.");
  }
  notice("acca-status", messages.join(" "), synced && accas.length ? "success" : "info");
}

function accaRow(acca, leagueLabel, open, log, openInCatcher) {
  const row = element("li");
  const details = element("details");
  details.open = open;
  const summary = element("summary");
  const prices = element("span", null, "acca-prices");
  prices.append(
    element("strong", "Back " + odds.format(acca.back)),
    element("span", "Lay product " + odds.format(acca.lay_product)),
    badge("Gap " + odds.format(acca.gap), "accent"),
  );
  if (acca.money_back) {
    const mb = acca.money_back;
    const lock = mb.lock_in_profit_pence / 100;
    const ev = mb.no_lay_ev_pence / 100;
    prices.append(
      badge("Lock-in " + signedMoney(lock), lock >= 0 ? "good" : "bad"),
      badge("No-lay EV " + signedMoney(ev), ev >= 0 ? "good" : "warn"),
      badge("1-loss " + mb.p_one_loss_pct.toFixed(1) + "%", "neutral"),
      badge(mb.sequential_ok ? "Sequential OK" : "Overlapping kickoffs", mb.sequential_ok ? "good" : "warn"),
    );
  }
  if (acca.boost) {
    const b = acca.boost;
    const seq = b.sequential_profit_pence / 100;
    const comb = b.combined_profit_pence / 100;
    prices.append(
      badge("+" + b.boost_pct + "% → " + odds.format(b.boosted_back), "accent"),
      badge("Seq profit " + signedMoney(seq), seq >= 0 ? "good" : "bad"),
      badge("Combined " + signedMoney(comb), comb >= 0 ? "good" : "warn"),
      badge(b.sequential_ok ? "Sequential OK" : "Overlapping kickoffs", b.sequential_ok ? "good" : "warn"),
    );
  }
  summary.append(prices, element("span", acca.legs.map(leg => leg.selection).join(" · "), "acca-picks"));
  if (acca.mapped_from) summary.append(badge("Back prices from " + acca.mapped_from, "warn"));
  if (acca.legs.some(leg => leg.available == null)) summary.append(badge("Check liquidity", "warn"));
  details.append(summary);
  appendLegs(details, acca, leagueLabel);
  const actions = element("div", null, "actions acca-actions");
  if (openInCatcher) {
    actions.append(button("Open in Acca Catcher →", () => openInCatcher(acca), "small"));
  }
  if (log) {
    const id = newRequestId();
    const save = button("Log acca and complete to-do", () =>
      run(save, "acca-status", () => log(acca, id)), "primary small");
    actions.append(save);
  }
  if (actions.childElementCount) details.append(actions);
  row.append(details);
  return row;
}

export function appendLegs(details, acca, leagueLabel) {
  const plans = acca.money_back?.legs_plan ?? acca.boost?.legs_plan ?? [];
  acca.legs.forEach((leg, idx) => {
    const item = element("div", null, "acca-leg");
    const info = element("div");
    info.append(
      element("strong", leg.selection),
      element("span", leg.event),
      element("small", leagueLabel(leg.fixture.league) + " · " + dateTime(leg.fixture.starts_at)),
    );
    const quotes = element("div", null, "acca-quotes");
    quotes.append(
      element("span", "Back " + odds.format(leg.back) + " · Lay " + odds.format(leg.lay)),
      element("small", leg.available == null ? "Check liquidity" : money(leg.available) + " available"),
    );
    const plan = plans[idx];
    if (plan) {
      const planRow = element("div", null, "calc-plan-actions");
      const c0 = button(
        "Lay " + money(plan.lay_if_0_losses),
        () => copyText(plan.lay_if_0_losses.toFixed(2), c0),
        "calc-copy",
      );
      planRow.append(c0);
      if (plan.lay_if_1_loss > 0) {
        const c1 = button(
          "If 1 loss: " + money(plan.lay_if_1_loss),
          () => copyText(plan.lay_if_1_loss.toFixed(2), c1),
          "calc-copy",
        );
        planRow.append(c1);
      }
      quotes.append(planRow);
    }
    item.append(info, quotes);
    details.append(item);
  });
}
