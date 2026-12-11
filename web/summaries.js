import { $, accountName, api, bookName, dateTime, element, money, notice } from "./ui.js";

const monthFormat = new Intl.DateTimeFormat("en-GB", { month: "short", year: "numeric", timeZone: "UTC" });
const pounds = pence => money(pence / 100);

export function setupSummaries(workspace) {
  let revision = 0;
  return async function load() {
    const started = ++revision;
    try {
      const report = await api("/api/ledger");
      const current = workspace();
      if (revision !== started || !current) return;
      renderTotals(report);
      renderMonths(report);
      renderVenues(current, report.withdrawals);
      renderManual(current, report.manual);
      notice("summary-status");
    } catch (error) {
      if (revision === started) notice("summary-status", error.message, true);
    }
  };
}

function renderTotals(report) {
  const openNote = count(report.open.length, "open bet")
    + (report.unpriced_open ? " · " + report.unpriced_open + " without an estimate" : "");
  const totals = [
    ["Settled profit and loss", report.realised_pence, count(report.realised_count, "settled entry", "settled entries")],
    ["Expected from open bets", report.open_expected_pence, openNote],
    ["Settled + open estimates", report.overall_pence, "Settled profit and loss plus expected value from open bets"],
    ["To withdraw", report.pending_withdrawal_pence, count(report.withdrawals.length, "pending withdrawal")],
  ];
  showTotals("summary-totals", totals);
}

function showTotals(id, totals) {
  $(id).replaceChildren(...totals.map(([label, amount, detail]) => {
    const cell = element("div");
    const value = element("dd", pounds(amount));
    if (detail) value.append(element("small", detail));
    cell.append(element("dt", label), value);
    return cell;
  }));
}

function renderManual(workspace, manual) {
  showTotals("summary-manual-totals", [
    ["Settled manual profit and loss", manual.realised_pence],
    ["Expected from open manual bets", manual.open_expected_pence],
  ]);
  const rows = manual.recent.map(entry => {
    const row = element("li", null, "row");
    const detail = element("div");
    const label = entry.realised ? "Settled" : "Expected";
    detail.append(
      element("strong", entry.event),
      element("span", [entry.book && bookName(workspace, entry.book), dateTime(entry.logged_at), label].filter(Boolean).join(" · "), "muted"),
    );
    row.append(detail, element("strong", entry.amount_pence == null ? "No estimate" : pounds(entry.amount_pence), "amount"));
    return row;
  });
  $("summary-manual-items").replaceChildren(...(rows.length ? rows : [element("li", "No manually logged items.", "muted")]));
}

function renderMonths(report) {
  const scale = Math.max(1, ...report.months.map(month => Math.abs(month.net_pence)));
  $("summary-months").replaceChildren(...report.months.map(month => {
    const item = element("li", null, "summary-month");
    const bars = element("span", null, "summary-bars");
    bars.setAttribute("aria-hidden", "true");
    for (const amount of [Math.max(0, -month.net_pence), Math.max(0, month.net_pence)]) {
      const bar = element("meter");
      bar.max = scale;
      bar.value = amount;
      bars.append(bar);
    }
    const number = element("strong", pounds(month.net_pence), "amount");
    number.title = count(month.entries, "settled entry", "settled entries");
    item.append(element("span", monthFormat.format(new Date(month.start))), bars, number);
    return item;
  }));
  notice("summary-older", report.compacted_count
    ? pounds(report.compacted_pence) + " in carried-forward totals is included in settled profit and loss. Those entries have no month breakdown."
    : "");
}

function renderVenues(workspace, withdrawals) {
  const venues = new Map();
  for (const entry of withdrawals) {
    const key = JSON.stringify([entry.venue, entry.account]);
    const group = venues.get(key) ?? { name: accountName(workspace, entry.venue, entry.account), amount: 0, entries: 0 };
    group.amount += entry.amount_pence;
    group.entries += 1;
    venues.set(key, group);
  }
  const sorted = [...venues.values()].sort((a, b) => b.amount - a.amount || a.name.localeCompare(b.name));
  const rows = sorted.map(group => {
    const row = element("li", null, "row");
    const label = element("div");
    label.append(element("strong", group.name), element("span", count(group.entries, "pending withdrawal"), "muted"));
    row.append(label, element("strong", pounds(group.amount), "amount"));
    return row;
  });
  $("summary-venues").replaceChildren(...(rows.length ? rows : [element("li", "Nothing to withdraw.", "muted")]));
}

function count(total, singular, plural = singular + "s") {
  return total + " " + (total === 1 ? singular : plural);
}
