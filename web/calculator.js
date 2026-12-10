import { $, api, element, money, notice, number, run, submit } from "./ui.js";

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
    $("settings-expected-value").textContent = calculation
      ? money(calculation.expected_pence / 100)
      : "Calculate a bet in Matches to see its expected value here.";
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
      notice("calculator-status", "Enter prices and check the available lay stake.");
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
    saving = true;
    showExpected();
    try {
      await api("/api/bets", "POST", {
        id: requestId, book: current.book, event, selection, task_id: current.task_id,
        exchange: settings().exchange, league: current.league, fixture, prices: prices(),
      });
      await onLogged();
      notice(status, message);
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
  const amounts = [
    ["Lay stake", result.lay_stake],
    ["Lay liability", result.liability],
    ["Cash needed", result.cash],
    ["Back wins", result.win],
    ["Lay wins", result.lose],
  ];
  box.replaceChildren(...amounts.map(([label, amount]) => {
    const row = element("div", null, "amount");
    row.append(element("dt", label), element("dd", money(amount)));
    return row;
  }));
  box.hidden = false;
  $("log-controls").hidden = false;
}

function newRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}
