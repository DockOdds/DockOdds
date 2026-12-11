import {
  $, amountClass, api, button, copyText, element, money, notice, number, run, signedMoney, submit,
} from "./ui.js";

export function setupCalculator({ scope, settings, onLogged }) {
  let fixture = null;
  let calculation = null;
  let saving = false;
  let requestId;
  let revision = 0;

  function reset() {
    $("calculator-form").reset();
    fixture = null;
    requestId = newRequestId();
    clearResult();
  }

  function clearResult() {
    revision += 1;
    calculation = null;
    $("calculation").hidden = true;
    $("log-controls").hidden = true;
    $("calculator-after").hidden = true;
    confirmPlaced(false);
    showExpected();
    notice("calculator-status");
    notice("settings-log-status");
  }

  function confirmPlaced(checked) {
    $("placed").checked = checked;
    $("settings-bet-placed").checked = checked;
  }

  function showExpected() {
    const valueNode = $("settings-expected-value");
    const metaNode = $("settings-expected-meta");
    if (calculation) {
      const value = calculation.expected_pence / 100;
      const event = $("event").value.trim();
      const selection = $("selection").value.trim();
      metaNode.textContent = [event, selection].filter(Boolean).join(" · ");
      valueNode.textContent = signedMoney(value);
      valueNode.className = "expected-callout " + amountClass(value);
    } else {
      metaNode.textContent = "";
      valueNode.textContent = "Calculate a bet in Matches to see its expected value here.";
      valueNode.className = "amount expected-callout";
    }
    $("settings-bet-placed").disabled = !calculation || saving;
    $("settings-log-bet").disabled = !calculation || saving;
    $("log-bet").disabled = !calculation || saving;
  }

  function showResult(result) {
    calculation = result;
    showCalculation(result);
    showExpected();
  }

  function prices() {
    const current = scope();
    return {
      back: number("back"), lay: number("lay"), stake: current.stake,
      mode: current.mode, stake_returned: current.stake_returned,
      commission: settings().commission,
    };
  }

  function fill(match) {
    reset();
    fixture = match.fixture;
    $("event").value = match.event;
    $("selection").value = match.selection;
    if (match.prices) {
      $("back").value = match.prices.back;
      $("lay").value = match.prices.lay;
      showResult(match.result);
    } else {
      notice("calculator-status", "Enter prices and check the available lay stake.", "info");
    }
  }

  submit("calculator-form", "calculator-status", async () => {
    if (!$("match-stake").reportValidity()) return;
    const started = revision;
    const result = await api("/api/calculate", "POST", prices());
    if (revision === started) showResult(result);
  });

  $("calculator-form").addEventListener("input", event => {
    if (["event", "selection"].includes(event.target.id)) {
      fixture = null;
      confirmPlaced(false);
      showExpected();
    } else {
      clearResult();
    }
  });

  async function logBet(status, message) {
    if (saving) return;
    const current = scope();
    const event = $("event").value.trim();
    const selection = $("selection").value.trim();
    if (!calculation || !current.book || !event || !selection || !$("placed").checked) {
      throw new Error("Choose a bookmaker, enter the event and selection, and confirm both bets are placed.");
    }
    const hadTask = Boolean(current.task_id);
    saving = true;
    showExpected();
    try {
      await api("/api/bets", "POST", {
        id: requestId, book: current.book, event, selection, task_id: current.task_id,
        exchange: settings().exchange, league: current.league, fixture, prices: prices(),
      });
      await onLogged();
      notice(status, hadTask && status === "calculator-status" ? "Bet logged and to-do completed." : message, "success");
      if (status === "calculator-status") $("calculator-after").hidden = false;
    } finally {
      saving = false;
      showExpected();
    }
  }

  for (const id of ["placed", "settings-bet-placed"]) {
    $(id).addEventListener("change", event => confirmPlaced(event.target.checked));
  }
  $("log-bet").addEventListener("click", () => run(null, "calculator-status", () =>
    logBet("calculator-status", "Bet logged.")
  ));
  $("settings-log-bet").addEventListener("click", () => run(null, "settings-log-status", () =>
    logBet("settings-log-status", "Expected value logged in Bet log.")
  ));

  return { reset, fill };
}

function showCalculation(result) {
  const box = $("calculation");
  const hero = element("div", null, "calc-hero");

  const layCard = element("div", null, "calc-metric");
  const layHead = element("div", null, "calc-metric-head");
  const copy = button("Copy", () => copyText(result.lay_stake.toFixed(2), copy), "calc-copy");
  copy.setAttribute("aria-label", "Copy lay stake");
  layHead.append(element("span", "Lay stake", "label"), copy);
  layCard.append(layHead, element("strong", money(result.lay_stake)));

  const liabCard = element("div", null, "calc-metric");
  liabCard.append(element("span", "Lay liability", "label"), element("strong", money(result.liability)));
  hero.append(layCard, liabCard);

  const outcomes = element("div", null, "calc-outcomes");
  for (const [label, amount] of [["Back wins", result.win], ["Lay wins", result.lose]]) {
    const cell = element("div", null, "calc-outcome");
    cell.append(element("span", label, "muted"), element("strong", signedMoney(amount), amountClass(amount)));
    outcomes.append(cell);
  }

  const meta = element("div", null, "calc-meta");
  const expected = result.expected_pence / 100;
  meta.append(
    element("span", "Cash needed: " + money(result.cash), "amount"),
    element("strong", "Min " + signedMoney(expected), amountClass(expected)),
  );

  box.replaceChildren(hero, outcomes, meta);
  box.hidden = false;
  $("log-controls").hidden = false;
  $("calculator-after").hidden = true;
}

function newRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}
