import { $, badge, dateTime, element, money, notice, number, setCountBadge } from "./ui.js";

const odds = new Intl.NumberFormat("en-GB", {
  minimumFractionDigits: 2, maximumFractionDigits: 6,
});

// Accas share the saved search scope but have independent odds limits.
export function accaRequest({ book, sport, league, stake }) {
  return {
    book, sport, league, stake,
    legs: Number($("acca-legs").value),
    min_leg: number("acca-min-leg"),
    min_combined: number("acca-min-combined"),
    max_leg_gap: number("acca-leg-gap"),
    max_gap: number("acca-gap"),
    verified_only: $("acca-verified").checked,
  };
}

export function clearAccas() {
  $("acca-list").replaceChildren();
  setCountBadge("acca-count", 0);
  notice("acca-status");
}

export function showAccas(board, leagueLabel) {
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
  $("acca-list").replaceChildren(...accas.map((acca, index) => accaRow(acca, leagueLabel, index === 0)));
}

function accaRow(acca, leagueLabel, open) {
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
  row.append(details);
  return row;
}
