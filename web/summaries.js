import {
  $, accountName, amountClass, api, badge, bookName, dateTime, element, money, notice, setCountBadge, signedMoney,
} from "./ui.js";

const monthFormat = new Intl.DateTimeFormat("en-GB", { month: "short", year: "numeric", timeZone: "UTC" });
const pounds = pence => money(pence / 100);
const signedPounds = pence => signedMoney(pence / 100);

export function setupSummaries(workspace) {
  let revision = 0;
  let activeTab = "overview";

  function switchTab(nextTab) {
    activeTab = nextTab === "balances" ? "balances" : "overview";
    const tabs = $("summary-tabs");
    if (tabs) {
      for (const btn of tabs.querySelectorAll("button[data-summary-tab]")) {
        const isCurrent = btn.dataset.summaryTab === activeTab;
        btn.setAttribute("aria-pressed", String(isCurrent));
        btn.setAttribute("aria-selected", String(isCurrent));
      }
    }
    for (const panel of document.querySelectorAll("[data-summary-panel]")) {
      panel.hidden = panel.dataset.summaryPanel !== activeTab;
    }
  }

  $("summary-tabs")?.addEventListener("click", event => {
    const btn = event.target.closest("button[data-summary-tab]");
    if (btn) switchTab(btn.dataset.summaryTab);
  });

  async function load() {
    const started = ++revision;
    try {
      const [report, evReport, deposits, directory] = await Promise.all([
        api("/api/ledger"),
        api("/api/tasks/ev").catch(() => null),
        api("/api/deposits").catch(() => null),
        api("/api/books/directory").catch(() => []),
      ]);
      const current = workspace();
      if (revision !== started || !current) return;
      renderTotals(report);
      renderActivity(report);
      renderOffers(current, report.offers ?? [], evReport?.rates ?? null);
      renderMonths(report);
      renderVenues(current, report.withdrawals);
      renderManual(current, report.manual);
      renderFundedBalances(deposits, directory);
      notice("summary-status");
    } catch (error) {
      if (revision === started) notice("summary-status", error.message, true);
    }
  }

  return load;
}

function renderFundedBalances(deposits, directory) {
  const dirMap = new Map((directory ?? []).map(row => [row.id, row.value]));
  const funded = [];

  for (const ex of deposits?.exchanges ?? []) {
    const cashPence = ex.balance_pence ?? 0;
    if (cashPence > 0) {
      funded.push({
        kind: "exchange",
        name: ex.name,
        cashPence,
        freeBetPence: 0,
        netDepositedPence: ex.net_deposited_pence ?? 0,
        updatedAt: ex.updated_at,
        depositUrl: ex.deposit_url,
      });
    }
  }

  for (const bk of deposits?.bookmakers ?? []) {
    const cashPence = bk.balance_pence ?? 0;
    const dir = dirMap.get(bk.id);
    const fbPence = dir?.free_bet_balance != null ? Math.round(dir.free_bet_balance * 100) : 0;
    if (cashPence > 0 || fbPence > 0) {
      funded.push({
        kind: "bookmaker",
        name: bk.name,
        cashPence,
        freeBetPence: fbPence,
        netDepositedPence: bk.net_deposited_pence ?? 0,
        updatedAt: dir?.balance_updated_at ?? null,
        depositUrl: bk.deposit_url,
      });
    }
  }

  funded.sort((a, b) => (b.cashPence + b.freeBetPence) - (a.cashPence + a.freeBetPence) || a.name.localeCompare(b.name));
  setCountBadge("summary-funded-count", funded.length);

  const bookieCash = funded.filter(f => f.kind === "bookmaker").reduce((s, f) => s + f.cashPence, 0);
  const exchangeCash = funded.filter(f => f.kind === "exchange").reduce((s, f) => s + f.cashPence, 0);
  const totalFreeBet = funded.reduce((s, f) => s + f.freeBetPence, 0);
  const bookieCount = funded.filter(f => f.kind === "bookmaker").length;
  const exchangeCount = funded.filter(f => f.kind === "exchange").length;

  showTotals("summary-funded-totals", [
    ["Total cash held", bookieCash + exchangeCash, count(funded.length, "funded account"), false],
    ["In bookmakers", bookieCash, count(bookieCount, "funded bookie"), false],
    ["In exchanges", exchangeCash, count(exchangeCount, "funded exchange"), false],
    ["Free bet balances", totalFreeBet, "Tracked across active bookmakers", false],
  ]);

  const list = $("summary-funded-bookies");
  if (!list) return;
  if (!funded.length) {
    list.replaceChildren(element("li", "No bookmakers or exchanges currently have a recorded balance above " + money(0) + ".", "empty-row"));
    return;
  }

  list.replaceChildren(...funded.map(item => {
    const li = element("li", null, "row");
    const left = element("div");
    const head = element("div", null, "badge-row");
    head.append(element("strong", item.name));
    head.append(badge(item.kind === "exchange" ? "Exchange" : "Bookie", item.kind === "exchange" ? "accent" : "neutral"));
    if (item.freeBetPence > 0) head.append(badge(pounds(item.freeBetPence) + " FB", "good"));
    left.append(head);

    const bits = [];
    if (item.netDepositedPence !== 0) bits.push("Net deposited: " + signedPounds(item.netDepositedPence));
    if (item.updatedAt) bits.push("Updated " + dateTime(item.updatedAt));
    if (bits.length) left.append(element("span", bits.join(" · "), "muted small"));

    const right = element("div", null, "row-side");
    right.append(element("strong", pounds(item.cashPence), "amount"));
    if (item.depositUrl) {
      const link = element("a", "Cashier ↗", "calc-link");
      link.href = item.depositUrl;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      right.append(link);
    }
    li.append(left, right);
    return li;
  }));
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

function formatEvBucket(label, bucket) {
  if (!bucket) return null;
  const sign = bucket.rate_pct > 0 ? "+" : "";
  const basis = bucket.from_history ? bucket.sample_size + " logged" : "default";
  return label + " " + sign + bucket.rate_pct.toFixed(1) + "% (" + basis + ")";
}

function renderOffers(workspace, offers, rates) {
  const ratesNode = $("summary-ev-rates");
  if (ratesNode) {
    if (rates) {
      const parts = [
        formatEvBucket("Quali single", rates.qualifying_single),
        formatEvBucket("Quali acca", rates.qualifying_acca),
        formatEvBucket("Free SNR", rates.freebet_single_snr),
        formatEvBucket("Free SR", rates.freebet_single_sr),
        formatEvBucket("Free acca", rates.freebet_acca),
      ].filter(Boolean);
      ratesNode.textContent = "Your empirical EV model: " + parts.join(" · ");
    } else {
      ratesNode.textContent = "";
    }
  }
  const totalNet = offers.reduce((sum, item) => sum + item.net_pence, 0);
  const completed = offers.filter(item => item.status === "complete");
  const completedNet = completed.reduce((sum, item) => sum + item.net_pence, 0);
  const avgCompleted = completed.length ? Math.round(completedNet / completed.length) : 0;
  const inProgress = offers.filter(item => item.status === "in_progress").length;

  showTotals("summary-offer-totals", [
    ["Total offer profit", totalNet, count(offers.length, "linked offer") + (inProgress ? " · " + inProgress + " in progress" : ""), true],
    ["Completed offers profit", completedNet, count(completed.length, "completed offer"), true],
    ["Average per completed offer", avgCompleted, completed.length ? "Across settled qualifying + free bets" : "Complete a linked offer to see average", true],
  ]);

  const statusMeta = {
    complete: ["Complete", "good"],
    in_progress: ["In progress", "warn"],
    open: ["Open", "neutral"],
  };
  const rows = offers.map(offer => {
    const row = element("li", null, "row");
    const detail = element("div", null, "grow");
    const head = element("div", null, "badge-row");
    head.append(element("strong", offer.title));
    const [statusLabel, statusTone] = statusMeta[offer.status] ?? [offer.status, "neutral"];
    head.append(badge(statusLabel, statusTone));
    detail.append(head);

    const bits = [
      offer.book && bookName(workspace, offer.book),
      offer.qualifying_bets ? "Quali " + signedPounds(offer.qualifying_pence) + " (" + offer.qualifying_bets + ")" : null,
      offer.freebet_bets ? "Free bet " + signedPounds(offer.freebet_pence) + " (" + offer.freebet_bets + ")" : null,
      offer.pending_todos ? count(offer.pending_todos, "pending to-do") : null,
      dateTime(offer.last_activity_at),
    ].filter(Boolean);
    detail.append(element("span", bits.join(" · "), "muted small"));

    const net = element("strong", signedPounds(offer.net_pence), amountClass(offer.net_pence / 100));
    row.append(detail, net);
    return row;
  });
  $("summary-offers").replaceChildren(
    ...(rows.length ? rows : [element("li", "No linked offers logged yet. Add a qualifying + free bet batch, email reload, or bet club to track profit per offer.", "empty-row")]),
  );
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
