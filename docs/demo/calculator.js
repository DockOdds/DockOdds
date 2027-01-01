import {
  $, amountClass, api, button, copyText, element, exchangeName, money, newRequestId, notice, number, run,
  signedMoney,
} from "./ui.js";

const BOOK_HOME = {
  "10bet": "https://www.10bet.co.uk/sports/",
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

export function setupCalculator({ scope, settings, logging, bookInfo, beforeLog, onLogged }) {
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
    const ready = Boolean(calculation && settings()?.exchange && !saving);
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
      boost_pct: current.mode === "boost" ? (current.boost_pct ?? 0) : 0,
      commission: activeSettings?.commission ?? 0,
      money_back: current.money_back ?? null,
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
      calculation = match.money_back
        ? {
          lay_stake: match.money_back.lay_stake,
          liability: match.money_back.liability,
          cash: match.money_back.cash,
          win: match.money_back.win,
          lose: match.money_back.lose_with_refund,
          lose_no_refund: match.money_back.lose_no_refund,
          refund_value: match.money_back.refund_value,
          trigger_probability_pct: match.money_back.trigger_probability_pct,
          is_conditional: match.money_back.is_conditional,
          expected_pence: match.money_back.expected_pence,
          is_money_back: true,
        }
        : (match.result ?? computeCalculation(prices()));
      showCalculation(calculation, logging?.());
      showLinks();
      showExpected();
      if (match.status === "check_liquidity") {
        notice("calculator-status", "Check available lay liquidity on the exchange before placing.", "info");
      }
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
    const initial = scope();
    const exchange = settings()?.exchange;
    saving = true;
    showExpected();
    try {
      if (initial.task_id && beforeLog) {
        await beforeLog();
      }
      const current = scope();
      const currentPrices = prices();
      calculation = computeCalculation(currentPrices);
      showCalculation(calculation, logging?.());
      if (!calculation || !exchange) {
        throw new Error("Enter back odds, lay odds, stake, and choose a lay exchange before logging.");
      }
      const event = $("event").value.trim();
      const selection = $("selection").value.trim();
      const hadTask = Boolean(current.task_id);
      const { money_back: _mb, ...betPrices } = currentPrices;
      const logged = await api("/api/bets", "POST", {
        id: requestId,
        book: current.book ?? "",
        event,
        selection,
        task_id: current.task_id,
        exchange,
        league: current.league,
        fixture,
        prices: betPrices,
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

function computeCalculation({ back, lay, stake, commission, mode, stake_returned, boost_pct = 0, money_back }) {
  if (
    mode === "manual"
    || !Number.isFinite(back) || !(back > 1 && back <= 10000)
    || !Number.isFinite(lay) || !(lay > 1 && lay <= 10000)
    || !Number.isFinite(stake) || !(stake > 0 && stake <= 10000)
    || !Number.isFinite(commission) || !(commission >= 0 && commission < 100)
  ) {
    return null;
  }
  if (mode === "boost" && (!Number.isFinite(boost_pct) || !(boost_pct > 0 && boost_pct <= 1000))) {
    return null;
  }
  const rate = commission / 100;
  if (money_back) {
    const refund = Number(money_back.refund_amount);
    const retention = Number(money_back.retention_pct);
    const trigger = money_back.trigger_probability_pct == null ? 100 : Number(money_back.trigger_probability_pct);
    if (
      !Number.isFinite(refund) || !(refund > 0 && refund <= 10000)
      || !Number.isFinite(retention) || !(retention >= 0 && retention <= 100)
      || !Number.isFinite(trigger) || !(trigger > 0 && trigger <= 100)
    ) {
      return null;
    }
    const isConditional = trigger < 99.999;
    const refundExact = refund * (retention / 100);
    const refundValue = Math.floor(refundExact * 100 + 0.5) / 100;
    const backWin = stake * (back - 1);
    const rawLay = isConditional
      ? (stake * back) / (lay - rate)
      : Math.max(0, (stake * back - refundExact) / (lay - rate));
    const layStake = Math.floor(rawLay * 100 + 0.5) / 100;
    const liability = layStake * (lay - 1);
    const winPence = calcPence(backWin - liability);
    const loseNoRefPence = calcPence(layStake * (1 - rate) - stake);
    const loseWithRefPence = calcPence(layStake * (1 - rate) - stake + refundExact);
    const qlPence = Math.min(winPence, loseNoRefPence);
    const expectedPence = isConditional
      ? calcPence((qlPence / 100) + (trigger / 100) * refundExact)
      : Math.min(winPence, loseWithRefPence);
    return {
      lay_stake: layStake,
      liability,
      cash: stake + liability,
      win: winPence / 100,
      lose: loseWithRefPence / 100,
      lose_no_refund: loseNoRefPence / 100,
      refund_value: refundValue,
      trigger_probability_pct: trigger,
      is_conditional: isConditional,
      expected_pence: expectedPence,
      is_money_back: true,
    };
  }
  const cashStake = (mode === "qualifying" || mode === "boost") ? stake : 0;
  const effectiveBack = mode === "boost" ? 1 + (back - 1) * (1 + boost_pct / 100) : back;
  const backWin = mode === "freebet" && stake_returned ? stake * effectiveBack : stake * (effectiveBack - 1);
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
    boost_pct: mode === "boost" ? boost_pct : 0,
    boosted_back: mode === "boost" ? Math.round(effectiveBack * 10000) / 10000 : null,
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
  const layHead = element("div", null, "panel-head");
  const copy = button("Copy", () => result && copyText(result.lay_stake.toFixed(2), copy), "calc-copy");
  copy.setAttribute("aria-label", "Copy lay stake");
  copy.disabled = !result;
  layHead.append(element("span", "Lay stake", "label"), copy);
  layCard.append(layHead, element("strong", result ? money(result.lay_stake) : "—"));

  const liabCard = element("div", null, "calc-metric");
  liabCard.append(element("span", "Lay liability", "label"), element("strong", result ? money(result.liability) : "—"));
  hero.append(layCard, liabCard);

  const outcomes = element("div", null, "calc-outcomes");
  const rows = result?.is_money_back
    ? [
      ["Back wins", result.win],
      ["Back loses + refund (" + money(result.refund_value) + ")", result.lose],
      ...(result.is_conditional ? [["Back loses (no refund)", result.lose_no_refund]] : []),
    ]
    : [["Back wins", result?.win], ["Lay wins", result?.lose]];
  for (const [label, amount] of rows) {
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
    const outcome = result.is_money_back
      ? {
        label: result.is_conditional
          ? "EV (" + result.trigger_probability_pct + "% trigger)"
          : "Money back profit",
        value: result.expected_pence / 100,
      }
      : strategyOutcome(result, logging);
    const leftText = result.boosted_back
      ? "Boosted " + result.boosted_back.toFixed(2) + " (+" + result.boost_pct + "%) · Cash: " + money(result.cash)
      : "Cash needed: " + money(result.cash);
    meta.append(
      element("span", leftText, "amount"),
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
