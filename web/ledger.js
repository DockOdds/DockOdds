import { $, api, bookName, button, dateTime, element, modeName, money, notice, number, run, submit } from "./ui.js";

export function setupLedger(workspace) {
  let selected;
  let revision = 0;

  async function load() {
    const started = ++revision;
    try {
      const report = await api("/api/ledger");
      if (revision === started && workspace()) render(report);
    } catch (error) {
      notice("history-status", error.message, true);
    }
  }

  function render(report) {
    const totals = [
      ["Settled profit and loss", report.realised_pence],
      ["Expected from open bets", report.open_expected_pence],
      ["To withdraw", report.pending_withdrawal_pence],
    ];
    $("ledger-totals").replaceChildren(...totals.map(([label, amount]) => {
      const cell = element("div");
      cell.append(element("dt", label), element("dd", money(amount / 100)));
      return cell;
    }));
    notice("ledger-older", report.compacted_count ? "Settled total includes " + report.compacted_count + " older entries carried forward." : "");
    fillList("open-bet-list", report.open.map(row => betRow(row, true)), "No open bets.");
    fillList("bet-list", report.recent_settled.map(row => betRow(row, false)), "No settlements yet.");
    fillList("withdrawal-list", report.withdrawals.map(withdrawalRow), "Nothing to withdraw.");
    fillList("withdrawn-list", report.withdrawn.map(withdrawalRow), "No withdrawals logged yet.");
    notice("history-status");
  }

  function betRow(row, open) {
    const value = row.value;
    const detail = element("div");
    const when = value.settlement ? "Settled " + value.settlement.date : dateTime(value.logged_at);
    detail.append(element("strong", value.event), element("span", [
      value.selection, value.book && bookName(workspace(), value.book), modeName(value.mode), when,
    ].filter(Boolean).join(" · "), "muted"));
    const item = element("li", null, "row");
    item.append(detail);
    const actions = element("div", null, "actions row-actions");
    const amount = value.settlement?.net_pence ?? value.expected_pence;
    if (amount != null) actions.append(element("strong", money(amount / 100), "amount"));
    if (open) actions.append(button("Settle", () => showSettlement(row), "small"));
    item.append(actions);
    return item;
  }

  function showSettlement(row) {
    selected = row;
    const bet = row.value;
    $("settlement-form").reset();
    $("settlement-event").textContent = [bet.event, bet.selection].filter(Boolean).join(" · ");
    $("settlement-book-label").hidden = !bet.book;
    $("settlement-exchange-label").hidden = !bet.exchange;
    $("settlement-book-caption").textContent = "Withdraw from " + bookName(workspace(), bet.book) + " (£)";
    $("settlement-exchange-caption").textContent = "Withdraw from " + accountName(workspace(), "exchange", bet.exchange) + " (£)";
    notice("settlement-status");
    $("settlement-dialog").showModal();
  }

  function withdrawalRow(entry) {
    const item = element("li", null, "row");
    const detail = element("div");
    const place = accountName(workspace(), entry.venue, entry.account);
    detail.append(element("strong", place + " · " + money(entry.amount_pence / 100)));
    detail.append(element("span", entry.event, "muted"));
    item.append(detail);
    if (entry.withdrawn_at) {
      detail.append(element("span", "Withdrawn " + dateTime(entry.withdrawn_at), "muted"));
      return item;
    }
    const mark = button("Mark withdrawn", () => run(mark, "history-status", async () => {
      await api(betPath(entry.bet_id) + "/withdrawals/" + entry.venue, "PUT");
      await load();
    }), "small");
    item.append(mark);
    return item;
  }

  $("cancel-settlement").addEventListener("click", () => $("settlement-dialog").close());
  submit("settlement-form", "settlement-status", async () => {
    if (!selected) return;
    await api(betPath(selected.id) + "/settlement", "PUT", {
      net: number("settlement-net"),
      bookmaker_withdrawal: number("settlement-book"),
      exchange_withdrawal: number("settlement-exchange"),
    });
    $("settlement-dialog").close();
    await load();
  });
  return load;
}

function betPath(id) {
  return "/api/bets/" + encodeURIComponent(id);
}

function accountName(workspace, venue, account) {
  if (venue === "bookmaker") return bookName(workspace, account);
  return { smarkets: "Smarkets", betfair_ex_uk: "Betfair Exchange" }[account] ?? account ?? "exchange";
}

function fillList(id, rows, empty) {
  $(id).replaceChildren(...(rows.length ? rows : [element("li", empty, "muted")]));
}
