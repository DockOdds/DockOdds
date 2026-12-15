import { $, badge, button, dateTime, element, money, newRequestId, notice, number, run, setCountBadge } from "./ui.js";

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

export function accaRequest({ book, sport, league, stake, task_id }) {
  return { book, sport, league, stake, task_id, ...accaRules() };
}

export function clearAccas() {
  $("acca-list").replaceChildren();
  setCountBadge("acca-count", 0);
  notice("acca-status");
}

export function showAccas(board, leagueLabel, log) {
  const { accas, fixtures, limited, mapped_exchange } = board;
  const messages = [fixtures + (fixtures === 1 ? " eligible fixture." : " eligible fixtures.")];
  if (mapped_exchange) messages.push("Lay prices from " + mapped_exchange + ".");
  if (limited) messages.push("Partial results. Choose a league or tighten the per-leg filters to narrow the search.");
  if (fixtures < Number($("acca-legs").value)) {
    messages.push("Too few distinct fixtures with current saved prices for this number of legs.");
  } else if (!accas.length) {
    messages.push("No combinations met these filters at one bookmaker.");
  }
  setCountBadge("acca-count", accas.length);
  notice("acca-status", messages.join(" "), "info");
  $("acca-list").replaceChildren(...accas.map((acca, index) => accaRow(acca, leagueLabel, index === 0, log)));
}

function accaRow(acca, leagueLabel, open, log) {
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
  summary.append(prices, element("span", acca.legs.map(leg => leg.selection).join(" · "), "acca-picks"));
  if (acca.mapped_from) summary.append(badge("Back prices from " + acca.mapped_from, "warn"));
  if (acca.legs.some(leg => leg.available == null)) summary.append(badge("Check liquidity", "warn"));
  details.append(summary);
  appendLegs(details, acca, leagueLabel);
  if (log) {
    const id = newRequestId();
    const save = button("Log acca and complete to-do", () =>
      run(save, "acca-status", () => log(acca, id)), "primary full-width");
    details.append(save);
  }
  row.append(details);
  return row;
}

export function appendLegs(details, acca, leagueLabel) {
  for (const leg of acca.legs) {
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
    item.append(info, quotes);
    details.append(item);
  }
}
