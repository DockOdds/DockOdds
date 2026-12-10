import { $, api, element, money, notice, number, run, submit } from "./ui.js";

export function setupCalculator({ scope, settings, onLogged }) {
  let fixture = null;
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
    $("calculation").hidden = true;
    $("log-controls").hidden = true;
    $("placed").checked = false;
    notice("calculator-status");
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
      showCalculation(match.result);
    } else {
      notice("calculator-status", "Enter prices and check the available lay stake.");
    }
  }

  submit("calculator-form", "calculator-status", async () => {
    if (!$("match-stake").reportValidity()) return;
    const started = revision;
    const result = await api("/api/calculate", "POST", prices());
    if (revision === started) showCalculation(result);
  });

  $("calculator-form").addEventListener("input", event => {
    if (["event", "selection"].includes(event.target.id)) {
      fixture = null;
      $("placed").checked = false;
    } else {
      clearResult();
    }
  });

  $("log-bet").addEventListener("click", () => run($("log-bet"), "calculator-status", async () => {
    const current = scope();
    const event = $("event").value.trim();
    const selection = $("selection").value.trim();
    if (!current.book || !event || !selection || !$("placed").checked) {
      throw new Error("Choose a bookmaker, enter the event and selection, and confirm both bets are placed.");
    }
    await api("/api/bets", "POST", {
      id: requestId, book: current.book, event, selection, task_id: current.task_id,
      exchange: settings().exchange, league: current.league, fixture, prices: prices(),
    });
    await onLogged();
    notice("calculator-status", "Bet logged.");
  }));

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
