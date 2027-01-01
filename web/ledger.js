import { appendLegs } from "./accas.js";
import {
  $, accountName, amountClass, api, badge, bookName, button, currencySymbol, dateTime, element,
  modeName, money, notice, number, run, setCountBadge, signedMoney, submit,
} from "./ui.js";

export function setupLedger(workspace) {
  let selected;
  let settledMath = null;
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
    setCountBadge("open-bet-count", report.open.length);
    setCountBadge("withdrawal-count", report.withdrawals.length);

    const totals = [
      ["Settled profit and loss", report.realised_pence, true],
      ["Expected from open bets", report.open_expected_pence, true],
      ["To withdraw", report.pending_withdrawal_pence, false],
    ];
    $("ledger-totals").replaceChildren(...totals.map(([label, pence, signed]) => {
      const value = pence / 100;
      const cell = element("div");
      const text = signed ? signedMoney(value) : money(value);
      cell.append(element("dt", label), element("dd", text, signed ? amountClass(value) : "amount"));
      return cell;
    }));
    notice("ledger-older", report.compacted_count ? "Settled total includes " + report.compacted_count + " older entries carried forward." : "");
    fillList("open-bet-list", report.open.map(row => betRow(row, true)), "No open bets right now.");
    fillList("bet-list", report.recent_settled.map(row => betRow(row, false)), "No settlements yet.");
    fillList("withdrawal-list", report.withdrawals.map(withdrawalRow), "Nothing to withdraw.");
    fillList("withdrawn-list", report.withdrawn.map(withdrawalRow), "No withdrawals logged yet.");
    notice("history-status");
  }

  function betRow(row, open) {
    const value = row.value;
    const detail = element("div");
    const when = value.settlement ? "Settled " + value.settlement.date : dateTime(value.logged_at);
    const meta = [value.selection, value.book && bookName(workspace(), value.book), when].filter(Boolean).join(" · ");
    detail.append(element("strong", value.event), element("span", meta, "muted"));

    const badges = element("div", null, "badge-row");
    badges.append(badge(modeName(value.mode), value.mode === "freebet" ? "accent" : value.mode === "boost" ? "good" : "neutral"));
    if (value.prices) {
      badges.append(badge(money(value.prices.stake) + " @ " + value.prices.back + " / " + value.prices.lay, "neutral"));
      if (value.prices.mode === "boost" && value.prices.boost_pct > 0) {
        const eff = 1 + (value.prices.back - 1) * (1 + value.prices.boost_pct / 100);
        badges.append(badge("+" + value.prices.boost_pct + "% → " + eff.toFixed(2), "good"));
      }
    }
    if (value.hidden_from_overall) {
      badges.append(badge("Hidden from Overall", "warn"));
    }
    detail.append(badges);
    if (value.acca?.legs?.length) {
      const acca = value.acca;
      const back = Number(acca.back.toFixed(6));
      badges.append(badge(money(acca.stake_pence / 100) + " @ " + back));
      if (acca.stake_returned) badges.append(badge("Stake returned", "accent"));
      if (acca.boost_pct > 0) {
        const boosted = acca.boosted_back ? " → " + Number(acca.boosted_back.toFixed(4)) : "";
        badges.append(badge("+" + acca.boost_pct + "% boost" + boosted, "good"));
      }
      const legs = element("details", null, "logged-acca");
      legs.append(element("summary", "View legs"));
      const leagues = new Map(workspace().settings.leagues);
      appendLegs(legs, acca, key => leagues.get(key) ?? key);
      detail.append(legs);
    }

    const item = element("li", null, "row");
    item.append(detail);
    const actions = element("div", null, "actions row-actions");
    const pence = value.settlement?.net_pence ?? value.expected_pence;
    if (pence != null) {
      const amount = pence / 100;
      actions.append(element("strong", signedMoney(amount), amountClass(amount)));
    }
    const multiUser = (workspace()?.profiles?.items?.length ?? 0) > 1;
    if (multiUser || value.hidden_from_overall) {
      const nextHidden = !value.hidden_from_overall;
      const visBtn = button(value.hidden_from_overall ? "Show in Overall" : "Hide", () => run(visBtn, "history-status", async () => {
        await api(betPath(row.id) + "/visibility", "PUT", { hidden: nextHidden });
        await load();
        notice("history-status", nextHidden ? "Bet hidden from Overall." : "Bet visible in Overall.", "success");
      }), "small");
      visBtn.setAttribute("aria-pressed", String(Boolean(value.hidden_from_overall)));
      actions.append(visBtn);
    }
    if (open) actions.append(button("Settle", () => showSettlement(row), "primary small"));
    item.append(actions);
    return item;
  }

  async function showSettlement(row) {
    selected = row;
    settledMath = null;
    const bet = row.value;
    $("settlement-form").reset();
    $("settlement-event").textContent = [bet.event, bet.selection].filter(Boolean).join(" · ");
    $("settlement-book-label").hidden = !bet.book;
    $("settlement-exchange-label").hidden = !bet.exchange;
    const sym = currencySymbol();
    $("settlement-book-caption").textContent = "Withdraw from " + bookName(workspace(), bet.book) + " (" + sym + ")";
    $("settlement-exchange-caption").textContent = "Withdraw from " + accountName(workspace(), "exchange", bet.exchange) + " (" + sym + ")";
    $("settlement-summary").hidden = true;
    $("settlement-quick").hidden = true;
    notice("settlement-status");
    $("settlement-dialog").showModal();

    if (!bet.prices || bet.prices.mode === "manual") return;
    try {
      const calc = await api("/api/calculate", "POST", bet.prices);
      if (selected?.id !== row.id) return;
      settledMath = { prices: bet.prices, calc };
      $("settlement-summary").textContent = [
        money(bet.prices.stake) + " stake",
        bet.prices.back + " back / " + bet.prices.lay + " lay",
        money(calc.lay_stake) + " lay stake",
        "Expected " + signedMoney(calc.expected_pence / 100),
      ].join(" · ");
      $("settlement-summary").hidden = false;
      $("settle-back-won").textContent = "Back won (" + signedMoney(calc.win) + ")";
      $("settle-lay-won").textContent = "Lay won (" + signedMoney(calc.lose) + ")";
      $("settlement-quick").hidden = false;
    } catch {
      // Leave manual entry available if saved prices cannot be calculated.
    }
  }

  function applyQuickFill(outcome) {
    if (!settledMath) return;
    const { prices, calc } = settledMath;
    if (outcome === "back") {
      const effectiveBack = prices.mode === "boost" && prices.boost_pct > 0
        ? 1 + (prices.back - 1) * (1 + prices.boost_pct / 100)
        : prices.back;
      const bookReturn = prices.mode === "freebet" && !prices.stake_returned
        ? prices.stake * (effectiveBack - 1)
        : prices.stake * effectiveBack;
      $("settlement-net").value = calc.win.toFixed(2);
      if (!$("settlement-book-label").hidden) $("settlement-book").value = bookReturn.toFixed(2);
      $("settlement-exchange").value = "";
    } else {
      const exchangeReturn = calc.liability + calc.lay_stake * (1 - prices.commission / 100);
      $("settlement-net").value = calc.lose.toFixed(2);
      $("settlement-book").value = "";
      if (!$("settlement-exchange-label").hidden) $("settlement-exchange").value = exchangeReturn.toFixed(2);
    }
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
      notice("history-status", "Withdrawal marked as collected.", "success");
    }), "small");
    item.append(mark);
    return item;
  }

  $("settle-back-won").addEventListener("click", () => applyQuickFill("back"));
  $("settle-lay-won").addEventListener("click", () => applyQuickFill("lay"));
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
    notice("history-status", "Settlement saved.", "success");
  });
  return load;
}

function betPath(id) {
  return "/api/bets/" + encodeURIComponent(id);
}

function fillList(id, rows, empty) {
  $(id).replaceChildren(...(rows.length ? rows : [element("li", empty, "empty-row")]));
}
