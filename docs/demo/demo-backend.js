/**
 * DockOdds In-Browser Container Backend (100% client-side, zero network calls).
 *
 * Intercepts `/api/*` requests made by the unmodified DockOdds `web/*.js`
 * frontend modules so the exact Rust container UI runs statically on GitHub
 * Pages with sample odds, all 10 integer-pence calculators, boosted bets
 * (singles & accas), bookies + linked-gubbed cascade, to-dos + empirical
 * True EV, weekly bet clubs, daily offers, email offer scanner, two-click
 * settlements, JSON/CSV export & import, live theme customiser, and
 * multi-user profiles persisted in localStorage.
 */
(() => {
  "use strict";

  const STORAGE_KEY = "dockodds_container_demo_v2";
  const MAX_ODDS = 10000;
  const MAX_STAKE = 10000;
  const MAX_ROLLOVER = 100000;
  const MIN_BUCKET_SAMPLES = 3;

  const BOOK_HOME = {
    "10bet": "https://www.10bet.co.uk/sports/",
    "888sport": "https://www.888sport.com/",
    bet365: "https://www.bet365.com/",
    betano: "https://www.betano.co.uk/",
    betfair: "https://www.betfair.com/sport/",
    betfred: "https://www.betfred.com/",
    betmgm: "https://www.betmgm.co.uk/",
    betuk: "https://www.betuk.com/",
    betvictor: "https://www.betvictor.com/",
    betway: "https://betway.com/",
    boylesports: "https://www.boylesports.com/",
    coral: "https://sports.coral.co.uk/",
    ladbrokes: "https://sports.ladbrokes.com/",
    livescorebet: "https://www.livescorebet.com/",
    midnite: "https://www.midnite.com/",
    paddypower: "https://www.paddypower.com/",
    quinnbet: "https://www.quinnbet.com/",
    skybet: "https://m.skybet.com/",
    unibet: "https://www.unibet.co.uk/",
    virginbet: "https://www.virginbet.com/",
    williamhill: "https://sports.williamhill.com/",
  };

  const EXCHANGE_META = {
    smarkets: { id: "smarkets", name: "Smarkets", deposit_url: "https://smarkets.com/" },
    betfair_ex_uk: { id: "betfair_ex_uk", name: "Betfair Exchange", deposit_url: "https://www.betfair.com/exchange/plus/" },
    matchbook: { id: "matchbook", name: "Matchbook", deposit_url: "https://www.matchbook.com/" },
  };

  const PROVIDER_NAMES = {
    propline: "PropLine",
    the_odds_api: "The Odds API",
    oddspapi: "OddsPapi",
    manual: "Manual entry",
  };

  const API_PROVIDERS = ["the_odds_api", "oddspapi", "propline"];

  /* -------------------------------------------------------------------------
   * Exact integer-pence calculator maths (mirrors src/calculator.rs & src/calculators.rs)
   * ------------------------------------------------------------------------- */

  function pence(value) {
    const scaled = Math.abs(value) * 100;
    const adjusted = scaled + Math.max(scaled, 1) * Number.EPSILON;
    const rounded = Math.round(adjusted) * (value < 0 ? -1 : 1);
    return rounded === 0 ? 0 : rounded;
  }

  function round2(value) {
    if (!Number.isFinite(value) || value <= 0) return 0;
    return Math.floor(value * 100 + 0.5) / 100;
  }

  function round2Signed(value) {
    if (!Number.isFinite(value)) return 0;
    const r = Math.round(value * 100) / 100;
    return r === 0 ? 0 : r;
  }

  function pounds(p) {
    return p / 100;
  }

  function validOdds(v) {
    return Number.isFinite(v) && v > 1 && v <= MAX_ODDS;
  }

  function validStake(v) {
    return Number.isFinite(v) && v > 0 && v <= MAX_STAKE;
  }

  function validCommission(v) {
    return Number.isFinite(v) && v >= 0 && v < 100;
  }

  function validPct(v) {
    return Number.isFinite(v) && v >= 0 && v <= 100;
  }

  function validBoostPct(v) {
    return Number.isFinite(v) && v > 0 && v <= 1000;
  }

  function boostedOdds(back, boostPct) {
    return 1 + (back - 1) * (1 + boostPct / 100);
  }

  function cleanLabel(raw, fallback) {
    const s = String(raw ?? "").trim();
    return s ? s.slice(0, 120) : fallback;
  }

  function slugify(raw) {
    return String(raw ?? "").trim().toLowerCase().replace(/[^a-z0-9]+/g, "_").replace(/^_+|_+$/g, "");
  }

  function bookIdentity(name) {
    let lower = String(name ?? "").trim().toLowerCase();
    for (const suffix of [" united kingdom", " great britain", " uk", "_uk", " (uk)", " sportsbook"]) {
      if (lower.endsWith(suffix)) {
        lower = lower.slice(0, -suffix.length);
        break;
      }
    }
    return lower.replace(/[^a-z0-9]/g, "");
  }

  function validFeedKey(feed) {
    return typeof feed === "string" && feed.length <= 64 && /^[a-z0-9_-]*$/i.test(feed);
  }

  function cashStakeFor(kind, stake) {
    return kind === "qualifying" ? stake : 0;
  }

  function backWinFor(kind, stake, back) {
    return kind === "freebet_sr" ? stake * back : stake * (back - 1);
  }

  function evalStandardLay(back, lay, stake, rate, kind, rawLay) {
    const cashStake = cashStakeFor(kind, stake);
    const backWin = backWinFor(kind, stake, back);
    const layStake = round2(rawLay);
    const liability = layStake * (lay - 1);
    const winP = pence(backWin - liability);
    const loseP = pence(layStake * (1 - rate) - cashStake);
    return {
      lay_stake: layStake,
      liability: round2(liability),
      cash: round2(cashStake + liability),
      win: pounds(winP),
      lose: pounds(loseP),
      expected_pence: Math.min(winP, loseP),
    };
  }

  function calculateCore(prices) {
    const { back, lay, stake, commission, mode, stake_returned, boost_pct = 0 } = prices || {};
    if (mode === "manual" || !validOdds(back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission)) {
      throw new ApiError(400, "Enter decimal odds above 1, a positive stake and commission below 100%.");
    }
    if (mode === "boost" && !validBoostPct(boost_pct)) {
      throw new ApiError(400, "Enter a profit boost percentage above 0% and up to 1,000%.");
    }
    const rate = commission / 100;
    const cashStake = (mode === "qualifying" || mode === "boost") ? stake : 0;
    const effectiveBack = mode === "boost" ? boostedOdds(back, boost_pct) : back;
    const backWin = mode === "freebet" && stake_returned ? stake * effectiveBack : stake * (effectiveBack - 1);
    const layStake = round2((backWin + cashStake) / (lay - rate));
    const liability = layStake * (lay - 1);
    const winP = pence(backWin - liability);
    const loseP = pence(layStake * (1 - rate) - cashStake);
    return {
      lay_stake: layStake,
      liability,
      cash: cashStake + liability,
      win: pounds(winP),
      lose: pounds(loseP),
      expected_pence: Math.min(winP, loseP),
    };
  }

  function calculateStandard(input) {
    const { back, lay, stake, commission, kind = "qualifying", lay_mode = "standard", custom_lay_stake = null } = input;
    if (!validOdds(back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission)) {
      throw new ApiError(400, "Enter decimal odds above 1, a positive stake and commission below 100%.");
    }
    const rate = commission / 100;
    const cashStake = cashStakeFor(kind, stake);
    const backWin = backWinFor(kind, stake, back);
    const stdStake = (backWin + cashStake) / (lay - rate);
    const ulStake = kind === "qualifying" ? backWin / (lay - 1) : stdStake * 0.85;
    const olStake = kind === "qualifying" ? cashStake / (1 - rate) : stdStake * 1.15;

    const standard = evalStandardLay(back, lay, stake, rate, kind, stdStake);
    const underlay = evalStandardLay(back, lay, stake, rate, kind, ulStake);
    const overlay = evalStandardLay(back, lay, stake, rate, kind, olStake);

    let active = standard;
    if (lay_mode === "underlay") active = underlay;
    else if (lay_mode === "overlay") active = overlay;
    else if (lay_mode === "custom") {
      const custom = custom_lay_stake == null ? standard.lay_stake : Number(custom_lay_stake);
      if (!Number.isFinite(custom) || custom < 0 || custom > MAX_ROLLOVER) {
        throw new ApiError(400, "Enter a valid custom lay stake.");
      }
      active = evalStandardLay(back, lay, stake, rate, kind, custom);
    }

    const rating_pct = kind === "qualifying"
      ? round2Signed(100 + (pounds(standard.expected_pence) / stake) * 100)
      : round2Signed((pounds(standard.expected_pence) / stake) * 100);

    return { calculator: "standard", active, standard, underlay, overlay, rating_pct };
  }

  function calculateMoneyBack(input) {
    const {
      back, lay, stake, commission, refund_amount, retention_pct,
      trigger_probability_pct = null, underlay = false,
    } = input;
    if (!validOdds(back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission)) {
      throw new ApiError(400, "Enter decimal odds above 1, a positive stake and commission below 100%.");
    }
    if (!validStake(refund_amount) || !validPct(retention_pct)) {
      throw new ApiError(400, "Enter a valid refund amount and retention between 0% and 100%.");
    }
    const trigger = trigger_probability_pct == null ? 100 : Number(trigger_probability_pct);
    if (!Number.isFinite(trigger) || trigger <= 0 || trigger > 100) {
      throw new ApiError(400, "Enter a refund trigger probability above 0% and up to 100%.");
    }
    const rate = commission / 100;
    const is_conditional = trigger < 99.999;
    const refundExact = refund_amount * (retention_pct / 100);
    const refund_value = round2(refundExact);
    const backWin = stake * (back - 1);
    let rawLay;
    if (underlay) rawLay = backWin / (lay - 1);
    else if (is_conditional) rawLay = (stake * back) / (lay - rate);
    else rawLay = Math.max(0, (stake * back - refundExact) / (lay - rate));

    const lay_stake = round2(rawLay);
    const liability = lay_stake * (lay - 1);
    const winP = pence(backWin - liability);
    const loseNoRefP = pence(lay_stake * (1 - rate) - stake);
    const loseWithRefP = pence(lay_stake * (1 - rate) - stake + refundExact);
    const qualifying_loss_pence = Math.min(winP, loseNoRefP);
    const expected_pence = is_conditional
      ? pence(pounds(qualifying_loss_pence) + (trigger / 100) * refundExact)
      : Math.min(winP, loseWithRefP);

    return {
      calculator: "money_back",
      refund_amount: round2(refund_amount),
      retention_pct: round2Signed(retention_pct),
      refund_value,
      trigger_probability_pct: round2Signed(trigger),
      lay_stake,
      liability: round2(liability),
      cash: round2(stake + liability),
      win: pounds(winP),
      lose_with_refund: pounds(loseWithRefP),
      lose_no_refund: pounds(loseNoRefP),
      expected_pence,
      qualifying_loss_pence,
      is_conditional,
    };
  }

  function calculateAcca(input) {
    const { stake, commission, refund_amount = 0, retention_pct = 75, legs = [] } = input;
    if (!validStake(stake) || !validCommission(commission)) {
      throw new ApiError(400, "Enter a positive stake up to £10,000 and commission below 100%.");
    }
    if (legs.length < 2 || legs.length > 10) {
      throw new ApiError(400, "Enter between 2 and 10 accumulator legs.");
    }
    if (!Number.isFinite(refund_amount) || refund_amount < 0 || refund_amount > MAX_STAKE || !validPct(retention_pct)) {
      throw new ApiError(400, "Enter a valid refund amount and retention percentage.");
    }
    for (const leg of legs) {
      if (!validOdds(leg.back) || !validOdds(leg.lay)) {
        throw new ApiError(400, "Enter decimal back and lay odds above 1 for every leg.");
      }
    }
    const n = legs.length;
    const rate = commission / 100;
    const refundExact = refund_amount * (retention_pct / 100);
    let combinedBack = 1;
    let layProduct = 1;
    let oneLossSum = 0;
    for (const leg of legs) {
      combinedBack *= leg.back;
      layProduct *= leg.lay;
      oneLossSum += leg.lay - 1;
    }
    const pAllWin = 1 / layProduct;
    const pOneLoss = pAllWin * oneLossSum;
    const no_lay_ev_pence = pence(stake * combinedBack * pAllWin + refundExact * pOneLoss - stake);

    const v0 = new Array(n + 1).fill(0);
    const v1 = new Array(n + 1).fill(0);
    const v0Plain = new Array(n + 1).fill(0);
    v0[n] = stake * combinedBack;
    v1[n] = refundExact;
    v0Plain[n] = stake * combinedBack;

    const lay0 = new Array(n).fill(0);
    const lay1 = new Array(n).fill(0);

    for (let k = n - 1; k >= 0; k -= 1) {
      const denom = legs[k].lay - rate;
      const s1 = Math.max(0, v1[k + 1] / denom);
      lay1[k] = s1;
      v1[k] = s1 * (1 - rate);

      const s0 = Math.max(0, (v0[k + 1] - v1[k + 1]) / denom);
      lay0[k] = s0;
      v0[k] = v1[k + 1] + s0 * (1 - rate);

      const sPlain = Math.max(0, v0Plain[k + 1] / denom);
      v0Plain[k] = sPlain * (1 - rate);
    }

    return {
      calculator: "acca",
      combined_back: Math.round(combinedBack * 10000) / 10000,
      lay_product: Math.round(layProduct * 10000) / 10000,
      refund_amount: round2(refund_amount),
      retention_pct: round2Signed(retention_pct),
      refund_value: round2(refundExact),
      p_all_win_pct: round2Signed(pAllWin * 100),
      p_one_loss_pct: round2Signed(pOneLoss * 100),
      no_lay_ev_pence,
      lock_in_profit_pence: pence(v0[0] - stake),
      standard_seq_profit_pence: pence(v0Plain[0] - stake),
      legs: legs.map((leg, idx) => {
        const l0 = round2(lay0[idx]);
        const l1 = round2(lay1[idx]);
        return {
          label: cleanLabel(leg.label, "Leg " + (idx + 1)),
          back: leg.back,
          lay: leg.lay,
          lay_if_0_losses: l0,
          liability_if_0_losses: round2(l0 * (leg.lay - 1)),
          lay_if_1_loss: l1,
          liability_if_1_loss: round2(l1 * (leg.lay - 1)),
        };
      }),
    };
  }

  function calculateEarlyPayout(input) {
    const { back, lay, stake, commission, cashout_back_odds, cashout_commission = null, custom_lay_stake = null } = input;
    const coComm = cashout_commission == null ? commission : Number(cashout_commission);
    if (!validOdds(back) || !validOdds(lay) || !validOdds(cashout_back_odds) || !validStake(stake) || !validCommission(commission) || !validCommission(coComm)) {
      throw new ApiError(400, "Enter decimal odds above 1, a positive stake and commission below 100%.");
    }
    const rate = commission / 100;
    const rate2 = coComm / 100;
    const init_lay_stake = custom_lay_stake != null
      ? round2(Number(custom_lay_stake))
      : round2((stake * back) / (lay - rate));
    const initLiability = init_lay_stake * (lay - 1);
    const bookieProfit = stake * (back - 1);
    const qlP = Math.min(pence(bookieProfit - initLiability), pence(init_lay_stake * (1 - rate) - stake));
    const fullTurnP = pence(bookieProfit + init_lay_stake * (1 - rate));
    const denom = 1 + (cashout_back_odds - 1) * (1 - rate2);
    const cashout_back_stake = round2((init_lay_stake * (lay - rate)) / denom);
    const lockedWinP = pence(bookieProfit - initLiability + cashout_back_stake * (cashout_back_odds - 1) * (1 - rate2));
    const lockedComebackP = pence(bookieProfit + init_lay_stake * (1 - rate) - cashout_back_stake);
    return {
      calculator: "early_payout",
      init_lay_stake,
      init_liability: round2(initLiability),
      qualifying_loss: pounds(qlP),
      full_turnaround_profit: pounds(fullTurnP),
      cashout_back_stake,
      locked_profit_win: pounds(lockedWinP),
      locked_profit_comeback: pounds(lockedComebackP),
      guaranteed_locked_profit: pounds(Math.min(lockedWinP, lockedComebackP)),
    };
  }

  function calculateEachWay(input) {
    const { stake, win_back, place_fraction_den, win_lay, place_lay, commission } = input;
    if (!validStake(stake) || !validOdds(win_back) || !validOdds(win_lay) || !validOdds(place_lay) || !validCommission(commission) || !Number.isFinite(place_fraction_den) || place_fraction_den < 1 || place_fraction_den > 20) {
      throw new ApiError(400, "Enter valid Each Way odds, stake, place fraction (e.g. 4 or 5) and commission.");
    }
    const rate = commission / 100;
    const placeBack = 1 + (win_back - 1) / place_fraction_den;
    const winLay = round2((stake * win_back) / (win_lay - rate));
    const winLiab = winLay * (win_lay - 1);
    const placeLay = round2((stake * placeBack) / (place_lay - rate));
    const placeLiab = placeLay * (place_lay - 1);

    const winBackNet = stake * (win_back - 1) - winLiab;
    const winLayNet = winLay * (1 - rate) - stake;
    const placeBackNet = stake * (placeBack - 1) - placeLiab;
    const placeLayNet = placeLay * (1 - rate) - stake;

    const pWin = pence(winBackNet + placeBackNet);
    const pPlace = pence(winLayNet + placeBackNet);
    const pLose = pence(winLayNet + placeLayNet);
    const pExtra = pence(winLayNet + stake * (placeBack - 1) + placeLay * (1 - rate));
    const qlP = Math.min(pWin, pPlace, pLose);
    const implied_odds = qlP < 0 ? round2Signed(pExtra / (-qlP)) : 0;

    return {
      calculator: "each_way",
      place_back: Math.round(placeBack * 1000) / 1000,
      total_stake: round2(stake * 2),
      win_lay_stake: winLay,
      win_liability: round2(winLiab),
      place_lay_stake: placeLay,
      place_liability: round2(placeLiab),
      total_liability: round2(winLiab + placeLiab),
      profit_win: pounds(pWin),
      profit_place: pounds(pPlace),
      profit_lose: pounds(pLose),
      qualifying_loss: pounds(qlP),
      profit_extra_place: pounds(pExtra),
      implied_odds,
    };
  }

  function calculateDutching(input) {
    const { stake, mode = "total_stake", first_is_freebet_snr = false, outcomes = [] } = input;
    if (!validStake(stake) || outcomes.length < 2 || outcomes.length > 6) {
      throw new ApiError(400, "Enter a positive stake and between 2 and 6 outcomes.");
    }
    for (const o of outcomes) {
      if (!validOdds(o.odds) || !validCommission(o.commission ?? 0)) {
        throw new ApiError(400, "Enter decimal odds above 1 and commission below 100% for every outcome.");
      }
    }
    const eff = outcomes.map(o => 1 + (o.odds - 1) * (1 - (o.commission ?? 0) / 100));
    const overround_pct = round2Signed(outcomes.reduce((s, o) => s + 100 / o.odds, 0));

    let stakes;
    if (first_is_freebet_snr || mode === "first_stake") {
      const firstRet = first_is_freebet_snr
        ? stake * (outcomes[0].odds - 1) * (1 - (outcomes[0].commission ?? 0) / 100)
        : stake * eff[0];
      stakes = eff.map((m, idx) => (idx === 0 ? round2(stake) : round2(firstRet / m)));
    } else {
      const invSum = eff.reduce((s, m) => s + 1 / m, 0);
      const target = stake / invSum;
      stakes = eff.map(m => round2(target / m));
    }

    const total_cash_outlay = round2(stakes.reduce((s, v, idx) => s + (idx === 0 && first_is_freebet_snr ? 0 : v), 0));
    let minProfitP = Infinity;
    const resultOutcomes = outcomes.map((o, idx) => {
      const s = stakes[idx];
      const ret = idx === 0 && first_is_freebet_snr
        ? s * (o.odds - 1) * (1 - (o.commission ?? 0) / 100)
        : s * eff[idx];
      const profitP = pence(ret - total_cash_outlay);
      if (profitP < minProfitP) minProfitP = profitP;
      return {
        label: cleanLabel(o.label, "Outcome " + (idx + 1)),
        odds: o.odds,
        commission: o.commission ?? 0,
        stake: s,
        return_amount: round2(ret),
        profit: pounds(profitP),
      };
    });

    return {
      calculator: "dutching",
      total_cash_outlay,
      guaranteed_profit: pounds(Number.isFinite(minProfitP) ? minProfitP : 0),
      overround_pct,
      outcomes: resultOutcomes,
    };
  }

  function calculatePartialLay(input) {
    const { back, stake, matched_lay_stake, matched_lay_odds, new_lay_odds, commission, kind = "qualifying" } = input;
    if (!validOdds(back) || !validOdds(matched_lay_odds) || !validOdds(new_lay_odds) || !validStake(stake) || !validCommission(commission) || !Number.isFinite(matched_lay_stake) || matched_lay_stake < 0 || matched_lay_stake > MAX_ROLLOVER) {
      throw new ApiError(400, "Enter valid odds, stake, already-matched lay stake, and commission.");
    }
    const rate = commission / 100;
    const cashStake = cashStakeFor(kind, stake);
    const backWin = backWinFor(kind, stake, back);
    const matchedLiab = matched_lay_stake * (matched_lay_odds - 1);
    const winSoFar = backWin - matchedLiab;
    const loseSoFar = matched_lay_stake * (1 - rate) - cashStake;
    const remLay = round2(Math.max(0, (winSoFar - loseSoFar) / (new_lay_odds - rate)));
    const remLiab = remLay * (new_lay_odds - 1);
    const winP = pence(winSoFar - remLiab);
    const loseP = pence(loseSoFar + remLay * (1 - rate));
    return {
      calculator: "partial_lay",
      remaining_lay_stake: remLay,
      remaining_liability: round2(remLiab),
      matched_liability: round2(matchedLiab),
      total_liability: round2(matchedLiab + remLiab),
      win: pounds(winP),
      lose: pounds(loseP),
      expected_pence: Math.min(winP, loseP),
    };
  }

  function calculateRule4(input) {
    const { back, lay, stake, commission, deduction_p, kind = "qualifying", existing_lay_stake = null } = input;
    if (!validOdds(back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission) || !Number.isFinite(deduction_p) || deduction_p < 0 || deduction_p > 90) {
      throw new ApiError(400, "Enter valid odds, stake, commission and Rule 4 deduction (0p to 90p).");
    }
    const adjustedBack = 1 + (back - 1) * (1 - deduction_p / 100);
    if (!validOdds(adjustedBack)) throw new ApiError(400, "Adjusted back odds must remain above 1.0.");
    const rate = commission / 100;
    const cashStake = cashStakeFor(kind, stake);
    const backWin = backWinFor(kind, stake, adjustedBack);
    const rec = evalStandardLay(adjustedBack, lay, stake, rate, kind, (backWin + cashStake) / (lay - rate));
    let existing_win = null;
    let existing_lose = null;
    if (existing_lay_stake != null) {
      const ex = evalStandardLay(adjustedBack, lay, stake, rate, kind, Number(existing_lay_stake));
      existing_win = ex.win;
      existing_lose = ex.lose;
    }
    return {
      calculator: "rule4",
      adjusted_back: Math.round(adjustedBack * 1000) / 1000,
      deduction_p: round2Signed(deduction_p),
      recommended_lay_stake: rec.lay_stake,
      recommended_liability: rec.liability,
      win: rec.win,
      lose: rec.lose,
      expected_pence: rec.expected_pence,
      existing_win,
      existing_lose,
    };
  }

  function calculateOddsBoost(input) {
    const { boosted_back, normal_back = null, lay, stake, commission } = input;
    if (!validOdds(boosted_back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission)) {
      throw new ApiError(400, "Enter boosted back odds, lay odds, a positive stake and commission below 100%.");
    }
    if (normal_back != null && !validOdds(normal_back)) {
      throw new ApiError(400, "Enter normal back odds above 1.0 or leave blank.");
    }
    const rate = commission / 100;
    const evalBoost = (b, l) => evalStandardLay(b, lay, stake, rate, "qualifying", l);
    const equal_profit = evalBoost(boosted_back, (stake * boosted_back) / (lay - rate));
    const profit_on_bookie = evalBoost(boosted_back, stake / (1 - rate));
    const profit_on_exchange = evalBoost(boosted_back, (stake * (boosted_back - 1)) / (lay - 1));
    let extra_profit_vs_normal = null;
    if (normal_back != null) {
      const normOpt = evalBoost(normal_back, (stake * normal_back) / (lay - rate));
      extra_profit_vs_normal = pounds(equal_profit.expected_pence - normOpt.expected_pence);
    }
    return {
      calculator: "odds_boost",
      equal_profit,
      profit_on_bookie,
      profit_on_exchange,
      extra_profit_vs_normal,
    };
  }

  function calculateRollover(input) {
    const { deposit = 0, bonus, wagering_multiplier, applies_to_deposit_and_bonus = false, qualifying_loss_pct, avg_odds = 3.0 } = input;
    if (!Number.isFinite(deposit) || deposit < 0 || deposit > MAX_ROLLOVER || !Number.isFinite(bonus) || bonus <= 0 || bonus > MAX_ROLLOVER || !Number.isFinite(wagering_multiplier) || wagering_multiplier <= 0 || wagering_multiplier > 200 || !validPct(qualifying_loss_pct) || !validOdds(avg_odds)) {
      throw new ApiError(400, "Enter valid deposit, bonus, wagering multiplier, loss % and average odds.");
    }
    const base = applies_to_deposit_and_bonus ? deposit + bonus : bonus;
    const totalWagering = base * wagering_multiplier;
    const lossRate = qualifying_loss_pct / 100;
    const fullCost = totalWagering * lossRate;
    const consEvP = pence(bonus - fullCost);
    const bankroll = Math.max(deposit + bonus, bonus);
    const bustTurn = Math.min(totalWagering, bankroll * avg_odds);
    const bustEvP = pence(bonus - bustTurn * lossRate);
    return {
      calculator: "rollover",
      total_wagering: round2(totalWagering),
      full_rollover_cost: round2(fullCost),
      conservative_ev: pounds(consEvP),
      bustout_expected_turnover: round2(bustTurn),
      bustout_ev: pounds(bustEvP),
      breakeven_loss_pct: totalWagering > 0 ? round2Signed((bonus / totalWagering) * 100) : 0,
      positive_ev: bustEvP > 0,
    };
  }

  function evaluateCalculator(body) {
    switch (body?.calculator) {
      case "standard": return calculateStandard(body);
      case "money_back": return calculateMoneyBack(body);
      case "acca": return calculateAcca(body);
      case "early_payout": return calculateEarlyPayout(body);
      case "each_way": return calculateEachWay(body);
      case "dutching": return calculateDutching(body);
      case "partial_lay": return calculatePartialLay(body);
      case "rule4": return calculateRule4(body);
      case "odds_boost": return calculateOddsBoost(body);
      case "rollover": return calculateRollover(body);
      default: throw new ApiError(400, "Unknown calculator type.");
    }
  }

  /* -------------------------------------------------------------------------
   * Sample Demo Workspace Data (mirrors DockOdds SQLite seed + rich activity)
   * ------------------------------------------------------------------------- */

  function isoOffset(daysOffset, hourUtc = 15, minuteUtc = 0) {
    const d = new Date();
    d.setUTCDate(d.getUTCDate() + daysOffset);
    d.setUTCHours(hourUtc, minuteUtc, 0, 0);
    return d.toISOString();
  }

  function ukDateString(daysOffset = 0) {
    const d = new Date();
    d.setUTCDate(d.getUTCDate() + daysOffset);
    return d.toISOString().slice(0, 10);
  }

  function monthStartIso(monthsAgo) {
    const now = new Date();
    const d = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth() - monthsAgo, 1, 0, 0, 0));
    return d.toISOString();
  }

  function nextQuotaResetDate() {
    const now = new Date();
    const y = now.getUTCMonth() === 11 ? now.getUTCFullYear() + 1 : now.getUTCFullYear();
    const m = now.getUTCMonth() === 11 ? 1 : now.getUTCMonth() + 2;
    return String(y).padStart(4, "0") + "-" + String(m).padStart(2, "0") + "-01";
  }

  function defaultSports() {
    return [
      {
        id: "football",
        name: "Football",
        enabled: true,
        leagues: [
          { key: "soccer_epl", name: "Premier League" },
          { key: "soccer_efl_champ", name: "Championship" },
          { key: "soccer_spain_la_liga", name: "La Liga" },
        ],
      },
      {
        id: "horse_racing",
        name: "Horse Racing",
        enabled: true,
        leagues: [
          { key: "horse_racing_uk", name: "UK Horse Racing" },
        ],
      },
    ];
  }

  function defaultTheme() {
    return {
      banner_start: "#16392e",
      banner_end: "#112d24",
      banner_angle: 180,
      accent: "#126149",
      background: "#f2f5f3",
      usage_high: "#0f6b4a",
      usage_mid: "#d97706",
      usage_low: "#b4232c",
      usage_warn_pct: 80,
      usage_smooth: true,
    };
  }

  function buildSampleFixtures() {
    return [
      {
        id: "fx_ars_che",
        league: "soccer_epl",
        event: "Arsenal v Chelsea",
        starts_at: isoOffset(1, 12, 30),
        outcomes: [
          { selection: "Arsenal", lay: 2.14, avail: 240, backs: { coral: 2.1, bet365: 2.12, skybet: 2.08, paddypower: 2.1, ladbrokes: 2.1, williamhill: 2.1, betfred: 2.08 } },
          { selection: "Draw", lay: 3.6, avail: 118, backs: { coral: 3.5, bet365: 3.55, skybet: 3.5, paddypower: 3.5, ladbrokes: 3.5, williamhill: 3.45 } },
          { selection: "Chelsea", lay: 3.75, avail: 165, backs: { coral: 3.6, bet365: 3.7, skybet: 3.6, paddypower: 3.65, ladbrokes: 3.6, williamhill: 3.6 } },
        ],
      },
      {
        id: "fx_liv_avl",
        league: "soccer_epl",
        event: "Liverpool v Aston Villa",
        starts_at: isoOffset(1, 15, 0),
        outcomes: [
          { selection: "Liverpool", lay: 1.64, avail: 520, backs: { bet365: 1.62, coral: 1.61, skybet: 1.62, paddypower: 1.62, ladbrokes: 1.61, williamhill: 1.6 } },
          { selection: "Draw", lay: 4.5, avail: 94, backs: { bet365: 4.4, coral: 4.33, skybet: 4.33, paddypower: 4.4, ladbrokes: 4.33, williamhill: 4.33 } },
          { selection: "Aston Villa", lay: 5.8, avail: 78, backs: { bet365: 5.6, coral: 5.5, skybet: 5.5, paddypower: 5.6, ladbrokes: 5.5, williamhill: 5.5 } },
        ],
      },
      {
        id: "fx_mci_bou",
        league: "soccer_epl",
        event: "Man City v Bournemouth",
        starts_at: isoOffset(1, 17, 30),
        outcomes: [
          { selection: "Man City", lay: 1.42, avail: 610, backs: { coral: 1.4, bet365: 1.41, skybet: 1.4, paddypower: 1.4, ladbrokes: 1.4, williamhill: 1.38 } },
          { selection: "Draw", lay: 5.2, avail: 82, backs: { coral: 5.0, bet365: 5.1, skybet: 5.0, paddypower: 5.0, ladbrokes: 5.0, williamhill: 5.0 } },
          { selection: "Bournemouth", lay: 8.2, avail: 44, backs: { coral: 7.5, bet365: 7.8, skybet: 7.5, paddypower: 7.5, ladbrokes: 7.5, williamhill: 7.5 } },
        ],
      },
      {
        id: "fx_new_bha",
        league: "soccer_epl",
        event: "Newcastle v Brighton",
        starts_at: isoOffset(2, 14, 0),
        outcomes: [
          { selection: "Newcastle", lay: 1.96, avail: 295, backs: { skybet: 1.93, coral: 1.92, bet365: 1.95, paddypower: 1.92, ladbrokes: 1.92, williamhill: 1.91 } },
          { selection: "Draw", lay: 3.7, avail: 112, backs: { skybet: 3.6, coral: 3.6, bet365: 3.65, paddypower: 3.6, ladbrokes: 3.6, williamhill: 3.55 } },
          { selection: "Brighton", lay: 4.2, avail: 88, backs: { skybet: 4.1, coral: 4.0, bet365: 4.1, paddypower: 4.0, ladbrokes: 4.0, williamhill: 4.0 } },
        ],
      },
      {
        id: "fx_tot_eve",
        league: "soccer_epl",
        event: "Tottenham v Everton",
        starts_at: isoOffset(2, 16, 30),
        outcomes: [
          { selection: "Tottenham", lay: 1.78, avail: 310, backs: { paddypower: 1.75, bet365: 1.76, coral: 1.74, skybet: 1.75, ladbrokes: 1.74, williamhill: 1.75 } },
          { selection: "Everton", lay: 5.7, avail: 64, backs: { paddypower: 5.5, bet365: 5.5, coral: 5.4, skybet: 5.5, ladbrokes: 5.4, williamhill: 5.5 } },
        ],
      },
      {
        id: "fx_whu_ful",
        league: "soccer_epl",
        event: "West Ham v Fulham",
        starts_at: isoOffset(3, 19, 45),
        outcomes: [
          { selection: "West Ham", lay: 2.44, avail: 142, backs: { ladbrokes: 2.4, coral: 2.4, bet365: 2.42, skybet: 2.38, paddypower: 2.4, williamhill: 2.38 } },
          { selection: "Fulham", lay: 3.15, avail: 98, backs: { ladbrokes: 3.05, coral: 3.1, bet365: 3.1, skybet: 3.05, paddypower: 3.05, williamhill: 3.05 } },
        ],
      },
      {
        id: "fx_lee_sun",
        league: "soccer_efl_champ",
        event: "Leeds v Sunderland",
        starts_at: isoOffset(1, 19, 45),
        outcomes: [
          { selection: "Leeds", lay: 1.74, avail: 210, backs: { coral: 1.72, bet365: 1.73, skybet: 1.72, paddypower: 1.72, ladbrokes: 1.72, williamhill: 1.7 } },
          { selection: "Draw", lay: 4.6, avail: 76, backs: { coral: 4.5, bet365: 4.5, skybet: 4.4, paddypower: 4.5, ladbrokes: 4.4, williamhill: 4.4 } },
        ],
      },
      {
        id: "fx_she_bur",
        league: "soccer_efl_champ",
        event: "Sheffield Utd v Burnley",
        starts_at: isoOffset(2, 19, 45),
        outcomes: [
          { selection: "Sheffield Utd", lay: 2.36, avail: 165, backs: { coral: 2.32, bet365: 2.35, skybet: 2.3, paddypower: 2.32, ladbrokes: 2.3, williamhill: 2.3 } },
          { selection: "Burnley", lay: 3.35, avail: 88, backs: { coral: 3.25, bet365: 3.3, skybet: 3.25, paddypower: 3.25, ladbrokes: 3.25, williamhill: 3.2 } },
        ],
      },
      {
        id: "fx_atm_sev",
        league: "soccer_spain_la_liga",
        event: "Atletico v Sevilla",
        starts_at: isoOffset(2, 20, 0),
        outcomes: [
          { selection: "Atletico", lay: 1.88, avail: 260, backs: { bet365: 1.85, coral: 1.84, skybet: 1.85, paddypower: 1.84, ladbrokes: 1.84, williamhill: 1.83 } },
          { selection: "Sevilla", lay: 5.2, avail: 52, backs: { bet365: 5.0, coral: 4.9, skybet: 5.0, paddypower: 5.0, ladbrokes: 4.9, williamhill: 4.9 } },
        ],
      },
      {
        id: "fx_bar_val",
        league: "soccer_spain_la_liga",
        event: "Barcelona v Valencia",
        starts_at: isoOffset(3, 17, 15),
        outcomes: [
          { selection: "Barcelona", lay: 1.54, avail: 380, backs: { bet365: 1.52, coral: 1.51, skybet: 1.52, paddypower: 1.52, ladbrokes: 1.51, williamhill: 1.5 } },
          { selection: "Draw", lay: 4.9, avail: 74, backs: { bet365: 4.75, coral: 4.7, skybet: 4.7, paddypower: 4.75, ladbrokes: 4.7, williamhill: 4.6 } },
        ],
      },
      {
        id: "fx_chelt_1425",
        league: "horse_racing_uk",
        event: "14:25 Cheltenham",
        starts_at: isoOffset(1, 14, 25),
        outcomes: [
          { selection: "Emerald Harbor", lay: 6.2, avail: 62, backs: { skybet: 6.0, bet365: 6.0, coral: 5.8, paddypower: 6.0, williamhill: 6.0, ladbrokes: 5.8 } },
          { selection: "Northern Vale", lay: 3.45, avail: 115, backs: { skybet: 3.4, bet365: 3.4, coral: 3.35, paddypower: 3.4, williamhill: 3.35, ladbrokes: 3.35 } },
        ],
      },
      {
        id: "fx_ascot_1605",
        league: "horse_racing_uk",
        event: "16:05 Ascot",
        starts_at: isoOffset(1, 16, 5),
        outcomes: [
          { selection: "Silver Crest", lay: 4.4, avail: 95, backs: { skybet: 4.33, bet365: 4.33, coral: 4.2, paddypower: 4.33, williamhill: 4.2, ladbrokes: 4.2 } },
          { selection: "Copper Crown", lay: 2.84, avail: 140, backs: { skybet: 2.8, bet365: 2.8, coral: 2.75, paddypower: 2.8, williamhill: 2.75, ladbrokes: 2.75 } },
        ],
      },
    ];
  }

  function buildSampleGmailOffers() {
    return [
      {
        message_id: "demo-mail-101",
        email_uid: "101",
        offer_index: 1,
        email_offer_count: 1,
        subject: "Weekend £5 Free Bet Reload Offer",
        from: "Coral Offers <offers@coral.co.uk>",
        received_at: isoOffset(0, 8, 15),
        snippet: "Bet £10 on any Premier League single at min odds 1.50 and get a £5 Free Bet.",
        matched_keywords: ["free bet", "reload"],
        detected_book: "coral",
        detected_book_name: "Coral",
        qualifying_count: 1,
        qualifying_stake: 10,
        qualifying_format: "single",
        qualifying_acca: null,
        min_odds: 1.5,
        free_count: 1,
        free_stake: 5,
        reward_format: "single",
        reward_acca: null,
        reward_min_odds: null,
        free_stake_returned: false,
        score: 96,
        dismissed: false,
        added_task_id: null,
      },
      {
        message_id: "demo-mail-102",
        email_uid: "102",
        offer_index: 1,
        email_offer_count: 1,
        subject: "Football 4-Fold Acca — Get a £5 Free Bet",
        from: "Sky Bet <offers@skybet.com>",
        received_at: isoOffset(-1, 16, 40),
        snippet: "Place £10 on a 4-fold football acca (min 1.20/leg, combined 3.00+) and get a £5 Free Bet.",
        matched_keywords: ["free bet", "acca"],
        detected_book: "skybet",
        detected_book_name: "Sky Bet",
        qualifying_count: 1,
        qualifying_stake: 10,
        qualifying_format: "accumulator",
        qualifying_acca: { legs: 4, min_leg: 1.2, min_combined: 3.0, max_leg_gap: null, max_gap: null, verified_only: false },
        min_odds: null,
        free_count: 1,
        free_stake: 5,
        reward_format: "single",
        reward_acca: null,
        reward_min_odds: null,
        free_stake_returned: false,
        score: 91,
        dismissed: false,
        added_task_id: null,
      },
    ];
  }

  function createProfileData(seed = "demo_rich") {
    const nowIso = new Date().toISOString();
    const books = [
      {
        id: "coral",
        value: {
          name: "Coral",
          feed: "coral",
          category: "good",
          saved_category: "good",
          related_to: null,
          balance: 48.5,
          free_bet_balance: 5.0,
          balance_updated_at: isoOffset(-1, 18, 10),
          daily_offer: { enabled: true, title: "Rewards Grabber", kind: "spinner", url: "https://sports.coral.co.uk/", notes: "Free daily claw grab — resets midnight UK." },
          welcome_offer: { title: "Bet £5 Get £20", qualifying_count: 1, qualifying_stake: 5, qualifying_min_odds: 1.5, free_count: 4, free_stake: 5, stake_returned: false, terms: "4× £5 free bets valid 7 days.", completed: true },
        },
      },
      {
        id: "bet365",
        value: {
          name: "Bet365",
          feed: "bet365",
          category: "good",
          saved_category: "good",
          related_to: null,
          balance: 115.2,
          free_bet_balance: 0,
          balance_updated_at: isoOffset(0, 9, 15),
          daily_offer: { enabled: true, title: "Prize Matcher", kind: "free_game", url: "https://www.bet365.com/", notes: "Daily tile reveal for free bets & spins." },
          welcome_offer: { title: "Bet £10 Get £30", qualifying_count: 1, qualifying_stake: 10, qualifying_min_odds: 1.2, free_count: 3, free_stake: 10, stake_returned: false, terms: "Bet credits released after settlement.", completed: true },
        },
      },
      {
        id: "skybet",
        value: {
          name: "Sky Bet",
          feed: "skybet",
          category: "good",
          saved_category: "good",
          related_to: null,
          balance: 32.0,
          free_bet_balance: 5.0,
          balance_updated_at: isoOffset(-2, 16, 40),
          daily_offer: { enabled: true, title: "Prize Machine", kind: "spinner", url: "https://m.skybet.com/", notes: "Free daily spin at 12:00 UK." },
          welcome_offer: null,
        },
      },
      {
        id: "paddypower",
        value: {
          name: "Paddy Power",
          feed: "paddypower",
          category: "good",
          saved_category: "good",
          related_to: null,
          balance: 64.0,
          free_bet_balance: 10.0,
          balance_updated_at: isoOffset(-1, 20, 0),
          daily_offer: { enabled: true, title: "Wonder Wheel", kind: "spinner", url: "https://www.paddypower.com/", notes: "Free daily wheel spin." },
          welcome_offer: null,
        },
      },
      {
        id: "ladbrokes",
        value: {
          name: "Ladbrokes",
          feed: "ladbrokes",
          category: "good",
          saved_category: "good",
          related_to: "coral",
          balance: 20.0,
          free_bet_balance: 0,
          balance_updated_at: isoOffset(-3, 12, 0),
          daily_offer: { enabled: true, title: "Instant Spins", kind: "spinner", url: "https://sports.ladbrokes.com/", notes: "Daily wheel spin." },
          welcome_offer: null,
        },
      },
      {
        id: "williamhill",
        value: {
          name: "William Hill",
          feed: "williamhill",
          category: "good",
          saved_category: "good",
          related_to: null,
          balance: 0,
          free_bet_balance: 0,
          balance_updated_at: null,
          daily_offer: null,
          welcome_offer: null,
        },
      },
      {
        id: "betfred",
        value: {
          name: "Betfred",
          feed: "betfred",
          category: "prospective",
          saved_category: "prospective",
          related_to: null,
          balance: null,
          free_bet_balance: null,
          balance_updated_at: null,
          daily_offer: null,
          welcome_offer: { title: "Bet £10 Get £50", qualifying_count: 1, qualifying_stake: 10, qualifying_min_odds: 2.0, free_count: 5, free_stake: 10, stake_returned: false, terms: "3× £10 sports + 2× £10 acca free bets after £10 qualifier at evens (2.0+).", completed: false },
        },
      },
      {
        id: "betvictor",
        value: {
          name: "BetVictor",
          feed: "betvictor",
          category: "prospective",
          saved_category: "prospective",
          related_to: null,
          balance: null,
          free_bet_balance: null,
          balance_updated_at: null,
          daily_offer: null,
          welcome_offer: { title: "Bet £10 Get £40", qualifying_count: 1, qualifying_stake: 10, qualifying_min_odds: 2.0, free_count: 4, free_stake: 10, stake_returned: false, terms: "4× £10 free bets on settlement.", completed: false },
        },
      },
      {
        id: "888sport",
        value: {
          name: "888sport",
          feed: "888sport",
          category: "gubbed",
          saved_category: "gubbed",
          related_to: null,
          balance: 0,
          free_bet_balance: 0,
          balance_updated_at: null,
          daily_offer: null,
          welcome_offer: null,
        },
      },
    ];

    if (seed === "fresh_prospective") {
      return {
        hasHistoricalSeed: false,
        books: books.map(b => ({
          ...b,
          value: { ...b.value, category: "prospective", saved_category: "prospective", balance: null, free_bet_balance: null, balance_updated_at: null, daily_offer: null },
        })),
        tasks: [],
        clubs: [],
        bets: [],
        dailyDone: {},
        deposits: [],
        gmailOffers: [],
        exchangeBalances: { smarkets: 0, betfair_ex_uk: 0, matchbook: 0 },
      };
    }
    if (seed === "empty") {
      return {
        hasHistoricalSeed: false,
        books: [],
        tasks: [],
        clubs: [],
        bets: [],
        dailyDone: {},
        deposits: [],
        gmailOffers: [],
        exchangeBalances: { smarkets: 0, betfair_ex_uk: 0, matchbook: 0 },
      };
    }

    const offerGroup = "offer-coral-weekend";
    const tasks = [
      {
        id: "task_coral_q",
        value: {
          book: "coral",
          title: "Weekend Reload — Bet £10 Get £5 — Qualifying",
          mode: "qualifying",
          format: "single",
          stake: 10,
          note: "Place £10 on any Premier League match at 1.50+.",
          offer_group: offerGroup,
          offer_label: "Weekend Reload — Bet £10 Get £5",
          acca: null,
          plan: { league: "soccer_epl", due: ukDateString(2), free_stake_returned: false, boost_pct: null, filters: { min_back: 1.5, max_back: 5.0, max_liability: null, min_liquidity: 20 } },
          offer: { expiry: ukDateString(2), terms: "Place £10 on any Premier League match at 1.50+." },
        },
      },
      {
        id: "task_coral_fb",
        value: {
          book: "coral",
          title: "Weekend Reload — Bet £10 Get £5 — Free bet",
          mode: "freebet",
          format: "single",
          stake: 5,
          note: "Use on high odds (3.0+) for ~75% SNR extraction.",
          offer_group: offerGroup,
          offer_label: "Weekend Reload — Bet £10 Get £5",
          acca: null,
          plan: { league: "soccer_epl", due: ukDateString(4), free_stake_returned: false, boost_pct: null, filters: { min_back: 3.0, max_back: 10.0, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(4), terms: "Use on high odds (3.0+) for ~75% SNR extraction." },
        },
      },
      {
        id: "task_b365_boost",
        value: {
          book: "bet365",
          title: "Premier League +25% Profit Boost",
          mode: "boost",
          format: "single",
          stake: 10,
          note: "25% profit boost token — higher back odds maximise guaranteed locked profit.",
          offer_group: null,
          offer_label: null,
          acca: null,
          plan: { league: "soccer_epl", due: ukDateString(2), free_stake_returned: false, boost_pct: 25, filters: { min_back: null, max_back: null, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(2), terms: "Max £10 stake, 25% profit boost on singles." },
        },
      },
      {
        id: "task_sky_club",
        value: {
          book: "skybet",
          title: "Sky Bet Club — Free bet",
          mode: "freebet",
          format: "single",
          stake: 5,
          note: "Weekly Bet Club reward.",
          club_id: "club_sky",
          offer_group: "club-sky-wk",
          offer_label: "Sky Bet Club",
          acca: null,
          plan: { league: null, due: ukDateString(3), free_stake_returned: false, boost_pct: null, filters: { min_back: 3.0, max_back: null, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(3), terms: "Weekly Bet Club reward." },
        },
      },
      {
        id: "task_pp_fb",
        value: {
          book: "paddypower",
          title: "Premier League £10 Free Bet",
          mode: "freebet",
          format: "single",
          stake: 10,
          note: "Reward from Wonder Wheel.",
          offer_group: null,
          offer_label: null,
          acca: null,
          plan: { league: "soccer_epl", due: ukDateString(2), free_stake_returned: false, boost_pct: null, filters: { min_back: 3.5, max_back: 9.0, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(2), terms: "Reward from Wonder Wheel." },
        },
      },
    ];

    const clubs = [
      {
        id: "club_sky",
        queued_this_week: true,
        done_qualifying: 1,
        done_free: 0,
        open_qualifying: 0,
        open_free: 1,
        value: {
          book: "skybet",
          title: "Sky Bet Club (Bet £25 Get £5)",
          note: "Auto-queued every Monday 01:00 UK.",
          qualifying: 1,
          qualifying_stake: 25,
          free: 1,
          free_stake: 5,
          plan: { league: "soccer_epl", due: null, free_stake_returned: false, filters: { min_back: 2.0, max_back: null, max_liability: null, min_liquidity: null } },
        },
      },
      {
        id: "club_pp",
        queued_this_week: false,
        done_qualifying: 0,
        done_free: 0,
        open_qualifying: 0,
        open_free: 0,
        value: {
          book: "paddypower",
          title: "Paddy's Rewards Club (5× £5 Get £5)",
          note: "Click Add to to-dos to queue this week's bets immediately.",
          qualifying: 5,
          qualifying_stake: 5,
          free: 1,
          free_stake: 5,
          plan: { league: null, due: null, free_stake_returned: false, filters: { min_back: 1.5, max_back: null, max_liability: null, min_liquidity: null } },
        },
      },
    ];

    const bets = [
      {
        id: "bet_open_1",
        value: {
          book: "coral",
          exchange: "smarkets",
          event: "Arsenal v Chelsea",
          selection: "Arsenal",
          mode: "freebet",
          logged_at: isoOffset(0, 10, 30),
          prices: { back: 3.1, lay: 3.15, stake: 10, commission: 2, mode: "freebet", stake_returned: false, boost_pct: 0 },
          expected_pence: 657,
          settlement: null,
          withdrawals: [],
        },
      },
      {
        id: "bet_open_2",
        value: {
          book: "bet365",
          exchange: "smarkets",
          event: "Liverpool v Aston Villa",
          selection: "Liverpool",
          mode: "qualifying",
          logged_at: isoOffset(0, 9, 15),
          prices: { back: 1.62, lay: 1.64, stake: 10, commission: 2, mode: "qualifying", stake_returned: false, boost_pct: 0 },
          expected_pence: -20,
          settlement: null,
          withdrawals: [],
        },
      },
      {
        id: "bet_set_1",
        value: {
          book: "paddypower",
          exchange: "smarkets",
          event: "Aston Villa v Fulham",
          selection: "Draw",
          mode: "freebet",
          offer_group: "offer-pp-lastwk",
          offer_label: "Paddy Power Reload",
          logged_at: isoOffset(-2, 14, 0),
          prices: { back: 4.2, lay: 4.3, stake: 10, commission: 2, mode: "freebet", stake_returned: false, boost_pct: 0 },
          expected_pence: 722,
          settlement: { date: ukDateString(-1), net_pence: 722 },
          withdrawals: [{ venue: "bookmaker", account: "paddypower", amount_pence: 3200, withdrawn_at: null }],
        },
      },
      {
        id: "bet_set_2",
        value: {
          book: "skybet",
          exchange: "smarkets",
          event: "Chelsea v Brentford",
          selection: "Chelsea",
          mode: "qualifying",
          offer_group: "club-sky-wk",
          offer_label: "Sky Bet Club",
          logged_at: isoOffset(-3, 18, 20),
          prices: { back: 1.72, lay: 1.75, stake: 25, commission: 2, mode: "qualifying", stake_returned: false, boost_pct: 0 },
          expected_pence: -85,
          settlement: { date: ukDateString(-2), net_pence: -85 },
          withdrawals: [{ venue: "exchange", account: "smarkets", amount_pence: 4215, withdrawn_at: isoOffset(-2, 21, 0) }],
        },
      },
      {
        id: "bet_set_3",
        value: {
          book: "williamhill",
          exchange: "smarkets",
          event: "15:15 Newbury",
          selection: "Silver Beacon",
          mode: "freebet",
          offer_group: "offer-wh-racing",
          offer_label: "William Hill Racing Free Bet",
          logged_at: isoOffset(-4, 13, 45),
          prices: { back: 6.5, lay: 6.8, stake: 20, commission: 2, mode: "freebet", stake_returned: false, boost_pct: 0 },
          expected_pence: 1584,
          settlement: { date: ukDateString(-4), net_pence: 1584 },
          withdrawals: [{ venue: "exchange", account: "smarkets", amount_pence: 11068, withdrawn_at: isoOffset(-3, 10, 0) }],
        },
      },
      {
        id: "bet_set_4",
        value: {
          book: "ladbrokes",
          exchange: "smarkets",
          event: "Man Utd v Crystal Palace",
          selection: "Man Utd",
          mode: "qualifying",
          offer_group: "offer-pp-lastwk",
          offer_label: "Paddy Power Reload",
          logged_at: isoOffset(-6, 11, 10),
          prices: { back: 1.85, lay: 1.88, stake: 10, commission: 2, mode: "qualifying", stake_returned: false, boost_pct: 0 },
          expected_pence: -36,
          settlement: { date: ukDateString(-5), net_pence: -36 },
          withdrawals: [],
        },
      },
    ];

    const dailyDone = {
      bet365: { outcome: "done", completed_at: nowIso, note: "Matched 2 tiles" },
    };

    const deposits = [
      { id: "dep_1", venue_kind: "exchange", venue_id: "smarkets", venue_name: "Smarkets", direction: "deposit", amount_pence: 25000, recorded_at: isoOffset(-10, 9, 0), note: "Initial exchange float" },
      { id: "dep_2", venue_kind: "bookmaker", venue_id: "bet365", venue_name: "Bet365", direction: "deposit", amount_pence: 5000, recorded_at: isoOffset(-5, 11, 0), note: "Weekend offers" },
      { id: "dep_3", venue_kind: "bookmaker", venue_id: "coral", venue_name: "Coral", direction: "deposit", amount_pence: 2500, recorded_at: isoOffset(-3, 10, 0), note: "Reload float" },
    ];

    return {
      hasHistoricalSeed: true,
      books,
      tasks,
      clubs,
      bets,
      dailyDone,
      deposits,
      gmailOffers: buildSampleGmailOffers(),
      exchangeBalances: { smarkets: 342.8, betfair_ex_uk: 85.0, matchbook: 0 },
    };
  }

  function createDefaultStore() {
    return {
      nextId: 500,
      activeProfileId: "default",
      profiles: [
        { id: "default", name: "Demo User", is_default: true, data: createProfileData("demo_rich") },
      ],
      settings: {
        provider: "propline",
        value: {
          currency: "GBP",
          exchange: "smarkets",
          commission: 2,
          stake: 10,
          default_deposit_amount: 25,
          match_days: 7,
          max_matches: 40,
          odds_monthly_limit: null,
          oddspapi_monthly_limit: null,
          propline_daily_limit: null,
          qualifying_min_odds: 1.5,
          qualifying_max_odds: 5.0,
          freebet_min_odds: 3.0,
          freebet_max_odds: 10.0,
          ev_qualifying_loss_pct: 5.0,
          ev_freebet_snr_pct: 75.0,
          ev_min_threshold: 0.0,
          ev_auto_prune: true,
          daily_offers_enabled: true,
          confirm_refresh_popup: true,
          auto_refresh_enabled: false,
          share_linked_blocks: true,
          matched_exchange: null,
        },
        commission_rates: { smarkets: 2, betfair_ex_uk: 5, matchbook: 2 },
        api_limits: { the_odds_api: 500, oddspapi: 250, propline: 1000 },
        api_spent: { propline: 14, the_odds_api: 0, oddspapi: 0 },
        keys: { propline: true, the_odds_api: false, oddspapi: false },
        sports: defaultSports(),
        theme: defaultTheme(),
        external_api: { enabled: false, token_configured: false },
        email_scanner: {
          enabled: false,
          configured: true,
          email: "demo-inbox@example.com",
          host: "imap.gmail.com",
          port: 993,
          mailbox: "INBOX",
          has_password: true,
          config: {
            lookback_days: 7,
            max_messages: 50,
            keywords: ["free bet", "free bets", "reload", "bet & get", "acca", "money back"],
            filters: { allow_singles: true, allow_accas: true, exclude_bet_builders: true, exclude_non_sports: true },
            auto_add_todos: false,
            delete_after_add: false,
            last_scan_at: isoOffset(0, 8, 20),
          },
        },
      },
      maintenance: {
        config: { bet_retention_days: 180, auto_log_profit: false, profit_strategy: "lesser" },
      },
      lastRefreshedAt: new Date().toISOString(),
      pendingRefreshes: {},
    };
  }

  function loadStore() {
    try {
      const raw = window.localStorage.getItem(STORAGE_KEY);
      if (!raw) return createDefaultStore();
      const parsed = JSON.parse(raw);
      if (!parsed || !Array.isArray(parsed.profiles) || !parsed.profiles.length || !parsed.settings) {
        return createDefaultStore();
      }
      return parsed;
    } catch {
      return createDefaultStore();
    }
  }

  function saveStore(store) {
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(store));
    } catch {}
  }

  class ApiError extends Error {
    constructor(status, message) {
      super(message);
      this.status = status;
    }
  }

  const store = loadStore();
  const sampleFixtures = buildSampleFixtures();

  function activeProfile() {
    return store.profiles.find(p => p.id === store.activeProfileId) || store.profiles[0];
  }

  function activeData() {
    return activeProfile().data;
  }

  function nextId(prefix) {
    store.nextId += 1;
    return prefix + "_" + store.nextId;
  }

  function allLeaguesList() {
    const out = [];
    for (const sport of store.settings.sports) {
      if (!sport.enabled) continue;
      for (const lg of sport.leagues) out.push([lg.key, lg.name]);
    }
    return out;
  }

  function leagueDisplayName(key) {
    for (const sport of store.settings.sports) {
      const lg = (sport.leagues || []).find(item => item.key === key);
      if (lg) return lg.name;
    }
    return key;
  }

  /* -------------------------------------------------------------------------
   * Bookmaker helpers: linked gubbed cascade & link cycle detection (src/books.rs)
   * ------------------------------------------------------------------------- */

  function computeBlockedSet(books, includeLinked) {
    const blocked = new Set();
    for (const b of books) {
      if ((b.value.saved_category ?? b.value.category) === "gubbed") {
        blocked.add(b.id);
      }
    }
    if (!includeLinked) return blocked;
    const queue = [...blocked];
    while (queue.length) {
      const id = queue.pop();
      for (const row of books) {
        const parent = row.value.related_to;
        if (!parent) continue;
        let other = null;
        if (row.id === id) other = parent;
        else if (parent === id) other = row.id;
        if (other && !blocked.has(other)) {
          blocked.add(other);
          queue.push(other);
        }
      }
    }
    return blocked;
  }

  function checkLinkCycle(books, id, relatedTo) {
    let next = relatedTo || null;
    const visited = new Set([id]);
    while (next) {
      if (visited.has(next)) {
        throw new ApiError(400, "That link would create a loop.");
      }
      visited.add(next);
      const row = books.find(b => b.id === next);
      next = row?.value.related_to || null;
    }
  }

  function directoryEntries(data = activeData()) {
    const blocked = computeBlockedSet(data.books, Boolean(store.settings.value.share_linked_blocks));
    return data.books
      .map(row => {
        const saved_category = row.value.saved_category ?? row.value.category ?? "prospective";
        const category = blocked.has(row.id) ? "gubbed" : saved_category;
        return {
          id: row.id,
          value: {
            ...row.value,
            saved_category,
            category,
          },
        };
      })
      .sort((a, b) => a.value.name.toLowerCase().localeCompare(b.value.name.toLowerCase()));
  }

  function visibleBooks(data = activeData()) {
    return directoryEntries(data)
      .filter(row => row.value.category !== "gubbed")
      .map(row => ({
        id: row.id,
        value: {
          name: row.value.name,
          feed: row.value.feed,
          related_to: row.value.related_to,
          saved_category: row.value.saved_category,
        },
      }));
  }

  function pruneBlockedWork(data = activeData()) {
    const blocked = computeBlockedSet(data.books, Boolean(store.settings.value.share_linked_blocks));
    if (!blocked.size) return;
    for (const row of data.books) {
      if (blocked.has(row.id)) {
        row.value.daily_offer = null;
        delete data.dailyDone[row.id];
      }
    }
    data.tasks = data.tasks.filter(t => !blocked.has(t.value.book));
  }

  function assertBookActive(data, bookId) {
    const entries = directoryEntries(data);
    const entry = entries.find(b => b.id === bookId);
    if (!entry) throw new ApiError(404, "Choose a saved bookmaker.");
    if (entry.value.category === "gubbed") throw new ApiError(400, "This bookmaker is blocked.");
    return entry;
  }

  function bookHomepageUrl(row) {
    const keys = [
      row?.value.feed?.toLowerCase(),
      row?.id?.toLowerCase(),
      bookIdentity(row?.value.name),
    ].filter(Boolean);
    for (const k of keys) {
      if (BOOK_HOME[k]) return BOOK_HOME[k];
    }
    return row?.value.daily_offer?.url || null;
  }

  function buildProfilesPayload() {
    const cur = activeProfile();
    return {
      active_id: cur.id,
      active_name: cur.name,
      items: store.profiles.map(p => {
        const dir = directoryEntries(p.data);
        return {
          id: p.id,
          name: p.name,
          is_default: Boolean(p.is_default),
          active: p.id === cur.id,
          book_count: dir.length,
          good_count: dir.filter(b => b.value.category === "good").length,
        };
      }),
    };
  }

  function buildDailyBoard() {
    const data = activeData();
    const today = ukDateString(0);
    const items = directoryEntries(data)
      .filter(b => b.value.category !== "gubbed" && b.value.daily_offer && b.value.daily_offer.enabled)
      .map(b => {
        const completion = data.dailyDone[b.id] || null;
        return {
          book: b.id,
          book_name: b.value.name,
          offer: b.value.daily_offer,
          done_today: Boolean(completion),
          completion,
        };
      });
    const done_today = items.filter(i => i.done_today).length;
    return {
      date: today,
      total: items.length,
      done_today,
      remaining_today: items.length - done_today,
      items,
    };
  }

  function providerLimit(prov) {
    const defaults = { the_odds_api: 500, oddspapi: 250, propline: 1000 };
    return store.settings.api_limits?.[prov] ?? defaults[prov] ?? 500;
  }

  function providerPeriod(prov) {
    return prov === "propline" ? "daily" : "monthly";
  }

  function buildAvailableProviders() {
    return API_PROVIDERS
      .filter(id => Boolean(store.settings.keys[id]))
      .map(id => ({ id, name: PROVIDER_NAMES[id], active: id === store.settings.provider }));
  }

  function buildSettingsPayload() {
    const s = store.settings;
    const daily = buildDailyBoard();
    const tomorrow = ukDateString(1);
    const nextMonth = nextQuotaResetDate();
    const api_usage = [];
    for (const prov of API_PROVIDERS) {
      if (!s.keys[prov]) continue;
      const period = providerPeriod(prov);
      const spent = s.api_spent[prov] ?? 0;
      const limit = providerLimit(prov);
      api_usage.push({
        provider: prov,
        active: s.provider === prov,
        period,
        spent,
        limit,
        remaining: Math.max(0, limit - spent),
        checked_at: store.lastRefreshedAt,
        last_refreshed_at: store.lastRefreshedAt,
        resets_on: period === "daily" ? tomorrow : nextMonth,
      });
    }
    api_usage.sort((a, b) => Number(b.active) - Number(a.active));
    return {
      provider: s.provider,
      value: s.value,
      commission_rates: s.commission_rates,
      api_limits: s.api_limits,
      keys: s.keys,
      sports: s.sports,
      leagues: allLeaguesList(),
      theme: s.theme,
      api_usage,
      quota_resets_on: nextMonth,
      daily_quota_resets_on: tomorrow,
      external_api: s.external_api,
      email_scanner: s.email_scanner,
      daily_offers: { configured_count: daily.total, remaining_today: daily.remaining_today },
    };
  }

  function buildClubsPayload() {
    const data = activeData();
    const now = new Date();
    const day = (now.getUTCDay() + 6) % 7;
    const mon = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate() - day));
    const sun = new Date(Date.UTC(mon.getUTCFullYear(), mon.getUTCMonth(), mon.getUTCDate() + 6));
    const clubs = data.clubs.map(c => {
      const openTasks = data.tasks.filter(t => t.value.club_id === c.id);
      return {
        ...c,
        open_qualifying: openTasks.filter(t => t.value.mode === "qualifying").length,
        open_free: openTasks.filter(t => t.value.mode === "freebet").length,
      };
    });
    return {
      week_start: mon.toISOString().slice(0, 10),
      week_end: sun.toISOString().slice(0, 10),
      clubs,
    };
  }

  /* -------------------------------------------------------------------------
   * Empirical True EV Model (mirrors src/ev.rs)
   * ------------------------------------------------------------------------- */

  function bucketRateFromTotals(count, stakeP, netP, defaultRate, minRate, maxRate) {
    let rate = defaultRate;
    let from_history = false;
    if (count >= MIN_BUCKET_SAMPLES && stakeP > 0) {
      rate = Math.min(maxRate, Math.max(minRate, netP / stakeP));
      from_history = true;
    }
    return {
      rate,
      rate_pct: Math.round(rate * 10000) / 100,
      sample_size: count,
      total_stake_pence: stakeP,
      total_net_pence: netP,
      from_history,
    };
  }

  function computeHistoricalRates(data = activeData()) {
    const s = store.settings.value;
    const acc = () => ({ count: 0, stake: 0, net: 0 });
    const qs = acc();
    const qa = acc();
    const fsSnr = acc();
    const fsSr = acc();
    const fa = acc();

    for (const row of data.bets) {
      const bet = row.value;
      if (bet.mode === "manual" || bet.mode === "boost") continue;
      const isAcca = Boolean(bet.acca?.legs?.length);
      const stake = bet.prices?.stake ?? (bet.acca?.stake_pence != null ? bet.acca.stake_pence / 100 : null);
      const netP = bet.settlement?.net_pence ?? bet.expected_pence;
      if (!Number.isFinite(stake) || stake <= 0 || netP == null) continue;
      const stakeP = pence(stake);
      const sr = Boolean(bet.prices?.stake_returned ?? bet.acca?.stake_returned);
      const target = bet.mode === "qualifying"
        ? (isAcca ? qa : qs)
        : (isAcca ? fa : (sr ? fsSr : fsSnr));
      target.count += 1;
      target.stake += stakeP;
      target.net += netP;
    }

    const fbQual = -Math.min(50, Math.max(0, Number(s.ev_qualifying_loss_pct ?? 5.0))) / 100;
    const fbFreeSnr = Math.min(100, Math.max(10, Number(s.ev_freebet_snr_pct ?? 75.0))) / 100;
    return {
      qualifying_single: bucketRateFromTotals(qs.count, qs.stake, qs.net, fbQual, -0.5, 0.1),
      qualifying_acca: bucketRateFromTotals(qa.count, qa.stake, qa.net, -0.12, -0.6, 0.1),
      freebet_single_snr: bucketRateFromTotals(fsSnr.count, fsSnr.stake, fsSnr.net, fbFreeSnr, 0.1, 1.0),
      freebet_single_sr: bucketRateFromTotals(fsSr.count, fsSr.stake, fsSr.net, 0.95, 0.3, 1.1),
      freebet_acca: bucketRateFromTotals(fa.count, fa.stake, fa.net, 0.65, 0.1, 1.0),
      min_ev_threshold: Number(s.ev_min_threshold ?? 0.0),
      auto_prune: Boolean(s.ev_auto_prune ?? true),
    };
  }

  function bucketForLeg(rates, mode, format, stakeReturned) {
    if (mode === "qualifying") return format === "accumulator" ? rates.qualifying_acca : rates.qualifying_single;
    if (mode === "freebet") {
      if (format === "accumulator") return rates.freebet_acca;
      return stakeReturned ? rates.freebet_single_sr : rates.freebet_single_snr;
    }
    return { rate: 0 };
  }

  function evaluateOfferLegs(rates, legs) {
    if (!legs.length) return { evaluable: false, expected_qual_pence: 0, expected_free_pence: 0, true_ev: 0, profitable: true };
    let qualP = 0;
    let freeP = 0;
    let hasEvaluable = false;
    for (const leg of legs) {
      if (leg.mode === "boost" || leg.mode === "manual") continue;
      const stake = Number(leg.stake);
      if (!Number.isFinite(stake) || stake <= 0) {
        return { evaluable: false, expected_qual_pence: 0, expected_free_pence: 0, true_ev: 0, profitable: true };
      }
      hasEvaluable = true;
      const b = bucketForLeg(rates, leg.mode, leg.format || "single", Boolean(leg.stake_returned));
      const delta = pence(stake * b.rate);
      if (leg.mode === "qualifying") qualP += delta;
      else if (leg.mode === "freebet") freeP += delta;
    }
    if (!hasEvaluable) return { evaluable: false, expected_qual_pence: 0, expected_free_pence: 0, true_ev: 0, profitable: true };
    const totalP = qualP + freeP;
    const trueEv = pounds(totalP);
    return {
      evaluable: true,
      expected_qual_pence: qualP,
      expected_free_pence: freeP,
      true_ev: round2Signed(trueEv),
      profitable: trueEv >= rates.min_ev_threshold,
    };
  }

  function buildEvReport() {
    const data = activeData();
    const rates = computeHistoricalRates(data);
    const grouped = new Map();
    for (const row of data.tasks) {
      const key = row.value.offer_group || row.id;
      const list = grouped.get(key) || [];
      list.push(row);
      grouped.set(key, list);
    }
    const offers = [];
    for (const [key, rows] of grouped.entries()) {
      const ev = evaluateOfferLegs(rates, rows.map(r => ({
        mode: r.value.mode,
        format: r.value.format || "single",
        stake: r.value.stake,
        stake_returned: Boolean(r.value.plan?.free_stake_returned),
      })));
      offers.push({
        group: key,
        task_ids: rows.map(r => r.id),
        ev,
      });
    }
    return { rates, offers, evaluated_offers: offers.filter(o => o.ev.evaluable).length, removed_tasks: 0, removed_offers: 0 };
  }

  /* -------------------------------------------------------------------------
   * Deposits & Ledger Reports
   * ------------------------------------------------------------------------- */

  function buildDepositsReport() {
    const data = activeData();
    const dir = directoryEntries(data);
    const netFor = (kind, id) => data.deposits
      .filter(d => d.venue_kind === kind && d.venue_id === id)
      .reduce((s, d) => s + (d.direction === "withdrawal" ? -d.amount_pence : d.amount_pence), 0);

    const exchanges = Object.values(EXCHANGE_META).map(e => {
      const bal = data.exchangeBalances[e.id] ?? 0;
      return {
        id: e.id,
        name: e.name,
        balance: bal,
        balance_pence: pence(bal),
        net_deposited_pence: netFor("exchange", e.id),
        deposit_url: e.deposit_url,
        updated_at: store.lastRefreshedAt,
      };
    });
    const bookmakers = dir.map(b => {
      const bal = b.value.balance ?? 0;
      return {
        id: b.id,
        name: b.value.name,
        balance: b.value.balance,
        balance_pence: pence(bal),
        net_deposited_pence: netFor("bookmaker", b.id),
        deposit_url: bookHomepageUrl(b),
      };
    });
    const total_balance_pence = exchanges.reduce((s, e) => s + e.balance_pence, 0)
      + bookmakers.reduce((s, b) => s + b.balance_pence, 0);
    const net_deposited_pence = data.deposits.reduce((s, d) => s + (d.direction === "withdrawal" ? -d.amount_pence : d.amount_pence), 0);
    return {
      total_balance_pence,
      net_deposited_pence,
      exchanges,
      bookmakers,
      recent: data.deposits.slice(0, 20),
    };
  }

  function buildLedgerReport() {
    const data = activeData();
    const open = data.bets.filter(b => !b.value.settlement);
    const settled = data.bets.filter(b => Boolean(b.value.settlement));
    const realised_pence = settled.reduce((s, b) => s + (b.value.settlement?.net_pence ?? 0), 0);
    const open_expected_pence = open.reduce((s, b) => s + (b.value.expected_pence ?? 0), 0);
    const withdrawals = [];
    const withdrawn = [];
    for (const b of data.bets) {
      for (const w of b.value.withdrawals ?? []) {
        const entry = { bet_id: b.id, event: b.value.event, venue: w.venue, account: w.account, amount_pence: w.amount_pence, withdrawn_at: w.withdrawn_at };
        if (w.withdrawn_at) withdrawn.push(entry);
        else withdrawals.push(entry);
      }
    }
    const pending_withdrawal_pence = withdrawals.reduce((s, w) => s + w.amount_pence, 0);

    const hist = data.hasHistoricalSeed
      ? [
        { monthsAgo: 5, net: 8420, entries: 11 },
        { monthsAgo: 4, net: 11260, entries: 14 },
        { monthsAgo: 3, net: 9640, entries: 12 },
        { monthsAgo: 2, net: 13480, entries: 16 },
        { monthsAgo: 1, net: 12150, entries: 15 },
      ]
      : [
        { monthsAgo: 5, net: 0, entries: 0 },
        { monthsAgo: 4, net: 0, entries: 0 },
        { monthsAgo: 3, net: 0, entries: 0 },
        { monthsAgo: 2, net: 0, entries: 0 },
        { monthsAgo: 1, net: 0, entries: 0 },
      ];
    const months = [
      ...hist.map(h => ({ start: monthStartIso(h.monthsAgo), net_pence: h.net, entries: h.entries })),
      { start: monthStartIso(0), net_pence: realised_pence, entries: settled.length },
    ];

    const offerMap = new Map();
    for (const b of data.bets) {
      const g = b.value.offer_group;
      if (!g) continue;
      const entry = offerMap.get(g) || {
        title: b.value.offer_label || g,
        book: b.value.book,
        status: "complete",
        qualifying_bets: 0,
        qualifying_pence: 0,
        freebet_bets: 0,
        freebet_pence: 0,
        net_pence: 0,
        pending_todos: data.tasks.filter(t => t.value.offer_group === g).length,
        last_activity_at: b.value.logged_at,
      };
      const val = b.value.settlement?.net_pence ?? b.value.expected_pence ?? 0;
      if (b.value.mode === "qualifying") {
        entry.qualifying_bets += 1;
        entry.qualifying_pence += val;
      } else {
        entry.freebet_bets += 1;
        entry.freebet_pence += val;
      }
      entry.net_pence += val;
      if (b.value.logged_at > entry.last_activity_at) entry.last_activity_at = b.value.logged_at;
      if (!b.value.settlement || entry.pending_todos > 0) entry.status = "in_progress";
      offerMap.set(g, entry);
    }

    const nowMs = Date.now();
    const dayMs = 24 * 60 * 60 * 1000;
    const nowDate = new Date();
    const monOffset = (nowDate.getUTCDay() + 6) % 7;
    const weekStartMs = Date.UTC(nowDate.getUTCFullYear(), nowDate.getUTCMonth(), nowDate.getUTCDate() - monOffset);
    let thisWeek = 0;
    let last7 = 0;
    let last30 = 0;
    const activeDays = new Set();
    let lastLoggedAt = null;
    for (const b of data.bets) {
      const ts = Date.parse(b.value.logged_at);
      if (!Number.isFinite(ts)) continue;
      if (!lastLoggedAt || ts > Date.parse(lastLoggedAt)) lastLoggedAt = b.value.logged_at;
      if (ts >= weekStartMs) thisWeek += 1;
      if (nowMs - ts <= 7 * dayMs) last7 += 1;
      if (nowMs - ts <= 30 * dayMs) {
        last30 += 1;
        activeDays.add(b.value.logged_at.slice(0, 10));
      }
    }
    const extra30 = data.hasHistoricalSeed ? 12 : 0;
    const extraDays = data.hasHistoricalSeed ? 7 : 0;
    const total30 = last30 + extra30;

    const totalHistoricalPence = hist.reduce((s, h) => s + h.net, 0);
    const totalHistoricalCount = hist.reduce((s, h) => s + h.entries, 0);
    const manualBets = data.bets.filter(b => b.value.mode === "manual");
    return {
      realised_pence: realised_pence + totalHistoricalPence,
      realised_count: settled.length + totalHistoricalCount,
      open_expected_pence,
      overall_pence: realised_pence + totalHistoricalPence + open_expected_pence,
      pending_withdrawal_pence,
      unpriced_open: open.filter(b => b.value.expected_pence == null).length,
      compacted_count: 0,
      compacted_pence: 0,
      open,
      recent_settled: settled.slice(0, 30),
      withdrawals,
      withdrawn: withdrawn.slice(0, 20),
      months,
      offers: [...offerMap.values()],
      activity: {
        this_week: thisWeek,
        last_7_days: last7,
        last_30_days: total30,
        active_days_30d: Math.min(30, activeDays.size + extraDays),
        bets_per_week: round2Signed((total30 * 7) / 30),
        last_logged_at: lastLoggedAt,
      },
      manual: {
        realised_pence: manualBets.filter(b => b.value.settlement).reduce((s, b) => s + b.value.settlement.net_pence, 0),
        open_expected_pence: manualBets.filter(b => !b.value.settlement).reduce((s, b) => s + (b.value.expected_pence ?? 0), 0),
        recent: manualBets.slice(0, 15).map(b => ({
          event: b.value.event,
          book: b.value.book,
          logged_at: b.value.logged_at,
          realised: Boolean(b.value.settlement),
          amount_pence: b.value.settlement?.net_pence ?? b.value.expected_pence,
        })),
      },
    };
  }

  /* -------------------------------------------------------------------------
   * Odds Search, Accas & Refresh Engine
   * ------------------------------------------------------------------------- */

  function hasDirectFeed(feedKey, leagueKey, sportLeagues) {
    if (!feedKey) return false;
    return sampleFixtures.some(fx => {
      if (leagueKey && fx.league !== leagueKey) return false;
      if (sportLeagues && !sportLeagues.has(fx.league)) return false;
      return fx.outcomes.some(o => o.backs[feedKey] != null);
    });
  }

  function resolveBookFeed(bookId, leagueKey = null, sportLeagues = null) {
    const data = activeData();
    const dir = directoryEntries(data);
    const row = dir.find(b => b.id === bookId);
    if (!row) return { feed: null, feedLinked: false, mappedFrom: null, bookRow: null };

    const visited = new Set([row.id]);
    let cur = row;
    let mappedFrom = null;
    while (cur) {
      const feed = cur.value.feed || "";
      if (feed && hasDirectFeed(feed, leagueKey, sportLeagues)) {
        return { feed, feedLinked: true, mappedFrom, bookRow: row };
      }
      const nextIdVal = cur.value.related_to;
      if (!nextIdVal || visited.has(nextIdVal)) break;
      visited.add(nextIdVal);
      const nextRow = dir.find(b => b.id === nextIdVal);
      if (!nextRow) break;
      mappedFrom = nextRow.value.name;
      cur = nextRow;
    }
    return { feed: null, feedLinked: false, mappedFrom, bookRow: row };
  }

  function buildSimilarBooks(bookId, leagueKey, sportLeagues) {
    const dir = directoryEntries(activeData());
    const out = [];
    for (const b of dir) {
      if (b.id === bookId || b.value.category === "gubbed") continue;
      const feed = b.value.feed;
      if (!feed) continue;
      const fixtures = sampleFixtures.filter(fx => {
        if (leagueKey && fx.league !== leagueKey) return false;
        if (sportLeagues && !sportLeagues.has(fx.league)) return false;
        return fx.outcomes.some(o => o.backs[feed] != null);
      }).length;
      if (fixtures > 0) out.push({ id: b.id, name: b.value.name, fixtures });
    }
    out.sort((a, b) => b.fixtures - a.fixtures || a.name.localeCompare(b.name));
    return out;
  }

  function resolveExchangeLink(provider) {
    const s = store.settings.value;
    if (provider === "oddspapi" && s.exchange === "smarkets") {
      if (s.matched_exchange && EXCHANGE_META[s.matched_exchange]) {
        return { exchangeLinked: true, mappedExchange: EXCHANGE_META[s.matched_exchange].name, similarExchanges: [] };
      }
      return {
        exchangeLinked: false,
        mappedExchange: null,
        similarExchanges: [{ id: "betfair_ex_uk", name: "Betfair Exchange", fixtures: sampleFixtures.length }],
      };
    }
    return { exchangeLinked: true, mappedExchange: null, similarExchanges: [] };
  }

  function resolveTaskForScope(scope) {
    if (!scope?.task_id) return null;
    const found = activeData().tasks.find(t => t.id === scope.task_id);
    if (!found) throw new ApiError(404, "To-do not found.");
    return found;
  }

  function isTaskDeadlinePassed(task) {
    if (!task) return false;
    const today = ukDateString(0);
    const dates = [task.value.plan?.due, task.value.offer?.expiry].filter(Boolean);
    return dates.some(d => d < today);
  }

  function matchLinksFor(bookRow, exchangeId) {
    const backUrl = bookHomepageUrl(bookRow);
    const layUrl = EXCHANGE_META[exchangeId]?.deposit_url || null;
    return {
      back: backUrl ? { url: backUrl, kind: "homepage" } : null,
      lay: layUrl ? { url: layUrl, kind: "homepage" } : null,
    };
  }

  function fixtureWithinDays(fx, days) {
    const ts = Date.parse(fx.starts_at);
    if (!Number.isFinite(ts)) return true;
    const horizon = Date.now() + Math.max(1, days) * 24 * 60 * 60 * 1000;
    return ts >= Date.now() - 60 * 60 * 1000 && ts <= horizon;
  }

  function scoreMatches(scope) {
    const s = store.settings;
    const provider = s.provider;
    const task = resolveTaskForScope(scope);
    const bookId = task?.value.book || scope.book || "coral";
    const leagueKey = task?.value.plan?.league || scope.league || null;
    const sportId = scope.sport || null;
    const sportLeagues = !leagueKey && sportId
      ? new Set((s.sports.find(sp => sp.id === sportId)?.leagues ?? []).map(l => l.key))
      : null;

    if (isTaskDeadlinePassed(task)) {
      return {
        provider,
        sport: sportId,
        next_3_days: !leagueKey,
        deadline_passed: true,
        feed_linked: true,
        exchange_linked: true,
        similar_books: [],
        similar_exchanges: [],
        available_providers: buildAvailableProviders(),
        last_refreshed_at: store.lastRefreshedAt,
        matches: [],
      };
    }

    if (provider === "manual") {
      return {
        provider,
        sport: sportId,
        next_3_days: !leagueKey,
        deadline_passed: false,
        feed_linked: true,
        exchange_linked: true,
        similar_books: [],
        similar_exchanges: [],
        available_providers: buildAvailableProviders(),
        last_refreshed_at: store.lastRefreshedAt,
        matches: [],
      };
    }

    const { exchangeLinked, mappedExchange, similarExchanges } = resolveExchangeLink(provider);
    if (!exchangeLinked) {
      return {
        provider,
        sport: sportId,
        next_3_days: !leagueKey,
        deadline_passed: false,
        feed_linked: true,
        exchange_linked: false,
        mapped_from: null,
        mapped_exchange: null,
        similar_books: [],
        similar_exchanges: similarExchanges,
        available_providers: buildAvailableProviders(),
        last_refreshed_at: store.lastRefreshedAt,
        matches: [],
      };
    }

    const { feed, feedLinked, mappedFrom, bookRow } = resolveBookFeed(bookId, leagueKey, sportLeagues);
    if (!feedLinked) {
      return {
        provider,
        sport: sportId,
        next_3_days: !leagueKey,
        deadline_passed: false,
        feed_linked: false,
        exchange_linked: true,
        mapped_from: mappedFrom,
        mapped_exchange: mappedExchange,
        similar_books: buildSimilarBooks(bookId, leagueKey, sportLeagues),
        similar_exchanges: [],
        available_providers: buildAvailableProviders(),
        last_refreshed_at: store.lastRefreshedAt,
        matches: [],
      };
    }

    const rawMode = task?.value.mode || scope.mode || "qualifying";
    const mode = rawMode === "freebet" ? "freebet" : rawMode === "boost" ? "boost" : "qualifying";
    const stake = validStake(Number(task?.value.stake ?? scope.stake))
      ? Number(task?.value.stake ?? scope.stake)
      : (s.value.stake || 10);
    const stakeReturned = task ? Boolean(task.value.plan?.free_stake_returned) : Boolean(scope.stake_returned);
    const boostPct = mode === "boost" ? Number(task?.value.plan?.boost_pct ?? scope.boost_pct ?? 25) : 0;
    if (mode === "boost" && !validBoostPct(boostPct)) {
      throw new ApiError(400, "Enter a profit boost percentage above 0% and up to 1,000%.");
    }
    const commission = s.value.commission ?? 2;
    const moneyBack = scope.money_back || null;
    const tf = task?.value.plan?.filters || scope.filters || {};
    const openStandalone = !task && (mode === "boost" || Boolean(moneyBack));
    const minBack = tf.min_back ?? (openStandalone ? null : mode === "freebet" ? s.value.freebet_min_odds : s.value.qualifying_min_odds);
    const maxBack = tf.max_back ?? (openStandalone ? null : mode === "freebet" ? s.value.freebet_max_odds : s.value.qualifying_max_odds);
    const maxLiab = tf.max_liability ?? null;
    const minLiq = tf.min_liquidity ?? null;
    const matchDays = s.value.match_days || 7;

    const matches = [];
    for (const fx of sampleFixtures) {
      if (leagueKey && fx.league !== leagueKey) continue;
      if (sportLeagues && !sportLeagues.has(fx.league)) continue;
      if (!leagueKey && !fixtureWithinDays(fx, matchDays)) continue;
      for (const out of fx.outcomes) {
        const back = out.backs[feed];
        if (!back) continue;
        if (minBack != null && back < minBack) continue;
        if (maxBack != null && back > maxBack) continue;
        if (minLiq != null && out.avail < minLiq) continue;
        const lay = out.lay;
        const prices = { back, lay, stake, commission, mode, stake_returned: stakeReturned, boost_pct: boostPct };
        const boosted_back = mode === "boost" ? Math.round(boostedOdds(back, boostPct) * 10000) / 10000 : null;
        let result = calculateCore(prices);
        let mbResult = null;
        if (moneyBack) {
          mbResult = calculateMoneyBack({
            back, lay, stake, commission,
            refund_amount: moneyBack.refund_amount,
            retention_pct: moneyBack.retention_pct,
            trigger_probability_pct: moneyBack.trigger_probability_pct,
            underlay: false,
          });
          result = {
            lay_stake: mbResult.lay_stake,
            liability: mbResult.liability,
            cash: mbResult.cash,
            win: mbResult.win,
            lose: mbResult.lose_with_refund,
            expected_pence: mbResult.expected_pence,
          };
        }
        if (maxLiab != null && result.liability > maxLiab) continue;
        const status = out.avail >= result.lay_stake ? "ready" : "check_liquidity";
        matches.push({
          fixture: { id: fx.id, league: fx.league, starts_at: fx.starts_at },
          event: fx.event,
          selection: out.selection,
          status,
          prices,
          result,
          boosted_back,
          money_back: mbResult,
          odds_diff: round2Signed(Math.abs(lay - back)),
          available: out.avail,
          links: matchLinksFor(bookRow, s.value.exchange),
        });
      }
    }

    matches.sort((a, b) => (b.result.expected_pence - a.result.expected_pence) || (a.odds_diff - b.odds_diff));
    return {
      provider,
      sport: sportId,
      next_3_days: !leagueKey,
      deadline_passed: false,
      feed_linked: true,
      exchange_linked: true,
      mapped_from: mappedFrom,
      mapped_exchange: mappedExchange,
      similar_books: [],
      similar_exchanges: [],
      available_providers: buildAvailableProviders(),
      last_refreshed_at: store.lastRefreshedAt,
      matches: matches.slice(0, s.value.max_matches || 40),
    };
  }

  function searchAccas(req) {
    const s = store.settings;
    const provider = s.provider;
    const task = resolveTaskForScope(req);
    const bookId = task?.value.book || req.book || "coral";
    const leagueKey = task?.value.plan?.league || req.league || null;
    const sportId = req.sport || null;
    const sportLeagues = !leagueKey && sportId
      ? new Set((s.sports.find(sp => sp.id === sportId)?.leagues ?? []).map(l => l.key))
      : null;

    if (isTaskDeadlinePassed(task)) {
      return {
        provider, deadline_passed: true, feed_linked: true, exchange_linked: true,
        similar_books: [], similar_exchanges: [], available_providers: buildAvailableProviders(),
        fixtures: 0, limited: false, saved_snapshots: 1, fresh_snapshots: 1, expired_fixtures: 0, filtered_fixtures: 0,
        last_refreshed_at: store.lastRefreshedAt, accas: [],
      };
    }

    if (provider === "manual") {
      return {
        provider, deadline_passed: false, feed_linked: true, exchange_linked: true,
        similar_books: [], similar_exchanges: [], available_providers: buildAvailableProviders(),
        fixtures: 0, limited: false, saved_snapshots: 0, fresh_snapshots: 0, expired_fixtures: 0, filtered_fixtures: 0,
        last_refreshed_at: store.lastRefreshedAt, accas: [],
      };
    }

    const { exchangeLinked, mappedExchange, similarExchanges } = resolveExchangeLink(provider);
    if (!exchangeLinked) {
      return {
        provider, deadline_passed: false, feed_linked: true, exchange_linked: false,
        mapped_from: null, mapped_exchange: null,
        similar_books: [], similar_exchanges: similarExchanges, available_providers: buildAvailableProviders(),
        fixtures: 0, limited: false, saved_snapshots: 0, fresh_snapshots: 0, expired_fixtures: 0, filtered_fixtures: 0,
        last_refreshed_at: store.lastRefreshedAt, accas: [],
      };
    }

    const { feed, feedLinked, mappedFrom } = resolveBookFeed(bookId, leagueKey, sportLeagues);
    if (!feedLinked) {
      return {
        provider, deadline_passed: false, feed_linked: false, exchange_linked: true,
        mapped_from: mappedFrom, mapped_exchange: mappedExchange,
        similar_books: buildSimilarBooks(bookId, leagueKey, sportLeagues), similar_exchanges: [],
        available_providers: buildAvailableProviders(),
        fixtures: 0, limited: false, saved_snapshots: 0, fresh_snapshots: 0, expired_fixtures: 0, filtered_fixtures: 0,
        last_refreshed_at: store.lastRefreshedAt, accas: [],
      };
    }

    const legsNeeded = Math.min(6, Math.max(2, Number(task?.value.acca?.legs ?? req.legs) || 3));
    const minLeg = Number(req.min_leg ?? task?.value.acca?.min_leg ?? 1.0);
    const maxLegGap = req.max_leg_gap != null ? Number(req.max_leg_gap) : Infinity;
    const minCombined = Number(req.min_combined ?? task?.value.acca?.min_combined ?? 1.0);
    const maxGap = req.max_gap != null ? Number(req.max_gap) : Infinity;
    if ((Number.isFinite(maxGap) && maxGap < 0) || (Number.isFinite(maxLegGap) && maxLegGap < 0)) {
      throw new ApiError(400, "Max gap cannot be negative.");
    }
    const verifiedOnly = Boolean(req.verified_only || task?.value.acca?.verified_only);
    const stake = validStake(Number(task?.value.stake ?? req.stake)) ? Number(task?.value.stake ?? req.stake) : (s.value.stake || 10);
    const mode = task?.value.mode || req.mode || "qualifying";
    const isBoost = mode === "boost";
    const boostPct = isBoost ? Number(task?.value.plan?.boost_pct ?? req.boost_pct ?? 25) : 0;
    if (isBoost && !validBoostPct(boostPct)) {
      throw new ApiError(400, "Enter a profit boost percentage above 0% and up to 1,000%.");
    }
    const rate = (s.value.commission ?? 2) / 100;
    const matchDays = s.value.match_days || 7;

    let filteredFixtures = 0;
    const perFixture = [];
    for (const fx of sampleFixtures) {
      if (leagueKey && fx.league !== leagueKey) continue;
      if (sportLeagues && !sportLeagues.has(fx.league)) continue;
      if (!leagueKey && !fixtureWithinDays(fx, matchDays)) continue;
      let hadAny = false;
      let best = null;
      for (const out of fx.outcomes) {
        const back = out.backs[feed];
        if (!back) continue;
        hadAny = true;
        if (verifiedOnly && out.avail == null) continue;
        if (back < minLeg) continue;
        const gap = Math.abs(out.lay - back);
        if (gap > maxLegGap + 1e-9) continue;
        const eff = (back * (1 - rate)) / (out.lay - rate);
        const better = isBoost
          ? (!best || eff > best.eff || (eff === best.eff && back > best.back))
          : (!best || gap < best.gap);
        if (better) {
          best = { fixture: { id: fx.id, league: fx.league, starts_at: fx.starts_at }, event: fx.event, selection: out.selection, back, lay: out.lay, available: out.avail, gap, eff };
        }
      }
      if (best) perFixture.push(best);
      else if (hadAny) filteredFixtures += 1;
    }

    const accas = [];
    function isSequential(legs) {
      const sorted = [...legs].sort((a, b) => Date.parse(a.fixture.starts_at) - Date.parse(b.fixture.starts_at));
      return sorted.every((l, i) => i === 0 || (Date.parse(l.fixture.starts_at) - Date.parse(sorted[i - 1].fixture.starts_at)) >= 120 * 60 * 1000);
    }

    function combine(start, chosen) {
      if (chosen.length === legsNeeded) {
        const back = chosen.reduce((p, l) => p * l.back, 1);
        const lay_product = chosen.reduce((p, l) => p * l.lay, 1);
        const gap = Math.abs(lay_product - back);
        if (back + 1e-9 < minCombined || gap > maxGap + 1e-9) return;
        const ordered = [...chosen].sort((a, b) => Date.parse(a.fixture.starts_at) - Date.parse(b.fixture.starts_at));
        const seqOk = isSequential(ordered);
        if (req.money_back?.sequential_only && !seqOk) return;
        let money_back = null;
        let boost = null;
        if (req.money_back && !isBoost) {
          const calc = calculateAcca({
            stake,
            commission: s.value.commission ?? 2,
            refund_amount: req.money_back.refund_amount,
            retention_pct: req.money_back.retention_pct,
            legs: ordered.map(l => ({ label: l.selection, back: l.back, lay: l.lay })),
          });
          money_back = {
            lock_in_profit_pence: calc.lock_in_profit_pence,
            no_lay_ev_pence: calc.no_lay_ev_pence,
            p_one_loss_pct: calc.p_one_loss_pct,
            sequential_ok: seqOk,
            legs_plan: calc.legs,
          };
        } else if (isBoost && validBoostPct(boostPct)) {
          const effBack = boostedOdds(back, boostPct);
          const seqFactor = ordered.reduce((p, l) => p * ((1 - rate) / (l.lay - rate)), 1);
          const sequential_profit_pence = pence(stake * effBack * seqFactor - stake);
          const combined_profit_pence = calculateCore({
            back, lay: lay_product, stake, commission: s.value.commission ?? 2,
            mode: "boost", stake_returned: false, boost_pct: boostPct,
          }).expected_pence;
          let target = stake * effBack;
          const lays = new Array(ordered.length).fill(0);
          for (let i = ordered.length - 1; i >= 0; i -= 1) {
            const raw = Math.max(0, target / (ordered[i].lay - rate));
            lays[i] = round2(raw);
            target = raw * (1 - rate);
          }
          boost = {
            boost_pct: boostPct,
            boosted_back: Math.round(effBack * 10000) / 10000,
            sequential_profit_pence,
            combined_profit_pence,
            sequential_ok: seqOk,
            legs_plan: ordered.map((l, i) => ({
              label: l.selection,
              back: l.back,
              lay: l.lay,
              lay_if_0_losses: lays[i],
              liability_if_0_losses: round2(lays[i] * (l.lay - 1)),
              lay_if_1_loss: 0,
              liability_if_1_loss: 0,
            })),
          };
        }
        accas.push({
          back: Math.round(back * 10000) / 10000,
          lay_product: Math.round(lay_product * 10000) / 10000,
          gap: Math.round(gap * 10000) / 10000,
          mapped_from: mappedFrom,
          legs: ordered,
          money_back,
          boost,
        });
        return;
      }
      for (let i = start; i < perFixture.length && accas.length < 60; i += 1) {
        combine(i + 1, [...chosen, perFixture[i]]);
      }
    }
    combine(0, []);
    accas.sort((a, b) => {
      if (req.money_back && !isBoost) return b.money_back.lock_in_profit_pence - a.money_back.lock_in_profit_pence;
      if (isBoost && a.boost && b.boost) return b.boost.sequential_profit_pence - a.boost.sequential_profit_pence;
      return a.gap - b.gap;
    });

    return {
      provider,
      deadline_passed: false,
      feed_linked: true,
      exchange_linked: true,
      mapped_from: mappedFrom,
      mapped_exchange: mappedExchange,
      similar_books: [],
      similar_exchanges: [],
      available_providers: buildAvailableProviders(),
      fixtures: perFixture.length,
      limited: false,
      saved_snapshots: 1,
      fresh_snapshots: 1,
      expired_fixtures: 0,
      filtered_fixtures: filteredFixtures,
      last_refreshed_at: store.lastRefreshedAt,
      accas: accas.slice(0, 12),
    };
  }

  /* -------------------------------------------------------------------------
   * RFC-4180 CSV & Export/Import Helpers (mirrors src/transfer.rs)
   * ------------------------------------------------------------------------- */

  function csvCell(raw) {
    const text = String(raw ?? "");
    const safe = /^[=+\-@\t\r]/.test(text) ? "'" + text : text;
    if (/[",\r\n]/.test(safe)) return '"' + safe.replace(/"/g, '""') + '"';
    return safe;
  }

  function buildBetsCsv(data = activeData()) {
    const bookNames = new Map(data.books.map(b => [b.id, b.value.name]));
    const lines = [
      "id,date,bookmaker,event,selection,bet_type,stake,back_odds,lay_odds,exchange,commission_pct,stake_returned,profit,status,offer_group,offer_label",
    ];
    for (const row of data.bets) {
      const b = row.value;
      const stake = b.prices?.stake ?? (b.acca?.stake_pence != null ? b.acca.stake_pence / 100 : null);
      const profitP = b.settlement?.net_pence ?? b.expected_pence;
      const status = b.settlement ? "settled" : "open";
      lines.push([
        csvCell(row.id),
        b.logged_at,
        csvCell(bookNames.get(b.book) || b.book),
        csvCell(b.event),
        csvCell(b.selection),
        b.mode || "qualifying",
        stake != null ? Number(stake).toFixed(2) : "",
        b.prices?.back != null ? String(b.prices.back) : "",
        b.prices?.lay != null ? String(b.prices.lay) : "",
        csvCell(b.exchange || ""),
        b.prices?.commission != null ? String(b.prices.commission) : "",
        b.prices?.stake_returned || b.acca?.stake_returned ? "true" : "false",
        profitP != null ? (profitP / 100).toFixed(2) : "",
        status,
        csvCell(b.offer_group || ""),
        csvCell(b.offer_label || ""),
      ].join(","));
    }
    return lines.join("\r\n") + "\r\n";
  }

  function parseCsv(text) {
    const input = String(text ?? "").replace(/^\uFEFF/, "");
    const rows = [];
    let row = [];
    let field = "";
    let inQuotes = false;
    for (let i = 0; i < input.length; i += 1) {
      const ch = input[i];
      if (inQuotes) {
        if (ch === '"') {
          if (input[i + 1] === '"') { field += '"'; i += 1; }
          else inQuotes = false;
        } else {
          field += ch;
        }
      } else if (ch === '"' && !field) {
        inQuotes = true;
      } else if (ch === ",") {
        row.push(field); field = "";
      } else if (ch === "\r" || ch === "\n") {
        if (ch === "\r" && input[i + 1] === "\n") i += 1;
        row.push(field); field = "";
        if (row.some(c => c.trim() !== "")) rows.push(row);
        row = [];
      } else {
        field += ch;
      }
    }
    if (inQuotes) throw new ApiError(400, "CSV file has an unclosed quoted field.");
    if (field || row.length) {
      row.push(field);
      if (row.some(c => c.trim() !== "")) rows.push(row);
    }
    return rows;
  }

  function buildExportBundle(data = activeData()) {
    return {
      format: "dockodds.export.v1",
      exported_at: new Date().toISOString(),
      app_version: "demo",
      data: {
        books: data.books,
        deposits: data.deposits,
        tasks: data.tasks,
        clubs: data.clubs,
        bets: data.bets,
        exchange_balances: data.exchangeBalances,
        settings: {
          default: store.settings.value,
          maintenance: store.maintenance.config,
          theme: store.settings.theme,
          sports: store.settings.sports,
        },
      },
    };
  }

  /* -------------------------------------------------------------------------
   * Task batch title helper (mirrors src/tasks/mod.rs::batch_title)
   * ------------------------------------------------------------------------- */

  function batchTitle(base, mode, index, groupCount, total) {
    const clean = String(base ?? "").trim() || (mode === "freebet" ? "Free bet" : mode === "boost" ? "Boosted bet" : "Qualifying bet");
    if (total === 1) return clean;
    const label = mode === "freebet" ? "Free bet" : mode === "boost" ? "Boosted bet" : "Qualifying";
    if (groupCount === 1) return clean + " — " + label;
    return clean + " — " + label + " " + index + "/" + groupCount;
  }

  /* -------------------------------------------------------------------------
   * Virtual `/api/*` Router
   * ------------------------------------------------------------------------- */

  function handleApi(urlStr, method = "GET", body = null, rawBody = null) {
    const url = new URL(urlStr, "https://dockodds.demo");
    const path = url.pathname;
    const data = activeData();

    // Session & auth (open local workspace mode)
    if (path === "/api/session" && method === "GET") {
      return { local: true, open: true, gateway: false };
    }
    if (path === "/api/setup/status" && method === "GET") {
      return { setup_required: false, username_required: false, credentials_required: false };
    }
    if (path === "/api/login" || path === "/api/logout" || path === "/api/setup") {
      return null;
    }

    // Bookmakers
    if (path === "/api/books" && method === "GET") return visibleBooks(data);
    if (path === "/api/books/directory" && method === "GET") return directoryEntries(data);
    if (path === "/api/books/availability" && method === "GET") {
      const league = url.searchParams.get("league") || "";
      const books = directoryEntries(data).map(b => {
        const { feed } = resolveBookFeed(b.id, league || null, null);
        const count = feed
          ? sampleFixtures.filter(fx => (!league || fx.league === league) && fx.outcomes.some(o => o.backs[feed] != null)).length
          : 0;
        return { book: b.id, feed: feed || b.value.feed || "", fixtures: count };
      });
      return { provider: store.settings.provider, books };
    }
    if (path === "/api/books" && method === "POST") {
      const name = String(body?.name ?? "").trim();
      const feed = String(body?.feed ?? "").trim().toLowerCase();
      const id = bookIdentity(name);
      if (!name || name.length > 100 || !id || !validFeedKey(feed)) {
        throw new ApiError(400, "Enter a bookmaker name and an optional provider feed key.");
      }
      if (data.books.some(b => b.id === id || bookIdentity(b.value.name) === id)) {
        throw new ApiError(409, "This bookmaker is already saved.");
      }
      const relatedTo = body?.related_to ? String(body.related_to).trim() : null;
      if (relatedTo) {
        assertBookActive(data, relatedTo);
        checkLinkCycle(data.books, id, relatedTo);
      }
      const cat = body?.category || "prospective";
      const row = {
        id,
        value: {
          name,
          feed,
          category: cat,
          saved_category: cat,
          related_to: relatedTo,
          balance: null,
          free_bet_balance: null,
          balance_updated_at: null,
          daily_offer: null,
          welcome_offer: null,
        },
      };
      data.books.push(row);
      pruneBlockedWork(data);
      saveStore(store);
      return row;
    }
    const bookMatch = path.match(/^\/api\/books\/([^/]+)(?:\/(.+))?$/);
    if (bookMatch) {
      const bookId = decodeURIComponent(bookMatch[1]);
      const sub = bookMatch[2] || "";
      const row = data.books.find(b => b.id === bookId);
      if (!row) throw new ApiError(404, "Choose a saved bookmaker.");

      if (!sub && method === "PUT") {
        const name = String(body?.name ?? row.value.name).trim();
        const feed = body?.feed !== undefined ? String(body.feed).trim().toLowerCase() : row.value.feed;
        if (!name || name.length > 100 || !validFeedKey(feed)) {
          throw new ApiError(400, "Enter a bookmaker name and an optional provider feed key.");
        }
        const norm = bookIdentity(name);
        if (data.books.some(b => b.id !== bookId && bookIdentity(b.value.name) === norm)) {
          throw new ApiError(409, "This bookmaker is already saved.");
        }
        if (body?.related_to !== undefined) {
          const nextLink = body.related_to ? String(body.related_to).trim() : null;
          if (nextLink) {
            assertBookActive(data, nextLink);
            checkLinkCycle(data.books, bookId, nextLink);
          }
          row.value.related_to = nextLink;
        }
        row.value.name = name;
        row.value.feed = feed;
        if (body?.category) {
          row.value.saved_category = body.category;
          row.value.category = body.category;
        }
        pruneBlockedWork(data);
        saveStore(store);
        return null;
      }
      if (sub === "link" && method === "PUT") {
        const nextLink = body?.related_to ? String(body.related_to).trim() : null;
        if (nextLink) {
          assertBookActive(data, nextLink);
          checkLinkCycle(data.books, bookId, nextLink);
        }
        row.value.related_to = nextLink;
        saveStore(store);
        return null;
      }
      if (sub === "balance" && method === "PUT") {
        const bal = Number(body?.balance);
        if (!Number.isFinite(bal) || bal < 0 || bal > 10000000) {
          throw new ApiError(400, "Enter a balance between £0 and £10,000,000.");
        }
        const fb = body?.free_bet_balance != null ? Number(body.free_bet_balance) : null;
        if (fb != null && (!Number.isFinite(fb) || fb < 0 || fb > 10000000)) {
          throw new ApiError(400, "Enter a free bet balance between £0 and £10,000,000.");
        }
        const updatedAt = new Date().toISOString();
        row.value.balance = round2(bal);
        row.value.free_bet_balance = fb != null ? round2(fb) : null;
        row.value.balance_updated_at = updatedAt;
        saveStore(store);
        return {
          book: bookId,
          balance: row.value.balance,
          balance_pence: pence(row.value.balance),
          free_bet_balance: row.value.free_bet_balance,
          note: String(body?.note ?? "").trim(),
          updated_at: updatedAt,
        };
      }
      if (sub === "welcome-offer" && method === "PUT") {
        row.value.welcome_offer = body;
        saveStore(store);
        return row.value.welcome_offer;
      }
      if (sub === "welcome-offer" && method === "DELETE") {
        row.value.welcome_offer = null;
        saveStore(store);
        return null;
      }
      if (sub === "welcome-offer/start" && method === "POST") {
        assertBookActive(data, bookId);
        const w = row.value.welcome_offer;
        if (!w) throw new ApiError(404, "No welcome offer is saved for this bookmaker.");
        if (row.value.saved_category === "prospective") {
          row.value.saved_category = "good";
          row.value.category = "good";
        }
        const grp = "welcome-" + bookId + "-" + nextId("g");
        const created = handleApi("/api/tasks/batch", "POST", {
          book: bookId,
          title: row.value.name + " — " + w.title,
          note: w.terms || "",
          qualifying_count: w.qualifying_count || 0,
          qualifying_stake: w.qualifying_stake,
          free_count: w.free_count || 0,
          free_stake: w.free_stake,
          offer_group: grp,
          plan: {
            free_stake_returned: Boolean(w.stake_returned),
            filters: { min_back: w.qualifying_min_odds ?? null },
          },
        });
        w.completed = true;
        saveStore(store);
        return { book: bookId, offer_group: grp, added: created.length };
      }
      if (sub === "daily-offer" && method === "PUT") {
        row.value.daily_offer = {
          enabled: Boolean(body?.enabled),
          title: String(body?.title ?? "").trim() || "Daily offer",
          kind: body?.kind || "spinner",
          url: String(body?.url ?? "").trim() || null,
          notes: String(body?.notes ?? "").trim() || "",
        };
        saveStore(store);
        return row.value.daily_offer;
      }
      if (sub === "daily-offer" && method === "DELETE") {
        row.value.daily_offer = null;
        delete data.dailyDone[bookId];
        saveStore(store);
        return null;
      }
    }

    // Tasks / To-dos & True EV
    if (path === "/api/tasks" && method === "GET") return data.tasks;
    if (path === "/api/tasks/ev" && method === "GET") return buildEvReport();
    if (path === "/api/tasks/validate-ev" && method === "POST") {
      const report = buildEvReport();
      let removed_tasks = 0;
      let removed_offers = 0;
      for (const offer of report.offers) {
        if (offer.ev.evaluable && !offer.ev.profitable) {
          removed_offers += 1;
          for (const id of offer.task_ids) {
            const idx = data.tasks.findIndex(t => t.id === id);
            if (idx !== -1) { data.tasks.splice(idx, 1); removed_tasks += 1; }
          }
        }
      }
      saveStore(store);
      return { ...buildEvReport(), removed_tasks, removed_offers };
    }
    if (path === "/api/tasks" && method === "POST") {
      assertBookActive(data, body?.book);
      const mode = body?.mode || "qualifying";
      const isAcca = body?.format === "accumulator" || Boolean(body?.acca);
      const row = {
        id: nextId("task"),
        value: {
          book: body.book,
          title: String(body.title ?? "").trim() || "To-do",
          mode,
          format: isAcca ? "accumulator" : "single",
          stake: body.stake ?? null,
          note: String(body.note ?? "").trim(),
          offer_group: body.offer_group || null,
          offer_label: body.offer_label || null,
          acca: body.acca || null,
          plan: {
            league: body.plan?.league || null,
            due: body.plan?.due || null,
            free_stake_returned: Boolean(body.plan?.free_stake_returned),
            boost_pct: mode === "boost" ? (body.plan?.boost_pct ?? body.boost_pct ?? 25) : null,
            filters: body.plan?.filters || {},
          },
          offer: body.offer || {},
        },
      };
      data.tasks.unshift(row);
      saveStore(store);
      return row;
    }
    if (path === "/api/tasks/batch" && method === "POST") {
      assertBookActive(data, body?.book);
      const qCount = Math.min(10, Math.max(0, Number(body?.qualifying_count || 0)));
      const fCount = Math.min(10, Math.max(0, Number(body?.free_count || 0)));
      const bCount = Math.min(10, Math.max(0, Number(body?.boost_count || 0)));
      const total = qCount + fCount + bCount;
      if (total === 0) {
        throw new ApiError(400, "Choose at least 1 qualifying, free, or boosted bet.");
      }
      const boostPctVal = bCount > 0 ? Number(body?.boost_pct ?? body?.plan?.boost_pct ?? 25) : null;
      if (bCount > 0 && !validBoostPct(boostPctVal)) {
        throw new ApiError(400, "Enter a profit boost percentage above 0% and up to 1,000%.");
      }
      const created = [];
      const group = body?.offer_group || (total > 1 ? nextId("grp") : null);
      const baseTitle = String(body?.title ?? "").trim();
      const note = String(body?.note ?? body?.offer?.note ?? "").trim();
      const freeSr = Boolean(body?.plan?.free_stake_returned ?? body?.stake_returned);
      const basePlan = {
        league: body?.plan?.league || null,
        due: body?.plan?.due || null,
        filters: body?.plan?.filters || {},
      };

      for (let i = 1; i <= qCount; i += 1) {
        const isAcca = Boolean(body.qualifying_acca) || body.qualifying_format === "accumulator";
        const row = {
          id: nextId("task"),
          value: {
            book: body.book,
            title: batchTitle(baseTitle, "qualifying", i, qCount, total),
            mode: "qualifying",
            format: isAcca ? "accumulator" : "single",
            stake: body.qualifying_stake ?? null,
            note,
            offer_group: group,
            offer_label: baseTitle || null,
            acca: body.qualifying_acca || null,
            plan: { ...basePlan, free_stake_returned: false, boost_pct: null },
            offer: body.offer || {},
          },
        };
        created.push(row);
      }
      for (let i = 1; i <= fCount; i += 1) {
        const isAcca = Boolean(body.free_acca) || body.free_format === "accumulator";
        const row = {
          id: nextId("task"),
          value: {
            book: body.book,
            title: batchTitle(baseTitle, "freebet", i, fCount, total),
            mode: "freebet",
            format: isAcca ? "accumulator" : "single",
            stake: body.free_stake ?? null,
            note,
            offer_group: group,
            offer_label: baseTitle || null,
            acca: body.free_acca || null,
            plan: { ...basePlan, free_stake_returned: freeSr, boost_pct: null },
            offer: body.offer || {},
          },
        };
        created.push(row);
      }
      for (let i = 1; i <= bCount; i += 1) {
        const isAcca = Boolean(body.boost_acca) || body.boost_format === "accumulator";
        const row = {
          id: nextId("task"),
          value: {
            book: body.book,
            title: batchTitle(baseTitle, "boost", i, bCount, total),
            mode: "boost",
            format: isAcca ? "accumulator" : "single",
            stake: body.boost_stake ?? null,
            note,
            offer_group: group,
            offer_label: baseTitle || null,
            acca: body.boost_acca || null,
            plan: { ...basePlan, free_stake_returned: false, boost_pct: boostPctVal },
            offer: body.offer || {},
          },
        };
        created.push(row);
      }
      data.tasks.unshift(...created);
      saveStore(store);
      return created;
    }
    const taskMatch = path.match(/^\/api\/tasks\/([^/]+)(?:\/(.+))?$/);
    if (taskMatch) {
      const taskId = decodeURIComponent(taskMatch[1]);
      const sub = taskMatch[2] || "";
      const idx = data.tasks.findIndex(t => t.id === taskId);
      if (idx === -1) throw new ApiError(404, "To-do not found.");
      if (sub === "stake" && method === "PUT") {
        if (body?.stake == null || body.stake === "") {
          data.tasks[idx].value.stake = null;
        } else {
          const val = Number(body.stake);
          if (!validStake(val)) throw new ApiError(400, "Enter a positive stake between £0.01 and £10,000, or leave blank.");
          data.tasks[idx].value.stake = val;
        }
        saveStore(store);
        return data.tasks[idx];
      }
      if (sub === "offer" && method === "PUT") {
        data.tasks[idx].value.offer_group = body?.offer_group || null;
        data.tasks[idx].value.offer_label = body?.offer_label || null;
        saveStore(store);
        return data.tasks[idx];
      }
      if (!sub && method === "DELETE") {
        data.tasks.splice(idx, 1);
        saveStore(store);
        return null;
      }
    }

    // Clubs
    if (path === "/api/clubs" && method === "GET") return buildClubsPayload();
    if (path === "/api/clubs" && method === "POST") {
      assertBookActive(data, body?.book);
      if ((Number(body?.qualifying) || 0) + (Number(body?.free) || 0) === 0) {
        throw new ApiError(400, "Choose at least 1 qualifying bet or free bet.");
      }
      const club = {
        id: nextId("club"),
        queued_this_week: false,
        done_qualifying: 0,
        done_free: 0,
        open_qualifying: 0,
        open_free: 0,
        value: body,
      };
      data.clubs.unshift(club);
      saveStore(store);
      return club;
    }
    const clubMatch = path.match(/^\/api\/clubs\/([^/]+)(?:\/(.+))?$/);
    if (clubMatch) {
      const clubId = decodeURIComponent(clubMatch[1]);
      const sub = clubMatch[2] || "";
      const idx = data.clubs.findIndex(c => c.id === clubId);
      if (idx === -1) throw new ApiError(404, "Bet club not found.");
      if (sub === "run" && method === "POST") {
        const club = data.clubs[idx];
        if (club.queued_this_week) return { already_queued: true, added: 0 };
        let added = 0;
        const grp = "club-" + club.id;
        const total = (club.value.qualifying || 0) + (club.value.free || 0);
        for (let i = 1; i <= (club.value.qualifying || 0); i += 1) {
          data.tasks.unshift({
            id: nextId("task"),
            value: {
              book: club.value.book,
              title: batchTitle(club.value.title, "qualifying", i, club.value.qualifying, total),
              mode: "qualifying",
              format: "single",
              stake: club.value.qualifying_stake ?? 10,
              note: club.value.note || "",
              club_id: club.id,
              offer_group: grp,
              offer_label: club.value.title,
              acca: null,
              plan: { league: club.value.plan?.league || null, due: ukDateString(3), free_stake_returned: false, boost_pct: null, filters: club.value.plan?.filters || {} },
              offer: { expiry: ukDateString(3) },
            },
          });
          added += 1;
        }
        for (let i = 1; i <= (club.value.free || 0); i += 1) {
          data.tasks.unshift({
            id: nextId("task"),
            value: {
              book: club.value.book,
              title: batchTitle(club.value.title, "freebet", i, club.value.free, total),
              mode: "freebet",
              format: "single",
              stake: club.value.free_stake ?? 5,
              note: club.value.note || "",
              club_id: club.id,
              offer_group: grp,
              offer_label: club.value.title,
              acca: null,
              plan: { league: club.value.plan?.league || null, due: ukDateString(3), free_stake_returned: Boolean(club.value.plan?.free_stake_returned), boost_pct: null, filters: club.value.plan?.filters || {} },
              offer: { expiry: ukDateString(3) },
            },
          });
          added += 1;
        }
        club.queued_this_week = true;
        saveStore(store);
        return { already_queued: false, added };
      }
      if (!sub && method === "DELETE") {
        data.clubs.splice(idx, 1);
        saveStore(store);
        return null;
      }
    }

    // Daily offers
    if (path === "/api/daily-offers" && method === "GET") return buildDailyBoard();
    const dailyMatch = path.match(/^\/api\/daily-offers\/([^/]+)\/(.+)$/);
    if (dailyMatch) {
      const bookId = decodeURIComponent(dailyMatch[1]);
      const action = dailyMatch[2];
      if (action === "done" && method === "POST") {
        data.dailyDone[bookId] = { outcome: body?.outcome || "done", completed_at: new Date().toISOString(), note: body?.note || "" };
        saveStore(store);
        return data.dailyDone[bookId];
      }
      if (action === "done" && method === "DELETE") {
        delete data.dailyDone[bookId];
        saveStore(store);
        return null;
      }
      if (action === "bets" && method === "POST") {
        const rates = computeHistoricalRates(data);
        const legs = [];
        for (let i = 0; i < (body?.qualifying_count || 0); i += 1) legs.push({ mode: "qualifying", format: "single", stake: body.qualifying_stake });
        for (let i = 0; i < (body?.free_count || 0); i += 1) legs.push({ mode: "freebet", format: "single", stake: body.free_stake, stake_returned: Boolean(body.stake_returned) });
        const ev = evaluateOfferLegs(rates, legs);
        if (rates.auto_prune && ev.evaluable && !ev.profitable) {
          return { added: 0, completion: null, skipped_negative_ev: true, ev };
        }
        const created = handleApi("/api/tasks/batch", "POST", {
          book: bookId,
          title: body?.title || "Daily offer",
          note: body?.note || "",
          qualifying_count: body?.qualifying_count || 0,
          qualifying_stake: body?.qualifying_stake,
          free_count: body?.free_count || 0,
          free_stake: body?.free_stake,
          plan: { free_stake_returned: Boolean(body?.stake_returned), filters: { min_back: body?.min_odds ?? null } },
          offer: { terms: body?.note || "" },
        });
        let completion = null;
        if (body?.mark_done) {
          completion = { outcome: (body?.free_count || 0) > 0 ? "won_free_bet" : "added_offer", completed_at: new Date().toISOString(), note: body?.title || "" };
          data.dailyDone[bookId] = completion;
          saveStore(store);
        }
        return { added: created.length, completion, skipped_negative_ev: false, ev };
      }
    }

    // Deposits & Exchange balances
    if (path === "/api/deposits" && method === "GET") return buildDepositsReport();
    if (path === "/api/deposits" && method === "POST") {
      const amountP = pence(Number(body?.amount || 0));
      if (amountP <= 0) throw new ApiError(400, "Enter a positive amount.");
      const kind = body?.venue_kind || "bookmaker";
      const id = body?.venue_id;
      const dir = body?.direction === "withdrawal" ? "withdrawal" : "deposit";
      const updateBal = body?.update_balance !== false;
      const delta = (dir === "withdrawal" ? -1 : 1) * (amountP / 100);
      let venueName = id;
      let balance_after = null;
      if (kind === "exchange") {
        if (updateBal) {
          data.exchangeBalances[id] = round2(Math.max(0, (data.exchangeBalances[id] ?? 0) + delta));
        }
        balance_after = data.exchangeBalances[id] ?? 0;
        venueName = EXCHANGE_META[id]?.name || id;
      } else {
        const bk = data.books.find(b => b.id === id);
        if (bk) {
          if (updateBal) {
            bk.value.balance = round2(Math.max(0, (bk.value.balance ?? 0) + delta));
            bk.value.balance_updated_at = new Date().toISOString();
          }
          balance_after = bk.value.balance;
          venueName = bk.value.name;
        }
      }
      const entry = {
        id: nextId("dep"),
        venue_kind: kind,
        venue_id: id,
        venue_name: venueName,
        direction: dir,
        amount_pence: amountP,
        recorded_at: new Date().toISOString(),
        note: String(body?.note ?? "").trim(),
        updated_balance: updateBal,
      };
      data.deposits.unshift(entry);
      saveStore(store);
      return { ...entry, balance_after };
    }
    const depDel = path.match(/^\/api\/deposits\/([^/]+)$/);
    if (depDel && method === "DELETE") {
      const id = decodeURIComponent(depDel[1]);
      const idx = data.deposits.findIndex(d => d.id === id);
      if (idx !== -1) {
        const entry = data.deposits[idx];
        if (entry.updated_balance !== false) {
          const reverseDelta = (entry.direction === "withdrawal" ? 1 : -1) * (entry.amount_pence / 100);
          if (entry.venue_kind === "exchange") {
            data.exchangeBalances[entry.venue_id] = round2(Math.max(0, (data.exchangeBalances[entry.venue_id] ?? 0) + reverseDelta));
          } else {
            const bk = data.books.find(b => b.id === entry.venue_id);
            if (bk) {
              bk.value.balance = round2(Math.max(0, (bk.value.balance ?? 0) + reverseDelta));
              bk.value.balance_updated_at = new Date().toISOString();
            }
          }
        }
        data.deposits.splice(idx, 1);
      }
      saveStore(store);
      return null;
    }
    const exBal = path.match(/^\/api\/exchanges\/([^/]+)\/balance$/);
    if (exBal && method === "PUT") {
      const exId = decodeURIComponent(exBal[1]);
      const bal = Number(body?.balance ?? 0);
      if (!Number.isFinite(bal) || bal < 0 || bal > 10000000) {
        throw new ApiError(400, "Enter a balance between £0 and £10,000,000.");
      }
      data.exchangeBalances[exId] = round2(bal);
      saveStore(store);
      return { exchange: exId, balance: data.exchangeBalances[exId], balance_pence: pence(data.exchangeBalances[exId]) };
    }

    // Calculators
    if (path === "/api/calculate" && method === "POST") return calculateCore(body);
    if (path === "/api/calculators" && method === "POST") return evaluateCalculator(body);

    // Matches, Accas & Refresh
    if (path === "/api/matches" && method === "POST") return scoreMatches(body || {});
    if (path === "/api/matches/select" && method === "POST") {
      const board = scoreMatches(body?.scope || {});
      const found = board.matches.find(m => m.fixture.id === body?.event_id && m.selection === body?.selection) || board.matches[0];
      if (!found) throw new ApiError(404, "Selected match not found in saved demo odds.");
      return found;
    }
    if (path === "/api/matches/refresh" && method === "POST") {
      const prov = store.settings.provider;
      if (prov === "manual") throw new ApiError(400, "Switch away from Manual entry in Settings to refresh odds.");
      if (!store.settings.keys[prov]) throw new ApiError(400, "Add the provider key in Settings before refreshing.");
      const scope = body || {};
      const task = resolveTaskForScope(scope);
      if (isTaskDeadlinePassed(task)) throw new ApiError(400, "The to-do's deadline has passed.");
      const { exchangeLinked, mappedExchange } = resolveExchangeLink(prov);
      if (!exchangeLinked) throw new ApiError(400, "The provider has no feed for this lay exchange. Choose a matched exchange first.");
      const bookId = task?.value.book || scope.book || "coral";
      const bookRow = directoryEntries(data).find(b => b.id === bookId);
      const leagueKey = task?.value.plan?.league || scope.league || null;
      const sportId = scope.sport || "football";
      const sportObj = store.settings.sports.find(sp => sp.id === sportId);
      const leagueLabel = leagueKey
        ? leagueDisplayName(leagueKey)
        : ((sportObj?.name || "Football") + " (next " + (store.settings.value.match_days || 7) + " days)");
      const cost = leagueKey ? 1 : Math.max(1, (sportObj?.leagues || []).length);
      const spent = store.settings.api_spent[prov] ?? 0;
      const limit = providerLimit(prov);
      const id = nextId("ref");
      store.pendingRefreshes[id] = { scope, provider: prov, cost };
      return {
        id,
        bookmaker: bookRow?.value.name || bookId,
        league: leagueLabel,
        exchange: store.settings.value.exchange,
        mapped_exchange: mappedExchange,
        provider: prov,
        period: providerPeriod(prov),
        cost,
        units: prov === "the_odds_api" ? "credits" : "requests",
        remaining: Math.max(0, limit - spent),
        spent,
        limit,
      };
    }
    if (path === "/api/matches/refresh/confirm" && method === "POST") {
      const pending = store.pendingRefreshes[body?.id];
      if (!pending) throw new ApiError(400, "Refresh confirmation expired or already used.");
      delete store.pendingRefreshes[body.id];
      const prov = pending.provider || store.settings.provider;
      const spent = store.settings.api_spent[prov] ?? 0;
      const limit = providerLimit(prov);
      if (spent + pending.cost > limit) {
        throw new ApiError(400, providerPeriod(prov) === "daily"
          ? "The app's daily limit is too low for this refresh."
          : "The app's monthly limit is too low for this refresh.");
      }
      store.settings.api_spent[prov] = spent + pending.cost;
      store.lastRefreshedAt = new Date().toISOString();
      saveStore(store);
      return scoreMatches(pending.scope);
    }
    if (path === "/api/matches/refresh/live" && method === "POST") {
      const prov = store.settings.provider;
      if (prov === "manual" || !store.settings.keys[prov]) {
        return { refreshed: false, skipped_reason: "provider_error", last_refreshed_at: store.lastRefreshedAt, board: null };
      }
      const spent = store.settings.api_spent[prov] ?? 0;
      const limit = providerLimit(prov);
      if (spent + 1 > limit) {
        return { refreshed: false, skipped_reason: "quota_limit", last_refreshed_at: store.lastRefreshedAt, board: null };
      }
      store.settings.api_spent[prov] = spent + 1;
      store.lastRefreshedAt = new Date().toISOString();
      saveStore(store);
      return { refreshed: true, skipped_reason: null, last_refreshed_at: store.lastRefreshedAt, board: scoreMatches(body || {}) };
    }
    if (path === "/api/accas" && method === "POST") return searchAccas(body || {});

    // Ledger & Bets
    if (path === "/api/ledger" && method === "GET") return buildLedgerReport();
    if (path === "/api/bets" && method === "GET") return data.bets;
    if (path === "/api/bets" && method === "POST") {
      if (body?.id) {
        const existing = data.bets.find(b => b.id === body.id);
        if (existing) {
          return {
            id: existing.id,
            expected_pence: existing.value.expected_pence,
            already_logged: true,
            auto_settled: Boolean(existing.value.settlement),
          };
        }
      }
      const calc = calculateCore(body.prices);
      const autoLog = Boolean(store.maintenance.config.auto_log_profit);
      let autoPence = calc.expected_pence;
      if (store.maintenance.config.profit_strategy === "greater") autoPence = Math.max(pence(calc.win), pence(calc.lose));
      else if (store.maintenance.config.profit_strategy === "fifty_fifty") autoPence = pence((calc.win + calc.lose) / 2);

      let offer_group = null;
      let offer_label = null;
      if (body.task_id) {
        const tIdx = data.tasks.findIndex(t => t.id === body.task_id);
        if (tIdx !== -1) {
          const t = data.tasks[tIdx];
          offer_group = t.value.offer_group || null;
          offer_label = t.value.offer_label || t.value.title || null;
          if (t.value.club_id) {
            const c = data.clubs.find(cl => cl.id === t.value.club_id);
            if (c) {
              if (t.value.mode === "qualifying") c.done_qualifying += 1;
              else c.done_free += 1;
            }
          }
          data.tasks.splice(tIdx, 1);
        }
      }

      const row = {
        id: body.id || nextId("bet"),
        value: {
          book: body.book || "",
          exchange: body.exchange || store.settings.value.exchange,
          event: body.event || "Custom match",
          selection: body.selection || "Selection",
          mode: body.prices.mode,
          offer_group,
          offer_label,
          logged_at: new Date().toISOString(),
          prices: body.prices,
          expected_pence: calc.expected_pence,
          settlement: autoLog ? { date: ukDateString(0), net_pence: autoPence } : null,
          withdrawals: [],
        },
      };
      data.bets.unshift(row);
      saveStore(store);
      return { id: row.id, expected_pence: calc.expected_pence, already_logged: false, auto_settled: autoLog };
    }
    if (path === "/api/bets/acca" && method === "POST") {
      if (body?.id) {
        const existing = data.bets.find(b => b.id === body.id);
        if (existing) {
          return { id: existing.id, expected_pence: null, already_logged: true, auto_settled: false };
        }
      }
      const legs = body.legs || [];
      const back = legs.reduce((p, l) => p * l.back, 1);
      const stake = Number(body.scope?.stake || 10);
      let taskRow = null;
      if (body.scope?.task_id) {
        const tIdx = data.tasks.findIndex(t => t.id === body.scope.task_id);
        if (tIdx !== -1) {
          taskRow = data.tasks[tIdx];
          if (taskRow.value.club_id) {
            const c = data.clubs.find(cl => cl.id === taskRow.value.club_id);
            if (c) {
              if (taskRow.value.mode === "qualifying") c.done_qualifying += 1;
              else c.done_free += 1;
            }
          }
          data.tasks.splice(tIdx, 1);
        }
      }
      const mode = taskRow?.value.mode || body.scope?.mode || "qualifying";
      const boostPct = mode === "boost" ? Number(taskRow?.value.plan?.boost_pct ?? body.scope?.boost_pct ?? 0) : null;
      const boostedBack = boostPct && validBoostPct(boostPct) ? Math.round(boostedOdds(back, boostPct) * 10000) / 10000 : null;
      const stakeReturned = mode === "freebet" && Boolean(taskRow?.value.plan?.free_stake_returned);
      const row = {
        id: body.id || nextId("bet"),
        value: {
          book: taskRow?.value.book || body.scope?.book || "",
          exchange: body.exchange || store.settings.value.exchange,
          event: taskRow?.value.title || (legs.length + "-fold Accumulator"),
          selection: legs.length + "-leg acca",
          mode,
          offer_group: taskRow?.value.offer_group || null,
          offer_label: taskRow?.value.offer_label || null,
          logged_at: new Date().toISOString(),
          prices: null,
          acca: {
            back: Math.round(back * 1000000) / 1000000,
            stake_pence: pence(stake),
            stake_returned: stakeReturned,
            boost_pct: boostPct,
            boosted_back: boostedBack,
            legs,
          },
          expected_pence: null,
          settlement: null,
          withdrawals: [],
        },
      };
      data.bets.unshift(row);
      saveStore(store);
      return { id: row.id, expected_pence: null, already_logged: false, auto_settled: false };
    }
    const betSettle = path.match(/^\/api\/bets\/([^/]+)\/settlement$/);
    if (betSettle && method === "PUT") {
      const id = decodeURIComponent(betSettle[1]);
      const bet = data.bets.find(b => b.id === id);
      if (!bet) throw new ApiError(404, "Bet not found.");
      if (bet.value.settlement) throw new ApiError(409, "This bet is already settled.");
      const net = Number(body?.net);
      if (!Number.isFinite(net)) throw new ApiError(400, "Enter a valid net result.");
      bet.value.settlement = { date: ukDateString(0), net_pence: pence(net) };
      bet.value.withdrawals = [];
      if (Number(body?.bookmaker_withdrawal) > 0 && bet.value.book) {
        bet.value.withdrawals.push({ venue: "bookmaker", account: bet.value.book, amount_pence: pence(Number(body.bookmaker_withdrawal)), withdrawn_at: null });
      }
      if (Number(body?.exchange_withdrawal) > 0 && bet.value.exchange) {
        bet.value.withdrawals.push({ venue: "exchange", account: bet.value.exchange, amount_pence: pence(Number(body.exchange_withdrawal)), withdrawn_at: null });
      }
      saveStore(store);
      return null;
    }
    const betOffer = path.match(/^\/api\/bets\/([^/]+)\/offer$/);
    if (betOffer && method === "PUT") {
      const id = decodeURIComponent(betOffer[1]);
      const bet = data.bets.find(b => b.id === id);
      if (!bet) throw new ApiError(404, "Bet not found.");
      bet.value.offer_group = body?.offer_group || null;
      bet.value.offer_label = body?.offer_label || null;
      saveStore(store);
      return null;
    }
    const betWith = path.match(/^\/api\/bets\/([^/]+)\/withdrawals\/([^/]+)$/);
    if (betWith && method === "PUT") {
      const id = decodeURIComponent(betWith[1]);
      const venue = decodeURIComponent(betWith[2]);
      const bet = data.bets.find(b => b.id === id);
      if (bet) {
        const w = (bet.value.withdrawals || []).find(item => item.venue === venue && !item.withdrawn_at);
        if (w) w.withdrawn_at = new Date().toISOString();
        saveStore(store);
      }
      return null;
    }

    // Settings, Theme, Sports, Maintenance
    if (path === "/api/settings" && method === "GET") return buildSettingsPayload();
    if (path === "/api/settings" && method === "PUT") {
      if (body?.provider) store.settings.provider = body.provider;
      if (body?.value) {
        store.settings.value = { ...store.settings.value, ...body.value };
        if (body.value.exchange && Number.isFinite(body.value.commission)) {
          store.settings.commission_rates[body.value.exchange] = body.value.commission;
        }
      }
      saveStore(store);
      return null;
    }
    if (path === "/api/settings/provider" && method === "PUT") {
      if (body?.provider) store.settings.provider = body.provider;
      saveStore(store);
      return buildSettingsPayload();
    }
    if (path === "/api/settings/matched-exchange" && method === "PUT") {
      store.settings.value.matched_exchange = body?.matched_exchange || null;
      saveStore(store);
      return null;
    }
    if (path === "/api/settings/auto-refresh" && method === "PUT") {
      store.settings.value.auto_refresh_enabled = Boolean(body?.enabled);
      saveStore(store);
      return { auto_refresh_enabled: store.settings.value.auto_refresh_enabled };
    }
    if (path === "/api/settings/api-limits" && method === "PUT") {
      store.settings.api_limits = { ...store.settings.api_limits, ...body };
      saveStore(store);
      return null;
    }
    if (path === "/api/settings/external-api" && method === "PUT") {
      store.settings.external_api.enabled = Boolean(body?.enabled);
      saveStore(store);
      return store.settings.external_api;
    }
    if (path === "/api/settings/external-api/token" && method === "POST") {
      store.settings.external_api.token_configured = true;
      saveStore(store);
      return { token: "dockodds_fb_demo_sample_token_only_not_real" };
    }
    if (path === "/api/settings/external-api/token" && method === "DELETE") {
      store.settings.external_api.token_configured = false;
      saveStore(store);
      return null;
    }
    const keyMatch = path.match(/^\/api\/settings\/keys\/([^/]+)$/);
    if (keyMatch) {
      const prov = decodeURIComponent(keyMatch[1]);
      if (method === "PUT" && !String(body?.key ?? "").trim()) {
        throw new ApiError(400, "Enter an API key before saving.");
      }
      store.settings.keys[prov] = method === "PUT";
      saveStore(store);
      return null;
    }
    if (path === "/api/settings/sports" && method === "PUT") {
      const rawSports = Array.isArray(body?.sports) ? body.sports : defaultSports();
      if (!rawSports.length) throw new ApiError(400, "Keep at least one sport configured.");
      store.settings.sports = rawSports.map(sp => ({
        id: sp.id && String(sp.id).trim() ? slugify(sp.id) : (slugify(sp.name) || nextId("sport")),
        name: String(sp.name ?? "").trim() || "Sport",
        enabled: Boolean(sp.enabled),
        leagues: (sp.leagues || []).map(l => ({ key: String(l.key ?? "").trim().toLowerCase(), name: String(l.name ?? "").trim() })).filter(l => l.key && l.name),
      })).filter(sp => sp.leagues.length > 0);
      saveStore(store);
      return store.settings.sports;
    }
    if (path === "/api/settings/sports/reset" && method === "POST") {
      store.settings.sports = defaultSports();
      saveStore(store);
      return store.settings.sports;
    }
    if (path === "/api/settings/theme" && method === "PUT") {
      const hexFields = ["banner_start", "banner_end", "accent", "background", "usage_high", "usage_mid", "usage_low"];
      const next = { ...defaultTheme(), ...store.settings.theme };
      for (const k of hexFields) {
        if (body?.[k] !== undefined) {
          const val = String(body[k]).trim().toLowerCase();
          if (!/^#[0-9a-f]{6}$/.test(val)) throw new ApiError(400, "Enter valid #RRGGBB hex colours.");
          next[k] = val;
        }
      }
      if (body?.banner_angle !== undefined) next.banner_angle = Math.max(0, Math.min(360, Math.trunc(Number(body.banner_angle) || 180)));
      if (body?.usage_warn_pct !== undefined) next.usage_warn_pct = Math.max(5, Math.min(99, Math.trunc(Number(body.usage_warn_pct) || 80)));
      if (body?.usage_smooth !== undefined) next.usage_smooth = Boolean(body.usage_smooth);
      store.settings.theme = next;
      saveStore(store);
      return store.settings.theme;
    }
    if (path === "/api/settings/theme/reset" && method === "POST") {
      store.settings.theme = defaultTheme();
      saveStore(store);
      return store.settings.theme;
    }
    if (path === "/api/maintenance" && method === "GET") return store.maintenance;
    if (path === "/api/maintenance" && method === "PUT") {
      const days = Math.trunc(Number(body?.bet_retention_days));
      if (!Number.isFinite(days) || days < 1 || days > 3650) {
        throw new ApiError(400, "Enter a bet retention period between 1 and 3,650 days.");
      }
      store.maintenance.config = {
        bet_retention_days: days,
        auto_log_profit: Boolean(body?.auto_log_profit),
        profit_strategy: ["lesser", "greater", "fifty_fifty"].includes(body?.profit_strategy) ? body.profit_strategy : "lesser",
      };
      saveStore(store);
      return null;
    }

    // Profiles
    if (path === "/api/profiles" && method === "GET") return buildProfilesPayload();
    if (path === "/api/profiles" && method === "POST") {
      const name = String(body?.name ?? "").trim();
      if (!name) throw new ApiError(400, "Enter a user name.");
      const id = nextId("user");
      const seed = body?.book_seed === "copy_current"
        ? { ...createProfileData("empty"), books: JSON.parse(JSON.stringify(activeData().books)) }
        : createProfileData(body?.book_seed || "fresh_prospective");
      store.profiles.push({ id, name, is_default: false, data: seed });
      if (body?.switch_to) store.activeProfileId = id;
      saveStore(store);
      return buildProfilesPayload();
    }
    if (path === "/api/profiles/select" && method === "POST") {
      const target = store.profiles.find(p => p.id === body?.id);
      if (!target) throw new ApiError(404, "User not found.");
      store.activeProfileId = target.id;
      saveStore(store);
      return buildProfilesPayload();
    }
    const profMatch = path.match(/^\/api\/profiles\/([^/]+)$/);
    if (profMatch) {
      const id = decodeURIComponent(profMatch[1]);
      const idx = store.profiles.findIndex(p => p.id === id);
      if (idx === -1) throw new ApiError(404, "User not found.");
      if (method === "PUT") {
        store.profiles[idx].name = String(body?.name ?? "").trim() || store.profiles[idx].name;
        saveStore(store);
        return buildProfilesPayload();
      }
      if (method === "DELETE" && !store.profiles[idx].is_default) {
        store.profiles.splice(idx, 1);
        if (store.activeProfileId === id) store.activeProfileId = store.profiles[0].id;
        saveStore(store);
        return buildProfilesPayload();
      }
    }

    // Email Offer Scanner (full interactive sample inbox)
    if (path === "/api/gmail" && method === "GET") {
      const rates = computeHistoricalRates(data);
      const offers = (data.gmailOffers || [])
        .filter(o => !o.dismissed)
        .map(o => {
          const legs = [];
          for (let i = 0; i < (o.qualifying_count || 0); i += 1) {
            legs.push({ mode: "qualifying", format: o.qualifying_format || "single", stake: o.qualifying_stake });
          }
          for (let i = 0; i < (o.free_count || 0); i += 1) {
            legs.push({ mode: "freebet", format: o.reward_format || "single", stake: o.free_stake, stake_returned: Boolean(o.free_stake_returned) });
          }
          return { ...o, ev: evaluateOfferLegs(rates, legs) };
        });
      return { ...store.settings.email_scanner, offers };
    }
    if (path === "/api/gmail/enabled" && method === "PUT") {
      store.settings.email_scanner.enabled = Boolean(body?.enabled);
      saveStore(store);
      return store.settings.email_scanner;
    }
    if (path === "/api/gmail/imap" && method === "PUT") {
      const email = String(body?.email ?? "").trim();
      if (!email || !email.includes("@")) throw new ApiError(400, "Enter a valid email address.");
      store.settings.email_scanner.email = email;
      store.settings.email_scanner.host = String(body?.host ?? "imap.gmail.com").trim() || "imap.gmail.com";
      store.settings.email_scanner.port = Math.trunc(Number(body?.port) || 993);
      store.settings.email_scanner.mailbox = String(body?.mailbox ?? "INBOX").trim() || "INBOX";
      if (body?.password) store.settings.email_scanner.has_password = true;
      store.settings.email_scanner.configured = Boolean(store.settings.email_scanner.email && store.settings.email_scanner.has_password);
      saveStore(store);
      return null;
    }
    if (path === "/api/gmail/imap" && method === "DELETE") {
      store.settings.email_scanner.email = "";
      store.settings.email_scanner.has_password = false;
      store.settings.email_scanner.configured = false;
      store.settings.email_scanner.enabled = false;
      saveStore(store);
      return null;
    }
    if (path === "/api/gmail/config" && method === "PUT") {
      store.settings.email_scanner.config = {
        ...store.settings.email_scanner.config,
        keywords: Array.isArray(body?.keywords) ? body.keywords : store.settings.email_scanner.config.keywords,
        lookback_days: Math.trunc(Number(body?.lookback_days) || 7),
        max_messages: Math.trunc(Number(body?.max_messages) || 50),
        filters: body?.filters || store.settings.email_scanner.config.filters,
        auto_add_todos: Boolean(body?.auto_add_todos),
        delete_after_add: Boolean(body?.delete_after_add),
      };
      saveStore(store);
      return null;
    }
    if (path === "/api/gmail/test" && method === "POST") {
      return { ok: true, message: "Demo IMAP check passed (simulated TLS EXAMINE on " + (store.settings.email_scanner.mailbox || "INBOX") + " — zero network calls)." };
    }
    if (path === "/api/gmail/scan" && method === "POST") {
      if (!data.gmailOffers || !data.gmailOffers.some(o => !o.dismissed)) {
        data.gmailOffers = buildSampleGmailOffers();
      }
      store.settings.email_scanner.config.last_scan_at = new Date().toISOString();
      const visible = data.gmailOffers.filter(o => !o.dismissed);
      saveStore(store);
      return {
        scanned: 18,
        matched: visible.length,
        new_offers: visible.filter(o => !o.added_task_id).length,
        auto_added_offers: 0,
        auto_added_tasks: 0,
        deleted_emails: 0,
        skipped_bet_builder: 2,
        skipped_non_sports: 5,
        skipped_format: 0,
        skipped_negative_ev: 0,
        offers: visible,
      };
    }
    const gmailOfferMatch = path.match(/^\/api\/gmail\/offers\/([^/]+)\/(.+)$/);
    if (gmailOfferMatch && method === "POST") {
      const msgId = decodeURIComponent(gmailOfferMatch[1]);
      const action = gmailOfferMatch[2];
      const offer = (data.gmailOffers || []).find(o => o.message_id === msgId);
      if (!offer) throw new ApiError(404, "Email offer not found.");
      if (action === "add-todo") {
        const book = body?.book || offer.detected_book;
        const created = handleApi("/api/tasks/batch", "POST", {
          book,
          title: offer.subject,
          note: offer.snippet,
          qualifying_count: offer.qualifying_count || 0,
          qualifying_stake: offer.qualifying_stake,
          qualifying_acca: offer.qualifying_format === "accumulator" ? offer.qualifying_acca : null,
          free_count: offer.free_count || 0,
          free_stake: offer.free_stake,
          free_acca: offer.reward_format === "accumulator" ? offer.reward_acca : null,
          plan: { free_stake_returned: Boolean(offer.free_stake_returned), filters: { min_back: offer.min_odds ?? null } },
        });
        offer.added_task_id = created[0]?.id || "added";
        let email_deleted = false;
        if (body?.delete_email) {
          offer.dismissed = true;
          email_deleted = true;
        }
        saveStore(store);
        return { added: created.length, email_deleted, deleted_destination: email_deleted ? "[Gmail]/Bin" : null, remaining_in_email: 0 };
      }
      if (action === "delete-email") {
        offer.dismissed = true;
        saveStore(store);
        return { ok: true, destination: "[Gmail]/Bin" };
      }
      if (action === "dismiss") {
        offer.dismissed = true;
        saveStore(store);
        return null;
      }
    }

    // Data Export & Import (JSON + RFC-4180 CSV)
    if (path === "/api/data/export" && method === "GET") {
      return {
        __raw: true,
        contentType: "application/json; charset=utf-8",
        filename: "dockodds-export-" + ukDateString(0) + ".json",
        body: JSON.stringify(buildExportBundle(data), null, 2),
      };
    }
    if (path === "/api/data/export/bets.csv" && method === "GET") {
      return {
        __raw: true,
        contentType: "text/csv; charset=utf-8",
        filename: "dockodds-bets-" + ukDateString(0) + ".csv",
        body: buildBetsCsv(data),
      };
    }
    if (path === "/api/data/import" && method === "POST") {
      const mode = url.searchParams.get("mode") === "replace" ? "replace" : "merge";
      const bundle = body || (rawBody ? JSON.parse(rawBody) : null);
      if (!bundle || bundle.format !== "dockodds.export.v1" || !bundle.data) {
        throw new ApiError(400, 'Unsupported export format. Expected format "dockodds.export.v1".');
      }
      const src = bundle.data;
      const mergeById = (existing, incoming) => {
        if (mode === "replace") return [...incoming];
        const map = new Map(existing.map(r => [r.id, r]));
        for (const r of incoming) map.set(r.id, r);
        return [...map.values()];
      };
      const inBooks = Array.isArray(src.books) ? src.books : [];
      const inTasks = Array.isArray(src.tasks) ? src.tasks : [];
      const inClubs = Array.isArray(src.clubs) ? src.clubs : [];
      const inBets = Array.isArray(src.bets) ? src.bets : [];
      const inDeposits = Array.isArray(src.deposits) ? src.deposits : [];

      if (mode === "replace") data.hasHistoricalSeed = false;
      if (inBooks.length || mode === "replace") data.books = mergeById(data.books, inBooks);
      if (inTasks.length || mode === "replace") data.tasks = mergeById(data.tasks, inTasks);
      if (inClubs.length || mode === "replace") data.clubs = mergeById(data.clubs, inClubs);
      if (inBets.length || mode === "replace") data.bets = mergeById(data.bets, inBets);
      if (inDeposits.length || mode === "replace") data.deposits = mergeById(data.deposits, inDeposits);
      if (src.exchange_balances && typeof src.exchange_balances === "object") {
        data.exchangeBalances = { ...data.exchangeBalances, ...src.exchange_balances };
      }
      let settings_imported = false;
      if (src.settings) {
        if (src.settings.default) { store.settings.value = { ...store.settings.value, ...src.settings.default }; settings_imported = true; }
        if (src.settings.maintenance) { store.maintenance.config = { ...store.maintenance.config, ...src.settings.maintenance }; settings_imported = true; }
        if (src.settings.theme) { store.settings.theme = { ...defaultTheme(), ...src.settings.theme }; settings_imported = true; }
        if (Array.isArray(src.settings.sports) && src.settings.sports.length) { store.settings.sports = src.settings.sports; settings_imported = true; }
      }
      saveStore(store);
      return {
        mode,
        books: inBooks.length,
        tasks: inTasks.length,
        clubs: inClubs.length,
        bets: inBets.length,
        deposits: inDeposits.length,
        settings_imported,
        total_records: inBooks.length + inTasks.length + inClubs.length + inBets.length + inDeposits.length,
      };
    }
    if (path === "/api/data/import/bets-csv" && method === "POST") {
      const rows = parseCsv(rawBody || "");
      if (rows.length < 2) throw new ApiError(400, "CSV file must contain a header row and at least one bet row.");
      const headers = rows[0].map(h => h.trim().toLowerCase().replace(/[^a-z0-9]/g, ""));
      const col = (...names) => headers.findIndex(h => names.includes(h));
      const cId = col("id");
      const cDate = col("date", "loggedat", "timestamp");
      const cBook = col("bookmaker", "book", "bookie");
      const cEvent = col("event", "match", "fixture");
      const cSel = col("selection", "bet", "pick");
      const cType = col("bettype", "type", "mode");
      const cStake = col("stake");
      const cBack = col("backodds", "back");
      const cLay = col("layodds", "lay");
      const cEx = col("exchange");
      const cComm = col("commissionpct", "commission");
      const cSr = col("stakereturned", "sr");
      const cProfit = col("profit", "net", "pnl");
      const cStatus = col("status");
      const cGrp = col("offergroup");
      const cLbl = col("offerlabel");

      let imported = 0;
      let updated = 0;
      let created_books = 0;
      for (const r of rows.slice(1)) {
        const bookRaw = (cBook >= 0 ? r[cBook] : "").trim();
        let bookId = "";
        if (bookRaw) {
          const norm = bookIdentity(bookRaw);
          let found = data.books.find(b => b.id === norm || bookIdentity(b.value.name) === norm);
          if (!found && norm) {
            found = {
              id: norm,
              value: { name: bookRaw, feed: norm, category: "good", saved_category: "good", related_to: null, balance: null, free_bet_balance: null, balance_updated_at: null, daily_offer: null, welcome_offer: null },
            };
            data.books.push(found);
            created_books += 1;
          }
          bookId = found?.id || norm;
        }
        const id = (cId >= 0 && r[cId]?.trim()) ? r[cId].trim() : nextId("csvbet");
        const modeRaw = (cType >= 0 ? r[cType] : "").trim().toLowerCase();
        const mode = modeRaw.includes("free") ? "freebet" : modeRaw.includes("boost") ? "boost" : modeRaw.includes("manual") ? "manual" : "qualifying";
        const stake = cStake >= 0 ? Number(r[cStake].replace(/[£€$,\s+]/g, "")) : NaN;
        const back = cBack >= 0 ? Number(r[cBack]) : NaN;
        const lay = cLay >= 0 ? Number(r[cLay]) : NaN;
        const comm = cComm >= 0 && r[cComm] !== "" ? Number(r[cComm].replace("%", "")) : store.settings.value.commission;
        const sr = cSr >= 0 && /^(true|1|yes|sr)$/i.test(r[cSr].trim());
        const profit = cProfit >= 0 && r[cProfit].trim() !== "" ? Number(r[cProfit].replace(/[£€$,\s+]/g, "")) : NaN;
        const status = (cStatus >= 0 ? r[cStatus] : "").trim().toLowerCase();
        const loggedAt = (cDate >= 0 && !Number.isNaN(Date.parse(r[cDate]))) ? new Date(r[cDate]).toISOString() : new Date().toISOString();
        const prices = validOdds(back) && validOdds(lay) && validStake(stake)
          ? { back, lay, stake, commission: validCommission(comm) ? comm : 2, mode, stake_returned: sr, boost_pct: 0 }
          : null;
        const settlement = status === "settled" || (Number.isFinite(profit) && status !== "open")
          ? { date: loggedAt.slice(0, 10), net_pence: Number.isFinite(profit) ? pence(profit) : 0 }
          : null;
        const betRow = {
          id,
          value: {
            book: bookId,
            exchange: (cEx >= 0 && r[cEx]?.trim()) || store.settings.value.exchange,
            event: (cEvent >= 0 && r[cEvent]?.trim()) || "Imported bet",
            selection: (cSel >= 0 && r[cSel]?.trim()) || "Selection",
            mode,
            offer_group: (cGrp >= 0 && r[cGrp]?.trim()) || null,
            offer_label: (cLbl >= 0 && r[cLbl]?.trim()) || null,
            logged_at: loggedAt,
            prices,
            expected_pence: Number.isFinite(profit) ? pence(profit) : (prices ? calculateCore(prices).expected_pence : null),
            settlement,
            withdrawals: [],
          },
        };
        const existingIdx = data.bets.findIndex(b => b.id === id);
        if (existingIdx !== -1) { data.bets[existingIdx] = betRow; updated += 1; }
        else { data.bets.unshift(betRow); imported += 1; }
      }
      saveStore(store);
      return { imported, updated, created_books, total_rows: rows.length - 1 };
    }

    throw new ApiError(404, "Endpoint not implemented in browser demo: " + method + " " + path);
  }

  /* -------------------------------------------------------------------------
   * Patch window.fetch in browser & mount subtle top demo banner (standalone)
   * ------------------------------------------------------------------------- */

  if (typeof window !== "undefined") {
    const nativeFetch = window.fetch ? window.fetch.bind(window) : null;
    window.fetch = async function patchedFetch(input, init = {}) {
      const url = typeof input === "string" ? input : input?.url || "";
      if (url.startsWith("/api/")) {
        const method = (init.method || "GET").toUpperCase();
        const rawBody = typeof init.body === "string" ? init.body : null;
        let body = null;
        if (rawBody != null && rawBody.trim().startsWith("{")) {
          try { body = JSON.parse(rawBody); } catch { body = null; }
        }
        try {
          const result = handleApi(url, method, body, rawBody);
          if (result === null) {
            return new Response(null, { status: 204 });
          }
          if (result && result.__raw) {
            const headers = { "content-type": result.contentType };
            if (result.filename) {
              headers["content-disposition"] = 'attachment; filename="' + result.filename + '"';
            }
            return new Response(result.body, { status: 200, headers });
          }
          return new Response(JSON.stringify(result), {
            status: 200,
            headers: { "content-type": "application/json; charset=utf-8" },
          });
        } catch (err) {
          const status = err instanceof ApiError ? err.status : 500;
          return new Response(JSON.stringify({ error: err.message || "Demo error" }), {
            status,
            headers: { "content-type": "application/json; charset=utf-8" },
          });
        }
      }
      if (!nativeFetch) throw new Error("fetch unavailable");
      return nativeFetch(input, init);
    };

    function mountDemoBanner() {
      if (document.getElementById("dockodds-demo-ribbon")) return;
      const inFrame = window.self !== window.top;
      if (inFrame) return;
      const bar = document.createElement("div");
      bar.id = "dockodds-demo-ribbon";
      bar.style.cssText = [
        "display:flex;align-items:center;justify-content:space-between;gap:.65rem;flex-wrap:wrap;",
        "padding:.42rem 1.1rem;background:#0a2019;color:#d6eee3;font-size:.8rem;border-bottom:1px solid rgba(199,243,223,.18);",
      ].join("");

      const left = document.createElement("span");
      left.style.cssText = "display:inline-flex;align-items:center;gap:.45rem;flex-wrap:wrap;";
      const pill = document.createElement("strong");
      pill.textContent = "LIVE CONTAINER UI DEMO";
      pill.style.cssText = "background:rgba(199,243,223,.16);color:#c7f3df;padding:.1rem .45rem;border-radius:999px;font-size:.7rem;letter-spacing:.04em;";
      const note = document.createElement("span");
      note.textContent = "Exact DockOdds web app running 100% in your browser with sample data · Never places bets";
      left.append(pill, note);

      const right = document.createElement("span");
      right.style.cssText = "display:inline-flex;align-items:center;gap:.45rem;flex-wrap:wrap;";

      const resetBtn = document.createElement("button");
      resetBtn.type = "button";
      resetBtn.textContent = "Reset demo";
      resetBtn.style.cssText = "background:rgba(255,255,255,.1);color:#fff;border:1px solid rgba(255,255,255,.24);border-radius:.4rem;padding:.22rem .55rem;font-size:.76rem;font-weight:600;cursor:pointer;";
      resetBtn.addEventListener("click", () => {
        try { window.localStorage.removeItem(STORAGE_KEY); } catch {}
        window.location.reload();
      });
      right.append(resetBtn);

      const backLink = document.createElement("a");
      backLink.href = "../";
      backLink.textContent = "← Back to dockodds.co.uk";
      backLink.style.cssText = "color:#c7f3df;text-decoration:none;font-weight:640;padding:.2rem .45rem;";
      right.append(backLink);

      const deploy = document.createElement("a");
      deploy.href = "https://railway.com/deploy/kMG_79";
      deploy.target = "_blank";
      deploy.rel = "noopener noreferrer";
      deploy.textContent = "Deploy your own (1-Click) →";
      deploy.style.cssText = "background:#218565;color:#fff;text-decoration:none;font-weight:680;padding:.24rem .6rem;border-radius:.4rem;font-size:.76rem;";
      right.append(deploy);

      bar.append(left, right);
      document.body.prepend(bar);
    }

    if (!window.location.hash) {
      window.location.hash = "#matches";
    }

    window.addEventListener("message", event => {
      if (event.origin !== window.location.origin) return;
      const msg = event.data;
      if (!msg || typeof msg !== "object") return;
      if (msg.type === "dockodds-demo-nav" && typeof msg.hash === "string" && msg.hash.startsWith("#")) {
        window.location.hash = msg.hash;
      } else if (msg.type === "dockodds-demo-reset") {
        try { window.localStorage.removeItem(STORAGE_KEY); } catch {}
        window.location.reload();
      }
    });

    function notifyParentHash() {
      if (window.self !== window.top && window.parent) {
        try {
          window.parent.postMessage({ type: "dockodds-demo-hash", hash: window.location.hash || "#matches" }, window.location.origin);
        } catch {}
      }
    }
    window.addEventListener("hashchange", notifyParentHash);

    let autoSeedDone = false;
    let bootObserver = null;
    function autoSeedInitialMatches() {
      if (autoSeedDone) return;
      const ws = document.getElementById("workspace");
      const matchesPage = document.getElementById("matches");
      const bookSel = document.getElementById("match-book");
      const compareBtn = document.getElementById("compare");
      if (!ws || ws.hidden || !bookSel || !compareBtn) return;
      if (bookSel.options.length <= 1) return;
      notifyParentHash();
      if (matchesPage && matchesPage.hidden) return;
      autoSeedDone = true;
      if (bootObserver) {
        bootObserver.disconnect();
        bootObserver = null;
      }
      if (!bookSel.value && [...bookSel.options].some(o => o.value === "coral")) {
        bookSel.value = "coral";
        bookSel.dispatchEvent(new Event("change", { bubbles: true }));
        compareBtn.click();
        window.setTimeout(() => {
          const firstUse = document.querySelector("#match-list button");
          if (firstUse && firstUse.textContent === "Use match") firstUse.click();
        }, 120);
      }
    }

    window.addEventListener("hashchange", () => {
      window.setTimeout(autoSeedInitialMatches, 60);
    });

    bootObserver = new MutationObserver(autoSeedInitialMatches);
    if (document.readyState === "loading") {
      document.addEventListener("DOMContentLoaded", () => {
        mountDemoBanner();
        bootObserver.observe(document.body, { attributes: true, subtree: true, childList: true });
        window.setTimeout(autoSeedInitialMatches, 250);
      });
    } else {
      mountDemoBanner();
      bootObserver.observe(document.body, { attributes: true, subtree: true, childList: true });
      window.setTimeout(autoSeedInitialMatches, 250);
    }
  }

  if (typeof module !== "undefined" && module.exports) {
    module.exports = {
      pence,
      round2,
      calculateCore,
      evaluateCalculator,
      handleApi,
      createDefaultStore,
      parseCsv,
    };
  }
})();
