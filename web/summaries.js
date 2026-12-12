import {
  $, accountName, amountClass, api, badge, bookName, dateTime, element, modeName, money,
  notice, signedMoney,
} from "./ui.js";

const monthFormat = new Intl.DateTimeFormat("en-GB", { month: "short", year: "numeric", timeZone: "UTC" });
const pounds = pence => money(pence / 100);
const signedPounds = pence => signedMoney(pence / 100);

export function setupSummaries(workspace) {
  let revision = 0;
  return async function load() {
    const started = ++revision;
    try {
      const [report, calculations] = await Promise.all([api("/api/ledger"), api("/api/calculations")]);
      const current = workspace();
      if (revision !== started || !current) return;
      renderTotals(report);
      renderActivity(report);
      renderMonths(report);
      renderVenues(current, report.withdrawals);
      renderManual(current, report.manual);
      renderCalculations(calculations);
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
    ["Settled profit and loss", report.realised_pence, count(report.realised_count, "settled entry", "settled entries"), true],
    ["Expected from open bets", report.open_expected_pence, openNote, true],
    ["Settled + open estimates", report.overall_pence, "Settled profit and loss plus open estimates", true],
    ["To withdraw", report.pending_withdrawal_pence, count(report.withdrawals.length, "pending withdrawal"), false],
  ];
  showTotals("summary-totals", totals);
}

function showTotals(id, totals) {
  $(id).replaceChildren(...totals.map(([label, pence, detail, signed]) => {
    const cell = element("div");
    const value = element("dd", signed ? signedPounds(pence) : pounds(pence), signed ? amountClass(pence / 100) : "amount");
    if (detail) value.append(element("small", detail));
    cell.append(element("dt", label), value);
    return cell;
  }));
}

function renderActivity(report) {
  const activity = report.activity ?? {
    this_week: 0, last_7_days: 0, last_30_days: 0, active_days_30d: 0, bets_per_week: 0, last_logged_at: null,
  };
  const attention = report.open.length + report.withdrawals.length;
  const attentionDetail = count(report.open.length, "open bet")
    + " · " + count(report.withdrawals.length, "withdrawal");
  const avgDays = activity.last_30_days > 0
    ? "~every " + (30 / activity.last_30_days).toFixed(1) + " days"
    : "No bets in last 30 days";
  const lastNote = activity.last_logged_at ? "Last bet " + dateTime(activity.last_logged_at) : "No bets logged yet";
  const cells = [
    ["Bet log items", String(attention), attentionDetail],
    ["Bets this week", String(activity.this_week), "Mon–Sun · " + activity.last_7_days + " in last 7 days"],
    ["Bets (last 30 days)", String(activity.last_30_days), "Across " + count(activity.active_days_30d, "active day")],
    ["Cadence", activity.bets_per_week.toFixed(1) + " / wk", avgDays + " · " + lastNote],
  ];
  $("summary-activity").replaceChildren(...cells.map(([label, text, detail]) => {
    const cell = element("div");
    const value = element("dd", text, "amount");
    if (detail) value.append(element("small", detail));
    cell.append(element("dt", label), value);
    return cell;
  }));
}

function renderManual(workspace, manual) {
  showTotals("summary-manual-totals", [
    ["Settled manual profit and loss", manual.realised_pence, null, true],
    ["Expected from open manual bets", manual.open_expected_pence, null, true],
  ]);
  const rows = manual.recent.map(entry => {
    const row = element("li", null, "row");
    const detail = element("div");
    const label = entry.realised ? "Settled" : "Expected";
    detail.append(
      element("strong", entry.event),
      element("span", [entry.book && bookName(workspace, entry.book), dateTime(entry.logged_at), label].filter(Boolean).join(" · "), "muted"),
    );
    const amount = entry.amount_pence == null
      ? element("strong", "No estimate", "muted")
      : element("strong", signedPounds(entry.amount_pence), amountClass(entry.amount_pence / 100));
    row.append(detail, amount);
    return row;
  });
  $("summary-manual-items").replaceChildren(...(rows.length ? rows : [element("li", "No manually logged items.", "empty-row")]));
}

function renderCalculations(data) {
  const cells = [
    ["Saved raw calculations", String(data.raw_count), "Awaiting cleanup window", "amount"],
    ["Condensed calculations", String(data.totals.condensed_count), pounds(data.totals.condensed_stake_pence) + " total stake", "amount"],
    [
      "Condensed expected P&L",
      signedPounds(data.totals.condensed_expected_pence),
      count(data.summaries.length, "summarised day"),
      amountClass(data.totals.condensed_expected_pence / 100),
    ],
  ];
  $("summary-calc-totals").replaceChildren(...cells.map(([label, text, detail, cls]) => {
    const cell = element("div");
    const value = element("dd", text, cls);
    if (detail) value.append(element("small", detail));
    cell.append(element("dt", label), value);
    return cell;
  }));

  const dayRows = data.summaries.map(day => {
    const row = element("li", null, "row");
    const detail = element("div");
    detail.append(
      element("strong", day.day),
      element("span", count(day.count, "calculation") + " · Stake " + pounds(day.total_stake_pence)
        + " · Best " + signedPounds(day.best_expected_pence) + " / Worst " + signedPounds(day.worst_expected_pence), "muted"),
    );
    row.append(detail, element("strong", signedPounds(day.total_expected_pence), amountClass(day.total_expected_pence / 100)));
    return row;
  });
  $("summary-calc-days").replaceChildren(...(dayRows.length ? dayRows : [element("li", "No condensed daily summaries yet.", "empty-row")]));

  const recentRows = data.recent.map(calc => {
    const row = element("li", null, "row");
    const detail = element("div");
    detail.append(
      element("strong", money(calc.stake) + " @ " + calc.back + " / " + calc.lay),
      element("span", "Lay " + money(calc.lay_stake) + " · Liability " + money(calc.liability) + " · " + dateTime(calc.calculated_at), "muted"),
    );
    const badges = element("div", null, "badge-row");
    badges.append(badge(modeName(calc.mode) ?? calc.mode, calc.mode === "freebet" ? "accent" : "neutral"));
    detail.append(badges);
    row.append(detail, element("strong", signedPounds(calc.expected_pence), amountClass(calc.expected_pence / 100)));
    return row;
  });
  $("summary-calc-recent").replaceChildren(...(recentRows.length ? recentRows : [element("li", "No calculations stored yet.", "empty-row")]));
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
    const right = element("div", null, "summary-month-val");
    right.append(
      element("strong", signedPounds(month.net_pence), amountClass(month.net_pence / 100)),
      element("small", count(month.entries, "entry", "entries"), "muted"),
    );
    item.append(element("span", monthFormat.format(new Date(month.start))), bars, right);
    return item;
  }));
  notice("summary-older", report.compacted_count
    ? signedPounds(report.compacted_pence) + " in carried-forward totals is included in settled profit and loss. Those entries have no month breakdown."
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
  $("summary-venues").replaceChildren(...(rows.length ? rows : [element("li", "Nothing to withdraw.", "empty-row")]));
}

function count(total, singular, plural = singular + "s") {
  return total + " " + (total === 1 ? singular : plural);
}
