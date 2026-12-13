import {
  $, amountClass, api, button, copyText, element, exchangeName, money, notice, number, run,
  signedMoney,
} from "./ui.js";

const BOOK_HOME = {
  "888sport": "https://www.888sport.com/",
  sport888: "https://www.888sport.com/",
  bet365: "https://www.bet365.com/",
  betano: "https://www.betano.co.uk/",
  betano_uk: "https://www.betano.co.uk/",
  betfair: "https://www.betfair.com/sport/",
  betfair_sb_uk: "https://www.betfair.com/sport/",
  betfred: "https://www.betfred.com/",
  betfred_uk: "https://www.betfred.com/",
  betmgm: "https://www.betmgm.co.uk/",
  betmgm_uk: "https://www.betmgm.co.uk/",
  betuk: "https://www.betuk.com/",
  betvictor: "https://www.betvictor.com/",
  betway: "https://betway.com/",
  boylesports: "https://www.boylesports.com/",
  casumo: "https://www.casumo.com/",
  coral: "https://sports.coral.co.uk/",
  daznbet: "https://www.daznbet.co.uk/",
  grosvenor: "https://www.grosvenorcasinos.com/sport",
  kwiff: "https://kwiff.com/",
  ladbrokes: "https://sports.ladbrokes.com/",
  ladbrokes_uk: "https://sports.ladbrokes.com/",
  leovegas: "https://www.leovegas.co.uk/",
  livescorebet: "https://www.livescorebet.com/",
  lottoland: "https://www.lottoland.co.uk/sportsbook",
  midnite: "https://www.midnite.com/",
  paddypower: "https://www.paddypower.com/",
  quinnbet: "https://www.quinnbet.com/",
  skybet: "https://m.skybet.com/",
  talksportbet: "https://www.talksportbet.com/",
  unibet: "https://www.unibet.co.uk/",
  unibet_uk: "https://www.unibet.co.uk/",
  virginbet: "https://www.virginbet.com/",
  williamhill: "https://sports.williamhill.com/",
};

const EXCHANGE_HOME = {
  smarkets: "https://smarkets.com/",
  betfair_ex_uk: "https://www.betfair.com/exchange/plus/",
  matchbook: "https://www.matchbook.com/",
};

export function setupCalculator({ scope, settings, logging, bookInfo, onLogged }) {
  let fixture = null;
  let matchLinks = null;
  let calculation = null;
  let saving = false;
  let requestId = newRequestId();

  function reset() {
    $("calculator-form").reset();
    fixture = null;
    matchLinks = null;
    requestId = newRequestId();
    $("calculator-after").hidden = true;
    notice("calculator-status");
    notice("settings-log-status");
    recalculate();
  }

  function clearFixture() {
    fixture = null;
    matchLinks = null;
    showLinks();
  }

  function showLinks() {
    const container = $("calculator-links");
    if (!container) return;
    const current = scope();
    const activeSettings = settings?.();
    const items = [];

    const book = current.book ? bookInfo?.(current.book) : null;
    const bookLabel = book?.value.name ?? current.book ?? "";
    const back = matchLinks?.back ?? fallbackBookLink(book, current.book);
    if (back && bookLabel) {
      items.push(makeExternalLink(back.url, linkCaption(bookLabel, back.kind)));
    }

    const exchangeId = activeSettings?.exchange;
    const exLabel = exchangeId ? exchangeName(exchangeId) : "";
    const lay = matchLinks?.lay ?? (exchangeId && EXCHANGE_HOME[exchangeId]
      ? { url: EXCHANGE_HOME[exchangeId], kind: "homepage" }
      : null);
    if (lay && exLabel) {
      items.push(makeExternalLink(lay.url, linkCaption(exLabel, lay.kind)));
    }

    container.replaceChildren(...items);
    container.hidden = items.length === 0;
  }

  function showExpected() {
    const valueNode = $("settings-expected-value");
    const metaNode = $("settings-expected-meta");
    const noteNode = $("settings-expected-note");
    const config = logging?.();
    if (noteNode) {
      noteNode.textContent = config?.auto_log_profit
        ? "Auto-log profit is on (" + strategyName(config.profit_strategy) + "): logging a bet settles this amount immediately in Bet log."
        : "The lower of Back wins and Lay wins is saved as expected value in Bet log.";
    }
    if (calculation) {
      const { value } = strategyOutcome(calculation, config);
      const event = $("event").value.trim();
      const selection = $("selection").value.trim();
      metaNode.textContent = [event, selection].filter(Boolean).join(" · ");
      valueNode.textContent = signedMoney(value);
      valueNode.className = "expected-callout " + amountClass(value);
    } else {
      metaNode.textContent = "";
      valueNode.textContent = "Enter back and lay odds in Mini-Oddsmatcher to see the expected value here.";
      valueNode.className = "amount expected-callout";
    }
    const ready = Boolean(calculation && settings()?.exchange && !saving);
    $("settings-log-bet").disabled = !ready;
    $("log-bet").disabled = !ready;
  }

  function prices() {
    const current = scope();
    const activeSettings = settings();
    return {
      back: number("back"),
      lay: number("lay"),
      stake: current.stake,
      mode: current.mode,
      stake_returned: current.stake_returned,
      commission: activeSettings?.commission ?? 0,
    };
  }

  function recalculate() {
    calculation = computeCalculation(prices());
    showCalculation(calculation, logging?.());
    showLinks();
    showExpected();
  }

  function fill(match) {
    reset();
    fixture = match.fixture;
    matchLinks = match.links ?? null;
    $("event").value = match.event;
    $("selection").value = match.selection;
    if (match.prices) {
      $("back").value = match.prices.back;
      $("lay").value = match.prices.lay;
      calculation = match.result ?? computeCalculation(prices());
      showCalculation(calculation, logging?.());
      showLinks();
      showExpected();
    } else {
      showLinks();
      notice("calculator-status", "Enter prices and check the available lay stake.", "info");
    }
  }

  $("calculator-form").addEventListener("submit", event => {
    event.preventDefault();
  });

  $("calculator-form").addEventListener("input", event => {
    requestId = newRequestId();
    $("calculator-after").hidden = true;
    notice("calculator-status");
    notice("settings-log-status");
    if (["event", "selection"].includes(event.target.id)) {
      fixture = null;
      matchLinks = null;
      showLinks();
      showExpected();
    } else {
      recalculate();
    }
  });

  async function logBet(status, message) {
    if (saving) return;
    const current = scope();
    const currentPrices = prices();
    const exchange = settings()?.exchange;
    calculation = computeCalculation(currentPrices);
    showCalculation(calculation, logging?.());
    if (!calculation || !exchange) {
      showExpected();
      throw new Error("Enter back odds, lay odds, stake, and choose a lay exchange before logging.");
    }
    const event = $("event").value.trim();
    const selection = $("selection").value.trim();
    const hadTask = Boolean(current.task_id);
    saving = true;
    showExpected();
    try {
      const logged = await api("/api/bets", "POST", {
        id: requestId,
        book: current.book ?? "",
        event,
        selection,
        task_id: current.task_id,
        exchange,
        league: current.league,
        fixture,
        prices: currentPrices,
      });
      requestId = newRequestId();
      const fromCalculator = status === "calculator-status";
      const success = logged?.auto_settled
        ? (hadTask && fromCalculator ? "Bet logged, profit auto-settled, and to-do completed." : "Bet logged and profit auto-settled.")
        : (hadTask && fromCalculator ? "Bet logged and to-do completed." : message);
      await onLogged({ message: success, fromCalculator, hadTask });
      if (!fromCalculator) notice(status, success, "success");
    } finally {
      saving = false;
      showExpected();
    }
  }

  $("log-bet").addEventListener("click", () => run(null, "calculator-status", () =>
    logBet("calculator-status", "Bet logged.")
  ));
  $("settings-log-bet").addEventListener("click", () => run(null, "settings-log-status", () =>
    logBet("settings-log-status", "Expected value logged in Bet log.")
  ));

  showCalculation(null, null);

  return { reset, clearFixture, fill, recalculate };
}

function fallbackBookLink(book, bookId) {
  const keys = [
    book?.value.feed?.toLowerCase(),
    bookId?.toLowerCase(),
    book?.value.name?.toLowerCase().replace(/[^a-z0-9]/g, ""),
  ].filter(Boolean);
  for (const key of keys) {
    if (BOOK_HOME[key]) return { url: BOOK_HOME[key], kind: "homepage" };
  }
  return null;
}

function linkCaption(name, kind) {
  if (kind === "selection" || kind === "market" || kind === "event") {
    return "Open " + name + " match ↗";
  }
  return "Open " + name + " ↗";
}

function makeExternalLink(url, text) {
  const anchor = element("a", text, "calc-link");
  anchor.href = url;
  anchor.target = "_blank";
  anchor.rel = "noopener noreferrer";
  return anchor;
}

function calcPence(value) {
  const scaled = Math.abs(value) * 100;
  const adjusted = scaled + Math.max(scaled, 1) * Number.EPSILON;
  return Math.round(adjusted) * (value < 0 ? -1 : 1);
}

function computeCalculation({ back, lay, stake, commission, mode, stake_returned }) {
  if (
    mode === "manual"
    || !Number.isFinite(back) || !(back > 1 && back <= 10000)
    || !Number.isFinite(lay) || !(lay > 1 && lay <= 10000)
    || !Number.isFinite(stake) || !(stake > 0 && stake <= 10000)
    || !Number.isFinite(commission) || !(commission >= 0 && commission < 100)
  ) {
    return null;
  }
  const rate = commission / 100;
  const cashStake = mode === "qualifying" ? stake : 0;
  const backWin = mode === "freebet" && stake_returned ? stake * back : stake * (back - 1);
  const unroundedStake = (backWin + cashStake) / (lay - rate);
  const layStake = Math.floor(unroundedStake * 100 + 0.5) / 100;
  const liability = layStake * (lay - 1);
  const winPence = calcPence(backWin - liability);
  const losePence = calcPence(layStake * (1 - rate) - cashStake);
  return {
    lay_stake: layStake,
    liability,
    cash: cashStake + liability,
    win: winPence / 100,
    lose: losePence / 100,
    expected_pence: Math.min(winPence, losePence),
  };
}

function strategyName(strategy) {
  return ({ lesser: "Lesser", greater: "Greater", fifty_fifty: "50-50" })[strategy] ?? "Lesser";
}

function strategyOutcome(result, logging) {
  if (!logging?.auto_log_profit) return { label: "Min", value: result.expected_pence / 100 };
  const win = Math.round(result.win * 100);
  const lose = Math.round(result.lose * 100);
  if (logging.profit_strategy === "greater") {
    return { label: "Auto-log (Greater)", value: Math.max(win, lose) / 100 };
  }
  if (logging.profit_strategy === "fifty_fifty") {
    const avg = (win + lose) / 2;
    const rounded = Math.sign(avg) * Math.round(Math.abs(avg));
    return { label: "Auto-log (50-50)", value: rounded / 100 };
  }
  return { label: "Auto-log (Lesser)", value: Math.min(win, lose) / 100 };
}

function showCalculation(result, logging) {
  const box = $("calculation");
  const hero = element("div", null, "calc-hero");

  const layCard = element("div", null, "calc-metric");
  const layHead = element("div", null, "calc-metric-head");
  const copy = button("Copy", () => result && copyText(result.lay_stake.toFixed(2), copy), "calc-copy");
  copy.setAttribute("aria-label", "Copy lay stake");
  copy.disabled = !result;
  layHead.append(element("span", "Lay stake", "label"), copy);
  layCard.append(layHead, element("strong", result ? money(result.lay_stake) : "—"));

  const liabCard = element("div", null, "calc-metric");
  liabCard.append(element("span", "Lay liability", "label"), element("strong", result ? money(result.liability) : "—"));
  hero.append(layCard, liabCard);

  const outcomes = element("div", null, "calc-outcomes");
  for (const [label, amount] of [["Back wins", result?.win], ["Lay wins", result?.lose]]) {
    const cell = element("div", null, "calc-outcome");
    cell.append(
      element("span", label, "muted"),
      amount == null
        ? element("strong", "—", "amount muted")
        : element("strong", signedMoney(amount), amountClass(amount)),
    );
    outcomes.append(cell);
  }

  const meta = element("div", null, "calc-meta");
  if (result) {
    const outcome = strategyOutcome(result, logging);
    meta.append(
      element("span", "Cash needed: " + money(result.cash), "amount"),
      element("strong", outcome.label + " " + signedMoney(outcome.value), amountClass(outcome.value)),
    );
  } else {
    meta.append(
      element("span", "Cash needed: —", "amount"),
      element("span", "Enter back & lay odds", "muted"),
    );
  }

  box.replaceChildren(hero, outcomes, meta);
}

function newRequestId() {
  return Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("");
}
