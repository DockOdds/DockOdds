/**
 * DockOdds In-Browser Container Backend (100% client-side, zero network calls).
 *
 * Intercepts `/api/*` requests made by the unmodified DockOdds `web/*.js`
 * frontend modules so the exact Rust container UI runs statically on GitHub
 * Pages with sample odds, all 10 integer-pence calculators, bookies, to-dos,
 * weekly bet clubs, daily offers, two-click settlements, theme customiser,
 * and multi-user profiles persisted in localStorage.
 */
(() => {
  "use strict";

  const STORAGE_KEY = "dockodds_container_demo_v1";
  const MAX_ODDS = 10000;
  const MAX_STAKE = 10000;
  const MAX_ROLLOVER = 100000;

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

  function cleanLabel(raw, fallback) {
    const s = String(raw ?? "").trim();
    return s ? s.slice(0, 120) : fallback;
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
    const { back, lay, stake, commission, mode, stake_returned } = prices || {};
    if (mode === "manual" || !validOdds(back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission)) {
      throw new ApiError(400, "Enter decimal odds above 1, a positive stake and commission below 100%.");
    }
    const rate = commission / 100;
    const cashStake = mode === "qualifying" ? stake : 0;
    const backWin = mode === "freebet" && stake_returned ? stake * back : stake * (back - 1);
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
   * Sample Demo Workspace Data (mirrors DockOdds SQLite seed + rich sample activity)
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
        starts_at: isoOffset(1, 15, 0),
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
        starts_at: isoOffset(1, 17, 30),
        outcomes: [
          { selection: "Liverpool", lay: 1.64, avail: 520, backs: { bet365: 1.62, coral: 1.61, skybet: 1.62, paddypower: 1.62, ladbrokes: 1.61, williamhill: 1.6 } },
          { selection: "Draw", lay: 4.5, avail: 94, backs: { bet365: 4.4, coral: 4.33, skybet: 4.33, paddypower: 4.4, ladbrokes: 4.33, williamhill: 4.33 } },
          { selection: "Aston Villa", lay: 5.8, avail: 78, backs: { bet365: 5.6, coral: 5.5, skybet: 5.5, paddypower: 5.6, ladbrokes: 5.5, williamhill: 5.5 } },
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
        starts_at: isoOffset(1, 12, 30),
        outcomes: [
          { selection: "Leeds", lay: 1.74, avail: 210, backs: { coral: 1.72, bet365: 1.73, skybet: 1.72, paddypower: 1.72, ladbrokes: 1.72, williamhill: 1.7 } },
          { selection: "Draw", lay: 4.6, avail: 76, backs: { coral: 4.5, bet365: 4.5, skybet: 4.4, paddypower: 4.5, ladbrokes: 4.4, williamhill: 4.4 } },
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
        id: "fx_chelt_1425",
        league: "horse_racing_uk",
        event: "14:25 Cheltenham",
        starts_at: isoOffset(0, 14, 25),
        outcomes: [
          { selection: "Emerald Harbor", lay: 6.2, avail: 62, backs: { skybet: 6.0, bet365: 6.0, coral: 5.8, paddypower: 6.0, williamhill: 6.0, ladbrokes: 5.8 } },
          { selection: "Northern Vale", lay: 3.45, avail: 115, backs: { skybet: 3.4, bet365: 3.4, coral: 3.35, paddypower: 3.4, williamhill: 3.35, ladbrokes: 3.35 } },
        ],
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
        books: books.map(b => ({
          ...b,
          value: { ...b.value, category: "prospective", saved_category: "prospective", balance: null, free_bet_balance: null },
        })),
        tasks: [],
        clubs: [],
        bets: [],
        dailyDone: {},
        deposits: [],
        exchangeBalances: { smarkets: 0, betfair_ex_uk: 0, matchbook: 0 },
      };
    }
    if (seed === "empty") {
      return {
        books: [],
        tasks: [],
        clubs: [],
        bets: [],
        dailyDone: {},
        deposits: [],
        exchangeBalances: { smarkets: 0, betfair_ex_uk: 0, matchbook: 0 },
      };
    }

    const offerGroup = "offer-coral-weekend";
    const tasks = [
      {
        id: "task_coral_q",
        value: {
          book: "coral",
          title: "Weekend Reload — Bet £10 Get £5",
          mode: "qualifying",
          format: "single",
          stake: 10,
          stake_returned: false,
          offer_group: offerGroup,
          offer_label: "Weekend Reload — Bet £10 Get £5",
          plan: { league: "soccer_epl", due: ukDateString(2), filters: { min_back: 1.5, max_back: 5.0, max_liability: null, min_liquidity: 20 } },
          offer: { expiry: ukDateString(2), note: "Place £10 on any Premier League match at 1.50+." },
        },
      },
      {
        id: "task_coral_fb",
        value: {
          book: "coral",
          title: "Weekend Reload — £5 Free Bet",
          mode: "freebet",
          format: "single",
          stake: 5,
          stake_returned: false,
          offer_group: offerGroup,
          offer_label: "Weekend Reload — Bet £10 Get £5",
          plan: { league: "soccer_epl", due: ukDateString(4), filters: { min_back: 3.0, max_back: 10.0, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(4), note: "Use on high odds (3.0+) for ~75% SNR extraction." },
        },
      },
      {
        id: "task_sky_club",
        value: {
          book: "skybet",
          title: "Sky Bet Club — £5 Free Bet",
          mode: "freebet",
          format: "single",
          stake: 5,
          stake_returned: false,
          club_id: "club_sky",
          offer_group: "club-sky-wk",
          offer_label: "Sky Bet Club",
          plan: { league: null, due: ukDateString(3), filters: { min_back: 3.0, max_back: null, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(3), note: "Weekly Bet Club reward." },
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
          stake_returned: false,
          offer_group: null,
          offer_label: null,
          plan: { league: "soccer_epl", due: ukDateString(2), filters: { min_back: 3.5, max_back: 9.0, max_liability: null, min_liquidity: null } },
          offer: { expiry: ukDateString(2), note: "Reward from Wonder Wheel." },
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
          prices: { back: 3.1, lay: 3.15, stake: 10, commission: 2, mode: "freebet", stake_returned: false },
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
          prices: { back: 1.62, lay: 1.64, stake: 10, commission: 2, mode: "qualifying", stake_returned: false },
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
          prices: { back: 4.2, lay: 4.3, stake: 10, commission: 2, mode: "freebet", stake_returned: false },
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
          prices: { back: 1.72, lay: 1.75, stake: 25, commission: 2, mode: "qualifying", stake_returned: false },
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
          prices: { back: 6.5, lay: 6.8, stake: 20, commission: 2, mode: "freebet", stake_returned: false },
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
          prices: { back: 1.85, lay: 1.88, stake: 10, commission: 2, mode: "qualifying", stake_returned: false },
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
      books,
      tasks,
      clubs,
      bets,
      dailyDone,
      deposits,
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
        email_scanner: { enabled: false, configured: false, email: "", host: "imap.gmail.com", port: 993, mailbox: "INBOX", has_password: false, config: { lookback_days: 7, max_messages: 50, keywords: ["free bet", "reload"], filters: { allow_singles: true, allow_accas: true, exclude_bet_builders: true, exclude_non_sports: true }, auto_add_todos: false, delete_after_add: false } },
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

  function buildProfilesPayload() {
    const cur = activeProfile();
    return {
      active_id: cur.id,
      active_name: cur.name,
      items: store.profiles.map(p => ({
        id: p.id,
        name: p.name,
        is_default: Boolean(p.is_default),
        active: p.id === cur.id,
        book_count: p.data.books.length,
        good_count: p.data.books.filter(b => b.value.category === "good").length,
      })),
    };
  }

  function buildDailyBoard() {
    const data = activeData();
    const today = ukDateString(0);
    const items = data.books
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

  function buildSettingsPayload() {
    const s = store.settings;
    const daily = buildDailyBoard();
    const tomorrow = ukDateString(1);
    const nextMonth = monthStartIso(-1).slice(0, 10);
    const api_usage = [
      {
        provider: "propline",
        active: s.provider === "propline",
        period: "daily",
        spent: s.api_spent.propline ?? 14,
        limit: s.api_limits.propline ?? 1000,
        remaining: Math.max(0, (s.api_limits.propline ?? 1000) - (s.api_spent.propline ?? 14)),
        checked_at: store.lastRefreshedAt,
        resets_on: tomorrow,
      },
    ];
    if (s.keys.the_odds_api) {
      api_usage.push({
        provider: "the_odds_api",
        active: s.provider === "the_odds_api",
        period: "monthly",
        spent: s.api_spent.the_odds_api ?? 0,
        limit: s.api_limits.the_odds_api ?? 500,
        remaining: Math.max(0, (s.api_limits.the_odds_api ?? 500) - (s.api_spent.the_odds_api ?? 0)),
        checked_at: store.lastRefreshedAt,
        resets_on: nextMonth,
      });
    }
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
    const day = (now.getUTCDay() + 6) % 7; // Mon=0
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

  function buildEvReport() {
    const data = activeData();
    const s = store.settings.value;
    const rates = {
      qualifying_single: { rate_pct: -(s.ev_qualifying_loss_pct ?? 5.0), sample_size: 8, from_history: true },
      qualifying_acca: { rate_pct: -8.5, sample_size: 0, from_history: false },
      freebet_single_snr: { rate_pct: s.ev_freebet_snr_pct ?? 75.0, sample_size: 6, from_history: true },
      freebet_single_sr: { rate_pct: 94.0, sample_size: 0, from_history: false },
      freebet_acca: { rate_pct: 62.0, sample_size: 0, from_history: false },
    };
    const grouped = new Map();
    for (const row of data.tasks) {
      const key = row.value.offer_group || row.id;
      const list = grouped.get(key) || [];
      list.push(row);
      grouped.set(key, list);
    }
    const offers = [];
    for (const [key, rows] of grouped.entries()) {
      let ev = 0;
      let evaluable = true;
      for (const r of rows) {
        const stake = Number(r.value.stake);
        if (!Number.isFinite(stake) || stake <= 0) { evaluable = false; break; }
        if (r.value.mode === "qualifying") ev += stake * (rates.qualifying_single.rate_pct / 100);
        else if (r.value.mode === "freebet") ev += stake * ((r.value.stake_returned ? rates.freebet_single_sr.rate_pct : rates.freebet_single_snr.rate_pct) / 100);
      }
      offers.push({
        group: key,
        task_ids: rows.map(r => r.id),
        ev: {
          evaluable,
          true_ev: round2Signed(ev),
          profitable: ev >= (s.ev_min_threshold ?? 0),
        },
      });
    }
    return { rates, offers, evaluated_offers: offers.filter(o => o.ev.evaluable).length, removed_tasks: 0, removed_offers: 0 };
  }

  function buildDepositsReport() {
    const data = activeData();
    const exMeta = [
      { id: "smarkets", name: "Smarkets", deposit_url: "https://smarkets.com/" },
      { id: "betfair_ex_uk", name: "Betfair Exchange", deposit_url: "https://www.betfair.com/exchange/plus/" },
      { id: "matchbook", name: "Matchbook", deposit_url: "https://www.matchbook.com/" },
    ];
    const netFor = (kind, id) => data.deposits
      .filter(d => d.venue_kind === kind && d.venue_id === id)
      .reduce((s, d) => s + (d.direction === "withdrawal" ? -d.amount_pence : d.amount_pence), 0);

    const exchanges = exMeta.map(e => {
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
    const bookmakers = data.books.map(b => {
      const bal = b.value.balance ?? 0;
      return {
        id: b.id,
        name: b.value.name,
        balance: b.value.balance,
        balance_pence: pence(bal),
        net_deposited_pence: netFor("bookmaker", b.id),
        deposit_url: b.value.daily_offer?.url || null,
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

    // 6-month breakdown (5 historical months + live current month from settled bets)
    const hist = [
      { monthsAgo: 5, net: 8420, entries: 11 },
      { monthsAgo: 4, net: 11260, entries: 14 },
      { monthsAgo: 3, net: 9640, entries: 12 },
      { monthsAgo: 2, net: 13480, entries: 16 },
      { monthsAgo: 1, net: 12150, entries: 15 },
    ];
    const months = [
      ...hist.map(h => ({ start: monthStartIso(h.monthsAgo), net_pence: h.net, entries: h.entries })),
      { start: monthStartIso(0), net_pence: realised_pence, entries: settled.length },
    ];

    // Linked offers rollup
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
      if (!b.value.settlement || entry.pending_todos > 0) entry.status = "in_progress";
      offerMap.set(g, entry);
    }

    const totalHistoricalPence = hist.reduce((s, h) => s + h.net, 0);
    const totalHistoricalCount = hist.reduce((s, h) => s + h.entries, 0);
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
        this_week: data.bets.length,
        last_7_days: data.bets.length,
        last_30_days: data.bets.length + 14,
        active_days_30d: 11,
        bets_per_week: 5.2,
        last_logged_at: data.bets[0]?.value.logged_at ?? null,
      },
      manual: { realised_pence: 0, open_expected_pence: 0, recent: [] },
    };
  }

  function resolveBookFeed(bookId) {
    const data = activeData();
    const row = data.books.find(b => b.id === bookId);
    if (!row) return { feed: bookId, mappedFrom: null };
    if (row.value.related_to) {
      const target = data.books.find(b => b.id === row.value.related_to);
      if (target) return { feed: target.value.feed || target.id, mappedFrom: target.value.name };
    }
    return { feed: row.value.feed || row.id, mappedFrom: null };
  }

  function scoreMatches(scope) {
    const s = store.settings;
    const provider = s.provider;
    if (provider === "manual") {
      return { provider, feed_linked: true, exchange_linked: true, last_refreshed_at: store.lastRefreshedAt, matches: [] };
    }
    const { feed, mappedFrom } = resolveBookFeed(scope.book || "coral");
    const stake = validStake(Number(scope.stake)) ? Number(scope.stake) : (s.value.stake || 10);
    const mode = scope.mode === "freebet" ? "freebet" : "qualifying";
    const stakeReturned = Boolean(scope.stake_returned);
    const commission = s.value.commission ?? 2;
    const moneyBack = scope.money_back || null;
    const sportLeagues = scope.sport
      ? new Set((s.sports.find(sp => sp.id === scope.sport)?.leagues ?? []).map(l => l.key))
      : null;

    const minBack = scope.filters?.min_back ?? (mode === "qualifying" ? s.value.qualifying_min_odds : s.value.freebet_min_odds);
    const maxBack = scope.filters?.max_back ?? (mode === "qualifying" ? s.value.qualifying_max_odds : s.value.freebet_max_odds);

    const matches = [];
    for (const fx of sampleFixtures) {
      if (scope.league && fx.league !== scope.league) continue;
      if (sportLeagues && !sportLeagues.has(fx.league)) continue;
      for (const out of fx.outcomes) {
        const back = out.backs[feed] ?? out.backs.coral;
        if (!back) continue;
        if (minBack != null && back < minBack) continue;
        if (maxBack != null && back > maxBack) continue;
        const lay = out.lay;
        const prices = { back, lay, stake, commission, mode, stake_returned: stakeReturned };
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
        const status = out.avail >= result.lay_stake ? "ready" : "check_liquidity";
        matches.push({
          fixture: { id: fx.id, league: fx.league, starts_at: fx.starts_at },
          event: fx.event,
          selection: out.selection,
          status,
          prices,
          result,
          money_back: mbResult,
          odds_diff: round2Signed(Math.abs(lay - back)),
          available: out.avail,
          links: null,
        });
      }
    }

    matches.sort((a, b) => (b.result.expected_pence - a.result.expected_pence) || (a.odds_diff - b.odds_diff));
    return {
      provider,
      feed_linked: true,
      exchange_linked: true,
      mapped_from: mappedFrom,
      mapped_exchange: null,
      last_refreshed_at: store.lastRefreshedAt,
      matches: matches.slice(0, s.value.max_matches || 40),
    };
  }

  function searchAccas(req) {
    const s = store.settings;
    const legsNeeded = Math.min(6, Math.max(2, Number(req.legs) || 3));
    const { feed, mappedFrom } = resolveBookFeed(req.book || "coral");
    const minLeg = Number(req.min_leg) || 1.0;
    const maxLegGap = req.max_leg_gap != null ? Number(req.max_leg_gap) : Infinity;
    const minCombined = Number(req.min_combined) || 1.0;
    const maxGap = req.max_gap != null ? Number(req.max_gap) : Infinity;
    const stake = validStake(Number(req.stake)) ? Number(req.stake) : 10;
    const sportLeagues = req.sport
      ? new Set((s.sports.find(sp => sp.id === req.sport)?.leagues ?? []).map(l => l.key))
      : null;

    const perFixture = [];
    for (const fx of sampleFixtures) {
      if (req.league && fx.league !== req.league) continue;
      if (sportLeagues && !sportLeagues.has(fx.league)) continue;
      let best = null;
      for (const out of fx.outcomes) {
        const back = out.backs[feed] ?? out.backs.coral;
        if (!back || back < minLeg) continue;
        const gap = Math.abs(out.lay - back);
        if (gap > maxLegGap) continue;
        if (!best || gap < best.gap) {
          best = { fixture: { id: fx.id, league: fx.league, starts_at: fx.starts_at }, event: fx.event, selection: out.selection, back, lay: out.lay, available: out.avail, gap };
        }
      }
      if (best) perFixture.push(best);
    }

    const accas = [];
    function combine(start, chosen) {
      if (chosen.length === legsNeeded) {
        const back = chosen.reduce((p, l) => p * l.back, 1);
        const lay_product = chosen.reduce((p, l) => p * l.lay, 1);
        const gap = Math.abs(lay_product - back);
        if (back < minCombined || gap > maxGap) return;
        let money_back = null;
        if (req.money_back) {
          const calc = calculateAcca({
            stake,
            commission: s.value.commission ?? 2,
            refund_amount: req.money_back.refund_amount,
            retention_pct: req.money_back.retention_pct,
            legs: chosen.map(l => ({ label: l.selection, back: l.back, lay: l.lay })),
          });
          money_back = {
            lock_in_profit_pence: calc.lock_in_profit_pence,
            no_lay_ev_pence: calc.no_lay_ev_pence,
            p_one_loss_pct: calc.p_one_loss_pct,
            sequential_ok: true,
            legs_plan: calc.legs,
          };
        }
        accas.push({
          back: Math.round(back * 10000) / 10000,
          lay_product: Math.round(lay_product * 10000) / 10000,
          gap: Math.round(gap * 10000) / 10000,
          mapped_from: mappedFrom,
          legs: chosen,
          money_back,
        });
        return;
      }
      for (let i = start; i < perFixture.length && accas.length < 30; i += 1) {
        combine(i + 1, [...chosen, perFixture[i]]);
      }
    }
    combine(0, []);
    accas.sort((a, b) => (req.money_back ? (b.money_back.lock_in_profit_pence - a.money_back.lock_in_profit_pence) : (a.gap - b.gap)));

    return {
      provider: s.provider,
      feed_linked: true,
      exchange_linked: true,
      mapped_from: mappedFrom,
      mapped_exchange: null,
      fixtures: perFixture.length,
      limited: false,
      last_refreshed_at: store.lastRefreshedAt,
      accas: accas.slice(0, 12),
    };
  }

  /* -------------------------------------------------------------------------
   * Virtual `/api/*` Router
   * ------------------------------------------------------------------------- */

  function handleApi(urlStr, method = "GET", body = null) {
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
      return { ok: true };
    }

    // Core workspace bootstrap endpoints
    if (path === "/api/books" && method === "GET") return data.books;
    if (path === "/api/books/directory" && method === "GET") return data.books;
    if (path === "/api/books/availability" && method === "GET") {
      const league = url.searchParams.get("league") || "";
      const books = data.books.map(b => {
        const { feed } = resolveBookFeed(b.id);
        const count = sampleFixtures.filter(fx => (!league || fx.league === league) && fx.outcomes.some(o => o.backs[feed])).length;
        return { book: b.id, feed, fixtures: count };
      });
      return { provider: store.settings.provider, books };
    }
    if (path === "/api/books" && method === "POST") {
      const name = String(body?.name ?? "").trim();
      if (!name) throw new ApiError(400, "Enter a bookmaker name.");
      const id = name.toLowerCase().replace(/[^a-z0-9]+/g, "") || nextId("book");
      const cat = body?.category || "good";
      const row = {
        id,
        value: {
          name, feed: body?.feed || id, category: cat, saved_category: cat,
          related_to: body?.related_to || null, balance: null, free_bet_balance: null,
          balance_updated_at: null, daily_offer: null, welcome_offer: null,
        },
      };
      data.books.push(row);
      saveStore(store);
      return row;
    }
    const bookMatch = path.match(/^\/api\/books\/([^/]+)(?:\/(.+))?$/);
    if (bookMatch) {
      const bookId = decodeURIComponent(bookMatch[1]);
      const sub = bookMatch[2] || "";
      const row = data.books.find(b => b.id === bookId);
      if (!row) throw new ApiError(404, "Bookmaker not found.");

      if (!sub && method === "PUT") {
        row.value.name = body?.name?.trim() || row.value.name;
        if (body?.feed !== undefined) row.value.feed = body.feed;
        if (body?.category) {
          row.value.category = body.category;
          row.value.saved_category = body.category;
        }
        if (body?.related_to !== undefined) row.value.related_to = body.related_to || null;
        saveStore(store);
        return row;
      }
      if (sub === "link" && method === "PUT") {
        row.value.related_to = body?.related_to || null;
        saveStore(store);
        return row;
      }
      if (sub === "balance" && method === "PUT") {
        row.value.balance = body?.balance != null ? Number(body.balance) : null;
        row.value.free_bet_balance = body?.free_bet_balance != null ? Number(body.free_bet_balance) : null;
        row.value.balance_updated_at = new Date().toISOString();
        saveStore(store);
        return row;
      }
      if (sub === "welcome-offer" && method === "PUT") {
        row.value.welcome_offer = body;
        saveStore(store);
        return row;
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
        return row;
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
    if (path === "/api/tasks/batch" && method === "POST") {
      const created = [];
      const group = body?.offer_group || ((Number(body?.qualifying_count || 0) + Number(body?.free_count || 0)) > 1 ? nextId("grp") : null);
      const qCount = Math.min(10, Math.max(0, Number(body?.qualifying_count || 0)));
      const fCount = Math.min(10, Math.max(0, Number(body?.free_count || 0)));
      for (let i = 0; i < qCount; i += 1) {
        const row = {
          id: nextId("task"),
          value: {
            book: body.book,
            title: (body.title || "Qualifying bet") + (qCount > 1 ? " (" + (i + 1) + "/" + qCount + ")" : ""),
            mode: "qualifying",
            format: body.qualifying_format || "single",
            stake: body.qualifying_stake ?? null,
            stake_returned: false,
            offer_group: group,
            offer_label: body.title || null,
            acca: body.qualifying_acca || null,
            plan: { league: body.plan?.league || null, due: body.plan?.due || null, filters: body.plan?.filters || {} },
            offer: body.offer || {},
          },
        };
        data.tasks.unshift(row);
        created.push(row);
      }
      for (let i = 0; i < fCount; i += 1) {
        const row = {
          id: nextId("task"),
          value: {
            book: body.book,
            title: (body.title || "Free bet") + (fCount > 1 ? " (" + (i + 1) + "/" + fCount + ")" : ""),
            mode: "freebet",
            format: body.free_format || "single",
            stake: body.free_stake ?? null,
            stake_returned: Boolean(body.stake_returned),
            offer_group: group,
            offer_label: body.title || null,
            acca: body.free_acca || null,
            plan: { league: body.plan?.league || null, due: body.plan?.due || null, filters: body.plan?.filters || {} },
            offer: body.offer || {},
          },
        };
        data.tasks.unshift(row);
        created.push(row);
      }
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
        data.tasks[idx].value.stake = Number(body?.stake);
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
        for (let i = 0; i < (club.value.qualifying || 0); i += 1) {
          data.tasks.unshift({
            id: nextId("task"),
            value: {
              book: club.value.book,
              title: club.value.title + " — Qualifying " + (i + 1),
              mode: "qualifying",
              format: "single",
              stake: club.value.qualifying_stake ?? 10,
              stake_returned: false,
              club_id: club.id,
              offer_group: grp,
              offer_label: club.value.title,
              plan: { league: club.value.plan?.league || null, due: ukDateString(3), filters: club.value.plan?.filters || {} },
              offer: { expiry: ukDateString(3) },
            },
          });
          added += 1;
        }
        for (let i = 0; i < (club.value.free || 0); i += 1) {
          data.tasks.unshift({
            id: nextId("task"),
            value: {
              book: club.value.book,
              title: club.value.title + " — Free bet " + (i + 1),
              mode: "freebet",
              format: "single",
              stake: club.value.free_stake ?? 5,
              stake_returned: Boolean(club.value.plan?.free_stake_returned),
              club_id: club.id,
              offer_group: grp,
              offer_label: club.value.title,
              plan: { league: club.value.plan?.league || null, due: ukDateString(3), filters: club.value.plan?.filters || {} },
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
        const created = handleApi("/api/tasks/batch", "POST", {
          book: bookId,
          title: body?.title || "Daily offer",
          qualifying_count: body?.qualifying_count || 0,
          qualifying_stake: body?.qualifying_stake,
          free_count: body?.free_count || 0,
          free_stake: body?.free_stake,
          stake_returned: Boolean(body?.stake_returned),
          plan: { filters: { min_back: body?.min_odds ?? null } },
          offer: { note: body?.note || "" },
        });
        let completion = null;
        if (body?.mark_done) {
          completion = { outcome: "won_free_bet", completed_at: new Date().toISOString(), note: body?.title || "" };
          data.dailyDone[bookId] = completion;
          saveStore(store);
        }
        return { added: created.length, completion, skipped_negative_ev: false };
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
      const delta = (dir === "withdrawal" ? -1 : 1) * (amountP / 100);
      let venueName = id;
      if (kind === "exchange") {
        data.exchangeBalances[id] = round2(Math.max(0, (data.exchangeBalances[id] ?? 0) + delta));
        venueName = { smarkets: "Smarkets", betfair_ex_uk: "Betfair Exchange", matchbook: "Matchbook" }[id] || id;
      } else {
        const bk = data.books.find(b => b.id === id);
        if (bk) {
          bk.value.balance = round2(Math.max(0, (bk.value.balance ?? 0) + delta));
          bk.value.balance_updated_at = new Date().toISOString();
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
      };
      data.deposits.unshift(entry);
      saveStore(store);
      return entry;
    }
    const depDel = path.match(/^\/api\/deposits\/([^/]+)$/);
    if (depDel && method === "DELETE") {
      const id = decodeURIComponent(depDel[1]);
      const idx = data.deposits.findIndex(d => d.id === id);
      if (idx !== -1) data.deposits.splice(idx, 1);
      saveStore(store);
      return null;
    }
    const exBal = path.match(/^\/api\/exchanges\/([^/]+)\/balance$/);
    if (exBal && method === "PUT") {
      data.exchangeBalances[decodeURIComponent(exBal[1])] = Number(body?.balance || 0);
      saveStore(store);
      return { ok: true };
    }

    // Calculators
    if (path === "/api/calculate" && method === "POST") return calculateCore(body);
    if (path === "/api/calculators" && method === "POST") return evaluateCalculator(body);

    // Matches & Accas
    if (path === "/api/matches" && method === "POST") return scoreMatches(body || {});
    if (path === "/api/matches/select" && method === "POST") {
      const board = scoreMatches(body?.scope || {});
      const found = board.matches.find(m => m.fixture.id === body?.event_id && m.selection === body?.selection) || board.matches[0];
      if (!found) throw new ApiError(404, "Selected match not found in saved demo odds.");
      return found;
    }
    if (path === "/api/matches/refresh" && method === "POST") {
      const id = nextId("ref");
      store.pendingRefreshes[id] = body || {};
      return {
        id,
        provider: store.settings.provider,
        estimated_cost: 1,
        remaining: Math.max(0, (store.settings.api_limits.propline ?? 1000) - (store.settings.api_spent.propline ?? 14)),
        note: "Demo mode: simulates a 1-credit refresh locally with 0 real network requests.",
      };
    }
    if (path === "/api/matches/refresh/confirm" && method === "POST") {
      const scope = store.pendingRefreshes[body?.id] || {};
      delete store.pendingRefreshes[body?.id];
      store.settings.api_spent.propline = (store.settings.api_spent.propline ?? 14) + 1;
      store.lastRefreshedAt = new Date().toISOString();
      saveStore(store);
      return scoreMatches(scope);
    }
    if (path === "/api/matches/refresh/live" && method === "POST") {
      store.lastRefreshedAt = new Date().toISOString();
      return scoreMatches(body || {});
    }
    if (path === "/api/accas" && method === "POST") return searchAccas(body || {});

    // Ledger & Bets
    if (path === "/api/ledger" && method === "GET") return buildLedgerReport();
    if (path === "/api/bets" && method === "POST") {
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
        id: nextId("bet"),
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
      return { id: row.id, auto_settled: autoLog };
    }
    if (path === "/api/bets/acca" && method === "POST") {
      const legs = body.legs || [];
      const back = legs.reduce((p, l) => p * l.back, 1);
      const stake = Number(body.scope?.stake || 10);
      if (body.scope?.task_id) {
        const tIdx = data.tasks.findIndex(t => t.id === body.scope.task_id);
        if (tIdx !== -1) data.tasks.splice(tIdx, 1);
      }
      const row = {
        id: nextId("bet"),
        value: {
          book: body.scope?.book || "",
          exchange: body.exchange || store.settings.value.exchange,
          event: legs.length + "-fold Accumulator",
          selection: legs.map(l => l.selection).join(" · "),
          mode: "qualifying",
          logged_at: new Date().toISOString(),
          prices: null,
          acca: { back, stake_pence: pence(stake), stake_returned: false, legs },
          expected_pence: null,
          settlement: null,
          withdrawals: [],
        },
      };
      data.bets.unshift(row);
      saveStore(store);
      return { id: row.id, auto_settled: false };
    }
    const betSettle = path.match(/^\/api\/bets\/([^/]+)\/settlement$/);
    if (betSettle && method === "PUT") {
      const id = decodeURIComponent(betSettle[1]);
      const bet = data.bets.find(b => b.id === id);
      if (!bet) throw new ApiError(404, "Bet not found.");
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
      return bet;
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
      return { ok: true };
    }

    // Settings, Theme, Sports, Maintenance
    if (path === "/api/settings" && method === "GET") return buildSettingsPayload();
    if (path === "/api/settings" && method === "PUT") {
      if (body?.provider) store.settings.provider = body.provider;
      if (body?.value) store.settings.value = { ...store.settings.value, ...body.value };
      saveStore(store);
      return buildSettingsPayload();
    }
    if (path === "/api/settings/provider" && method === "PUT") {
      if (body?.provider) store.settings.provider = body.provider;
      saveStore(store);
      return buildSettingsPayload();
    }
    if (path === "/api/settings/matched-exchange" && method === "PUT") {
      store.settings.value.matched_exchange = body?.matched_exchange || null;
      saveStore(store);
      return buildSettingsPayload();
    }
    if (path === "/api/settings/auto-refresh" && method === "PUT") {
      store.settings.value.auto_refresh_enabled = Boolean(body?.enabled);
      saveStore(store);
      return { enabled: store.settings.value.auto_refresh_enabled };
    }
    if (path === "/api/settings/api-limits" && method === "PUT") {
      store.settings.api_limits = { ...store.settings.api_limits, ...body };
      saveStore(store);
      return store.settings.api_limits;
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
      store.settings.keys[prov] = method === "PUT";
      saveStore(store);
      return { ok: true };
    }
    if (path === "/api/settings/sports" && method === "PUT") {
      store.settings.sports = body?.sports || defaultSports();
      saveStore(store);
      return store.settings.sports;
    }
    if (path === "/api/settings/sports/reset" && method === "POST") {
      store.settings.sports = defaultSports();
      saveStore(store);
      return store.settings.sports;
    }
    if (path === "/api/settings/theme" && method === "PUT") {
      store.settings.theme = { ...defaultTheme(), ...body };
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
      store.maintenance.config = { ...store.maintenance.config, ...body };
      saveStore(store);
      return store.maintenance;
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

    // Gmail / Email scanner stubs
    if (path === "/api/gmail" && method === "GET") return { ...store.settings.email_scanner, offers: [] };
    if (path === "/api/gmail/enabled" && method === "PUT") {
      store.settings.email_scanner.enabled = Boolean(body?.enabled);
      saveStore(store);
      return store.settings.email_scanner;
    }
    if (path.startsWith("/api/gmail/")) {
      return { ok: true, offers: [], message: "Email scanning is disabled in the browser demo." };
    }

    // Data Export
    if (path === "/api/data/export" && method === "GET") {
      return { schema: "dockodds.export.v1", exported_at: new Date().toISOString(), ...activeData(), settings: store.settings.value };
    }

    throw new ApiError(404, "Endpoint not implemented in browser demo: " + method + " " + path);
  }

  /* -------------------------------------------------------------------------
   * Patch window.fetch in browser & mount subtle top demo banner
   * ------------------------------------------------------------------------- */

  if (typeof window !== "undefined") {
    const nativeFetch = window.fetch ? window.fetch.bind(window) : null;
    window.fetch = async function patchedFetch(input, init = {}) {
      const url = typeof input === "string" ? input : input?.url || "";
      if (url.startsWith("/api/")) {
        const method = (init.method || "GET").toUpperCase();
        let body = null;
        if (init.body != null && typeof init.body === "string" && init.body.trim().startsWith("{")) {
          try { body = JSON.parse(init.body); } catch { body = null; }
        }
        try {
          const result = handleApi(url, method, body);
          if (result === null) {
            return new Response(null, { status: 204 });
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

      if (!inFrame) {
        const backLink = document.createElement("a");
        backLink.href = "../";
        backLink.textContent = "← Back to dockodds.co.uk";
        backLink.style.cssText = "color:#c7f3df;text-decoration:none;font-weight:640;padding:.2rem .45rem;";
        right.append(backLink);
      }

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

    // Default to Odds Search if no hash was given (great first impression!)
    if (!window.location.hash) {
      window.location.hash = "#matches";
    }

    // Listen for parent landing-page navigation messages (quick-jump toolbar)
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

    // Notify parent frame whenever the active page changes so the toolbar URL bar stays in sync
    function notifyParentHash() {
      if (window.self !== window.top && window.parent) {
        try {
          window.parent.postMessage({ type: "dockodds-demo-hash", hash: window.location.hash || "#matches" }, window.location.origin);
        } catch {}
      }
    }
    window.addEventListener("hashchange", notifyParentHash);

    // Auto-select Coral & run initial saved-odds search on first load so Odds Search isn't blank
    let autoSeedDone = false;
    function autoSeedInitialMatches() {
      if (autoSeedDone) return;
      const ws = document.getElementById("workspace");
      const bookSel = document.getElementById("match-book");
      const compareBtn = document.getElementById("compare");
      if (!ws || ws.hidden || !bookSel || !compareBtn) return;
      if (bookSel.options.length <= 1) return;
      autoSeedDone = true;
      notifyParentHash();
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

    const bootObserver = new MutationObserver(autoSeedInitialMatches);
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
    };
  }
})();
