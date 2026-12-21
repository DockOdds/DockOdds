import {
  $, amountClass, api, badge, button, copyText, element, money, notice, signedMoney,
} from "./ui.js";

const CALCULATORS = [
  { id: "standard", label: "Standard (Underlay/Overlay)", desc: "Qualifying, Free Bet SNR/SR with Standard, Underlay, Overlay, or custom lay stake." },
  { id: "money_back", label: "Money Back", desc: "Risk-free refunds if your bet loses, or conditional refunds (2nd to fav, bore draw)." },
  { id: "acca", label: "Acca Catcher", desc: "Sequential lay-as-you-go, Lock-In Acca Insurance (1-leg-loss refund), and No-Lay EV." },
  { id: "early_payout", label: "Early Payout (2UP)", desc: "Qualifying hedge plus mid-match exchange back stake to lock in profit at 2 goals up." },
  { id: "each_way", label: "Each Way / Extra Place", desc: "Win + place lay stakes, qualifying cost, Extra Place jackpot profit, and implied odds." },
  { id: "dutching", label: "Dutching", desc: "Split stakes across 2–6 outcomes at bookmakers — supports Free Bet SNR dutching without an exchange." },
  { id: "partial_lay", label: "Partial Lay", desc: "Recalculate the exact remaining lay stake at new odds when your first lay only partially matched." },
  { id: "rule4", label: "Rule 4", desc: "Adjust bookmaker back odds and lay stake after a horse racing non-runner deduction (5p–90p)." },
  { id: "odds_boost", label: "Odds Boost", desc: "Compare Equal Profit, Profit on Bookie, and Profit on Exchange hedges for price boosts." },
  { id: "rollover", label: "Bonus Rollover", desc: "Evaluate wagering requirements, conservative EV, bust-out EV, and break-even qualifying loss %." },
];

export function setupCalculators() {
  let active = "standard";
  let defaults = { stake: 10, commission: 2, retentionPct: 75, qualLossPct: 4 };
  let evLoaded = false;
  let timer = null;
  let seq = 0;

  let accaLegs = [
    { label: "Leg 1", back: 1.5, lay: 1.52 },
    { label: "Leg 2", back: 1.6, lay: 1.62 },
    { label: "Leg 3", back: 1.7, lay: 1.73 },
    { label: "Leg 4", back: 1.8, lay: 1.84 },
  ];

  let dutchOutcomes = [
    { label: "Outcome 1", odds: 2.1, commission: 0 },
    { label: "Outcome 2", odds: 2.05, commission: 0 },
  ];

  function buildTabs() {
    const nav = $("calc-tabs");
    if (!nav) return;
    nav.replaceChildren(...CALCULATORS.map(item => {
      const btn = button(item.label, () => selectTab(item.id), "chip");
      btn.dataset.calc = item.id;
      btn.setAttribute("aria-pressed", String(item.id === active));
      return btn;
    }));
  }

  function selectTab(id, { compute = true } = {}) {
    if (!CALCULATORS.some(item => item.id === id)) return;
    active = id;
    for (const btn of $("calc-tabs").querySelectorAll("button[data-calc]")) {
      btn.setAttribute("aria-pressed", String(btn.dataset.calc === active));
    }
    for (const panel of $("calc-forms").querySelectorAll("[data-calc-panel]")) {
      panel.hidden = panel.dataset.calcPanel !== active;
    }
    const meta = CALCULATORS.find(item => item.id === active);
    $("calc-active-title").textContent = meta?.label ?? "Calculator";
    $("calc-active-desc").textContent = meta?.desc ?? "";
    notice("calc-suite-status");
    if (compute) scheduleCompute(true);
  }

  function configure(workspace) {
    const val = workspace?.settings?.value;
    if (val) {
      defaults.commission = Number.isFinite(val.commission) ? val.commission : 2;
      defaults.stake = Number.isFinite(val.stake) ? val.stake : 10;
      if (Number.isFinite(val.ev_freebet_snr_pct)) {
        defaults.retentionPct = val.ev_freebet_snr_pct;
      }
      if (Number.isFinite(val.ev_qualifying_loss_pct)) {
        defaults.qualLossPct = val.ev_qualifying_loss_pct;
      }
    }
    syncDefaultInputs(false);
    if (!evLoaded) {
      evLoaded = true;
      api("/api/tasks/ev").then(data => {
        const snr = data?.rates?.freebet_single_snr?.rate_pct;
        const ql = data?.rates?.qualifying_single?.rate_pct;
        if (Number.isFinite(snr) && snr > 0 && snr <= 100) {
          defaults.retentionPct = Math.round(snr * 10) / 10;
        }
        if (Number.isFinite(ql) && ql < 0) {
          defaults.qualLossPct = Math.round(Math.abs(ql) * 10) / 10;
        }
        syncDefaultInputs(false);
      }).catch(() => {});
    }
  }

  function syncDefaultInputs(force) {
    const commIds = [
      "cs-std-comm", "cs-mb-comm", "cs-acca-comm", "cs-ep-comm", "cs-ep-co-comm",
      "cs-ew-comm", "cs-pl-comm", "cs-r4-comm", "cs-ob-comm",
    ];
    for (const id of commIds) {
      const el = $(id);
      if (el && (force || !el.dataset.touched)) el.value = String(defaults.commission);
    }
    const stakeIds = [
      "cs-std-stake", "cs-mb-stake", "cs-mb-refund", "cs-acca-stake", "cs-acca-refund",
      "cs-ep-stake", "cs-ew-stake", "cs-pl-stake", "cs-r4-stake", "cs-ob-stake",
    ];
    for (const id of stakeIds) {
      const el = $(id);
      if (el && (force || !el.dataset.touched)) el.value = String(defaults.stake);
    }
    for (const id of ["cs-mb-retention", "cs-acca-retention"]) {
      const el = $(id);
      if (el && (force || !el.dataset.touched)) el.value = String(defaults.retentionPct);
    }
    const qlEl = $("cs-roll-ql");
    if (qlEl && (force || !qlEl.dataset.touched)) qlEl.value = String(defaults.qualLossPct);
  }

  function num(id) {
    const el = $(id);
    if (!el || el.value === "") return null;
    const v = el.valueAsNumber;
    return Number.isFinite(v) ? v : null;
  }

  function renderAccaLegInputs() {
    const host = $("cs-acca-legs");
    host.replaceChildren(...accaLegs.map((leg, idx) => {
      const row = element("div", null, "calc-dynamic-row");
      const labelInput = element("input");
      labelInput.type = "text";
      labelInput.maxLength = 80;
      labelInput.placeholder = "Leg " + (idx + 1);
      labelInput.value = leg.label ?? "";
      labelInput.addEventListener("input", () => {
        accaLegs[idx].label = labelInput.value;
        scheduleCompute();
      });

      const backInput = element("input");
      backInput.type = "number";
      backInput.min = "1.0001";
      backInput.max = "10000";
      backInput.step = "any";
      backInput.placeholder = "Back";
      backInput.value = leg.back ?? "";
      backInput.addEventListener("input", () => {
        accaLegs[idx].back = backInput.valueAsNumber;
        scheduleCompute();
      });

      const layInput = element("input");
      layInput.type = "number";
      layInput.min = "1.0001";
      layInput.max = "10000";
      layInput.step = "any";
      layInput.placeholder = "Lay";
      layInput.value = leg.lay ?? "";
      layInput.addEventListener("input", () => {
        accaLegs[idx].lay = layInput.valueAsNumber;
        scheduleCompute();
      });

      const remove = button("×", () => {
        if (accaLegs.length <= 2) return;
        accaLegs.splice(idx, 1);
        renderAccaLegInputs();
        scheduleCompute(true);
      }, "small");
      remove.disabled = accaLegs.length <= 2;
      remove.setAttribute("aria-label", "Remove leg " + (idx + 1));

      row.append(
        wrapField("Selection", labelInput),
        wrapField("Back", backInput),
        wrapField("Lay", layInput),
        remove,
      );
      return row;
    }));
    $("cs-acca-add-leg").disabled = accaLegs.length >= 10;
  }

  function renderDutchInputs() {
    const host = $("cs-dutch-outcomes");
    const isSnr = $("cs-dutch-snr").checked;
    host.replaceChildren(...dutchOutcomes.map((item, idx) => {
      const row = element("div", null, "calc-dynamic-row");
      const labelInput = element("input");
      labelInput.type = "text";
      labelInput.maxLength = 80;
      labelInput.placeholder = idx === 0 && isSnr ? "Free bet outcome" : "Outcome " + (idx + 1);
      labelInput.value = item.label ?? "";
      labelInput.addEventListener("input", () => {
        dutchOutcomes[idx].label = labelInput.value;
        scheduleCompute();
      });

      const oddsInput = element("input");
      oddsInput.type = "number";
      oddsInput.min = "1.0001";
      oddsInput.max = "10000";
      oddsInput.step = "any";
      oddsInput.placeholder = "Odds";
      oddsInput.value = item.odds ?? "";
      oddsInput.addEventListener("input", () => {
        dutchOutcomes[idx].odds = oddsInput.valueAsNumber;
        scheduleCompute();
      });

      const commInput = element("input");
      commInput.type = "number";
      commInput.min = "0";
      commInput.max = "99.99";
      commInput.step = "any";
      commInput.placeholder = "Comm %";
      commInput.value = item.commission ?? 0;
      commInput.addEventListener("input", () => {
        dutchOutcomes[idx].commission = Number.isFinite(commInput.valueAsNumber) ? commInput.valueAsNumber : 0;
        scheduleCompute();
      });

      const remove = button("×", () => {
        if (dutchOutcomes.length <= 2) return;
        dutchOutcomes.splice(idx, 1);
        renderDutchInputs();
        scheduleCompute(true);
      }, "small");
      remove.disabled = dutchOutcomes.length <= 2;
      remove.setAttribute("aria-label", "Remove outcome " + (idx + 1));

      row.append(
        wrapField(idx === 0 && isSnr ? "Free bet leg" : "Outcome " + (idx + 1), labelInput),
        wrapField("Decimal odds", oddsInput),
        wrapField("Comm (%)", commInput),
        remove,
      );
      return row;
    }));
    $("cs-dutch-add").disabled = dutchOutcomes.length >= 6;
  }

  function wrapField(labelText, input) {
    const label = element("label");
    label.append(labelText, input);
    return label;
  }

  function buildApiRequest() {
    switch (active) {
      case "standard": {
        const back = num("cs-std-back");
        const lay = num("cs-std-lay");
        const stake = num("cs-std-stake");
        const commission = num("cs-std-comm");
        if (back == null || lay == null || stake == null || commission == null) return null;
        return {
          calculator: "standard",
          back,
          lay,
          stake,
          commission,
          kind: $("cs-std-kind").value,
          lay_mode: $("cs-std-mode").value,
          custom_lay_stake: $("cs-std-mode").value === "custom" ? num("cs-std-custom") : null,
        };
      }
      case "money_back": {
        const back = num("cs-mb-back");
        const lay = num("cs-mb-lay");
        const stake = num("cs-mb-stake");
        const commission = num("cs-mb-comm");
        const refund_amount = num("cs-mb-refund");
        const retention_pct = num("cs-mb-retention");
        const trigger_probability_pct = num("cs-mb-trigger");
        if (back == null || lay == null || stake == null || commission == null || refund_amount == null || retention_pct == null) return null;
        return {
          calculator: "money_back",
          back,
          lay,
          stake,
          commission,
          refund_amount,
          retention_pct,
          trigger_probability_pct,
          underlay: $("cs-mb-underlay").checked,
        };
      }
      case "acca": {
        const stake = num("cs-acca-stake");
        const commission = num("cs-acca-comm");
        const refund_amount = num("cs-acca-refund") ?? 0;
        const retention_pct = num("cs-acca-retention") ?? 75;
        if (stake == null || commission == null || accaLegs.length < 2) return null;
        if (accaLegs.some(l => !Number.isFinite(l.back) || !Number.isFinite(l.lay))) return null;
        return {
          calculator: "acca",
          stake,
          commission,
          refund_amount,
          retention_pct,
          legs: accaLegs.map(l => ({ label: l.label || null, back: l.back, lay: l.lay })),
        };
      }
      case "early_payout": {
        const back = num("cs-ep-back");
        const lay = num("cs-ep-lay");
        const stake = num("cs-ep-stake");
        const commission = num("cs-ep-comm");
        const cashout_back_odds = num("cs-ep-co-back");
        const cashout_commission = num("cs-ep-co-comm");
        const custom_lay_stake = num("cs-ep-custom-lay");
        if (back == null || lay == null || stake == null || commission == null || cashout_back_odds == null) return null;
        return {
          calculator: "early_payout",
          back,
          lay,
          stake,
          commission,
          cashout_back_odds,
          cashout_commission,
          custom_lay_stake,
        };
      }
      case "each_way": {
        const stake = num("cs-ew-stake");
        const win_back = num("cs-ew-win-back");
        const place_fraction_den = Number($("cs-ew-fraction").value);
        const win_lay = num("cs-ew-win-lay");
        const place_lay = num("cs-ew-place-lay");
        const commission = num("cs-ew-comm");
        if (stake == null || win_back == null || win_lay == null || place_lay == null || commission == null) return null;
        return {
          calculator: "each_way",
          stake,
          win_back,
          place_fraction_den,
          win_lay,
          place_lay,
          commission,
        };
      }
      case "dutching": {
        const stake = num("cs-dutch-stake");
        if (stake == null || dutchOutcomes.length < 2) return null;
        if (dutchOutcomes.some(o => !Number.isFinite(o.odds))) return null;
        return {
          calculator: "dutching",
          stake,
          mode: $("cs-dutch-mode").value,
          first_is_freebet_snr: $("cs-dutch-snr").checked,
          outcomes: dutchOutcomes.map(o => ({
            label: o.label || null,
            odds: o.odds,
            commission: Number.isFinite(o.commission) ? o.commission : 0,
          })),
        };
      }
      case "partial_lay": {
        const back = num("cs-pl-back");
        const stake = num("cs-pl-stake");
        const matched_lay_stake = num("cs-pl-matched-stake");
        const matched_lay_odds = num("cs-pl-matched-odds");
        const new_lay_odds = num("cs-pl-new-odds");
        const commission = num("cs-pl-comm");
        if (back == null || stake == null || matched_lay_stake == null || matched_lay_odds == null || new_lay_odds == null || commission == null) return null;
        return {
          calculator: "partial_lay",
          back,
          stake,
          matched_lay_stake,
          matched_lay_odds,
          new_lay_odds,
          commission,
          kind: $("cs-pl-kind").value,
        };
      }
      case "rule4": {
        const back = num("cs-r4-back");
        const lay = num("cs-r4-lay");
        const stake = num("cs-r4-stake");
        const commission = num("cs-r4-comm");
        const deduction_p = num("cs-r4-deduction");
        const existing_lay_stake = num("cs-r4-existing-lay");
        if (back == null || lay == null || stake == null || commission == null || deduction_p == null) return null;
        return {
          calculator: "rule4",
          back,
          lay,
          stake,
          commission,
          deduction_p,
          kind: $("cs-r4-kind").value,
          existing_lay_stake,
        };
      }
      case "odds_boost": {
        const boosted_back = num("cs-ob-boost");
        const normal_back = num("cs-ob-normal");
        const lay = num("cs-ob-lay");
        const stake = num("cs-ob-stake");
        const commission = num("cs-ob-comm");
        if (boosted_back == null || lay == null || stake == null || commission == null) return null;
        return {
          calculator: "odds_boost",
          boosted_back,
          normal_back,
          lay,
          stake,
          commission,
        };
      }
      case "rollover": {
        const deposit = num("cs-roll-deposit") ?? 0;
        const bonus = num("cs-roll-bonus");
        const wagering_multiplier = num("cs-roll-mult");
        const qualifying_loss_pct = num("cs-roll-ql");
        const avg_odds = num("cs-roll-odds") ?? 3.0;
        if (bonus == null || wagering_multiplier == null || qualifying_loss_pct == null) return null;
        return {
          calculator: "rollover",
          deposit,
          bonus,
          wagering_multiplier,
          applies_to_deposit_and_bonus: $("cs-roll-both").checked,
          qualifying_loss_pct,
          avg_odds,
        };
      }
      default:
        return null;
    }
  }

  function scheduleCompute(immediate = false) {
    window.clearTimeout(timer);
    if (immediate) {
      computeNow();
    } else {
      timer = window.setTimeout(computeNow, 110);
    }
  }

  async function computeNow() {
    const body = buildApiRequest();
    const out = $("calc-suite-output");
    if (!body) {
      notice("calc-suite-status");
      out.replaceChildren(element("p", "Enter valid numbers above to see live calculations.", "muted"));
      return;
    }
    const ticket = ++seq;
    try {
      const result = await api("/api/calculators", "POST", body);
      if (ticket !== seq) return;
      notice("calc-suite-status");
      renderResult(result);
    } catch (err) {
      if (ticket !== seq) return;
      notice("calc-suite-status", err.message, true);
      out.replaceChildren();
    }
  }

  function copyCard(labelText, amountValue, copyValue, subtext = null) {
    const card = element("div", null, "calc-metric");
    const head = element("div", null, "calc-metric-head");
    head.append(element("span", labelText, "label"));
    if (copyValue != null) {
      const btn = button("Copy", () => copyText(String(copyValue), btn), "calc-copy");
      btn.setAttribute("aria-label", "Copy " + labelText);
      head.append(btn);
    }
    card.append(head, element("strong", amountValue));
    if (subtext) card.append(element("small", subtext, "muted"));
    return card;
  }

  function outcomeCell(labelText, amount, suffix = "") {
    const cell = element("div", null, "calc-outcome");
    const text = suffix ? signedMoney(amount) + " " + suffix : signedMoney(amount);
    cell.append(
      element("span", labelText, "muted"),
      element("strong", text, amountClass(amount)),
    );
    return cell;
  }

  function renderResult(res) {
    const out = $("calc-suite-output");
    out.replaceChildren();
    const kind = res.calculator;

    if (kind === "standard") {
      const a = res.active;
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Lay stake", money(a.lay_stake), a.lay_stake.toFixed(2)),
        copyCard("Lay liability", money(a.liability), null, "Cash needed: " + money(a.cash)),
      );
      const outcomes = element("div", null, "calc-outcomes");
      outcomes.append(
        outcomeCell("Back wins", a.win),
        outcomeCell("Lay wins", a.lose),
      );
      const table = element("div", null, "calc-compare-grid");
      for (const [name, opt] of [["Standard", res.standard], ["Underlay", res.underlay], ["Overlay", res.overlay]]) {
        const row = element("div", null, "calc-compare-card");
        const head = element("div", null, "calc-metric-head");
        const cpy = button("Copy " + money(opt.lay_stake), () => copyText(opt.lay_stake.toFixed(2), cpy), "calc-copy");
        head.append(element("strong", name), cpy);
        row.append(
          head,
          element("span", "Back wins: " + signedMoney(opt.win) + " · Lay wins: " + signedMoney(opt.lose), "muted small"),
        );
        table.append(row);
      }
      const meta = element("div", null, "calc-meta");
      const ratingLabel = $("cs-std-kind").value === "qualifying" ? "Match rating" : "Free bet retention";
      meta.append(
        element("span", ratingLabel + ": " + res.rating_pct.toFixed(2) + "%", "amount"),
        element("strong", "Min " + signedMoney(a.expected_pence / 100), amountClass(a.expected_pence)),
      );
      out.append(hero, outcomes, meta, table);
      return;
    }

    if (kind === "money_back") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Lay stake", money(res.lay_stake), res.lay_stake.toFixed(2)),
        copyCard("Lay liability", money(res.liability), null, "Refund value: " + money(res.refund_value)),
      );
      const outcomes = element("div", null, "calc-outcomes");
      outcomes.append(
        outcomeCell("Back wins", res.win),
        outcomeCell("Back loses + refund", res.lose_with_refund),
      );
      if (res.is_conditional) {
        outcomes.append(outcomeCell("Back loses (no refund)", res.lose_no_refund));
      }
      const meta = element("div", null, "calc-meta");
      const summaryLabel = res.is_conditional
        ? "Expected Value (" + res.trigger_probability_pct + "% trigger)"
        : "Guaranteed profit";
      meta.append(
        element("span", "Cash needed: " + money(res.cash), "amount"),
        element("strong", summaryLabel + ": " + signedMoney(res.expected_pence / 100), amountClass(res.expected_pence)),
      );
      out.append(hero, outcomes, meta);
      return;
    }

    if (kind === "acca") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard(
          "Lock-in profit (sequential)",
          signedMoney(res.lock_in_profit_pence / 100),
          null,
          "Combined back " + res.combined_back.toFixed(2) + " · Lay product " + res.lay_product.toFixed(2),
        ),
        copyCard(
          "No-lay EV",
          signedMoney(res.no_lay_ev_pence / 100),
          null,
          "All win " + res.p_all_win_pct.toFixed(1) + "% · 1 loss " + res.p_one_loss_pct.toFixed(1) + "%",
        ),
      );
      const meta = element("div", null, "calc-meta");
      meta.append(
        element("span", "Refund value: " + money(res.refund_value) + " · Plain seq: " + signedMoney(res.standard_seq_profit_pence / 100), "muted small"),
        badge(res.lock_in_profit_pence >= 0 ? "Positive lock-in" : "Negative lock-in", res.lock_in_profit_pence >= 0 ? "good" : "bad"),
      );
      const list = element("div", null, "calc-plan-list");
      for (const leg of res.legs) {
        const item = element("div", null, "calc-plan-row");
        const left = element("div");
        left.append(
          element("strong", leg.label),
          element("span", "Back " + leg.back.toFixed(2) + " / Lay " + leg.lay.toFixed(2), "muted small"),
        );
        const right = element("div", null, "calc-plan-actions");
        const c0 = button("0 losses: Lay " + money(leg.lay_if_0_losses), () => copyText(leg.lay_if_0_losses.toFixed(2), c0), "calc-copy");
        right.append(c0);
        if (leg.lay_if_1_loss > 0) {
          const c1 = button("1 loss: Lay " + money(leg.lay_if_1_loss), () => copyText(leg.lay_if_1_loss.toFixed(2), c1), "calc-copy");
          right.append(c1);
        }
        item.append(left, right);
        list.append(item);
      }
      out.append(hero, meta, list);
      return;
    }

    if (kind === "early_payout") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Initial lay stake", money(res.init_lay_stake), res.init_lay_stake.toFixed(2), "Liability " + money(res.init_liability) + " · QL " + signedMoney(res.qualifying_loss)),
        copyCard("2UP Cash-out BACK stake", money(res.cashout_back_stake), res.cashout_back_stake.toFixed(2), "Place BACK bet on exchange once 2UP triggers"),
      );
      const outcomes = element("div", null, "calc-outcomes");
      outcomes.append(
        outcomeCell("Locked (Team wins)", res.locked_profit_win),
        outcomeCell("Locked (Comeback)", res.locked_profit_comeback),
        outcomeCell("No cash-out jackpot (Full turnaround)", res.full_turnaround_profit),
      );
      const meta = element("div", null, "calc-meta");
      meta.append(
        element("span", "Guaranteed 2UP locked profit", "muted"),
        element("strong", signedMoney(res.guaranteed_locked_profit), amountClass(res.guaranteed_locked_profit)),
      );
      out.append(hero, outcomes, meta);
      return;
    }

    if (kind === "each_way") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Win lay stake", money(res.win_lay_stake), res.win_lay_stake.toFixed(2), "Liability " + money(res.win_liability)),
        copyCard("Place lay stake", money(res.place_lay_stake), res.place_lay_stake.toFixed(2), "Place back " + res.place_back.toFixed(2) + " · Liab " + money(res.place_liability)),
      );
      const outcomes = element("div", null, "calc-outcomes");
      outcomes.append(
        outcomeCell("Wins", res.profit_win),
        outcomeCell("Places", res.profit_place),
        outcomeCell("Loses", res.profit_lose),
        outcomeCell("EXTRA PLACE HIT", res.profit_extra_place),
      );
      const meta = element("div", null, "calc-meta");
      meta.append(
        element("span", "Total stake " + money(res.total_stake) + " · Total liability " + money(res.total_liability), "muted small"),
        element("strong", "QL " + signedMoney(res.qualifying_loss) + (res.implied_odds > 0 ? " · Implied " + res.implied_odds.toFixed(1) + "/1" : ""), amountClass(res.qualifying_loss)),
      );
      out.append(hero, outcomes, meta);
      return;
    }

    if (kind === "dutching") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Guaranteed profit", signedMoney(res.guaranteed_profit), null, "Market overround " + res.overround_pct.toFixed(2) + "%"),
        copyCard("Total cash outlay", money(res.total_cash_outlay), null, res.outcomes.length + " outcomes covered"),
      );
      const list = element("div", null, "calc-plan-list");
      for (const row of res.outcomes) {
        const item = element("div", null, "calc-plan-row");
        const left = element("div");
        left.append(
          element("strong", row.label + " @ " + row.odds.toFixed(2)),
          element("span", "Return " + money(row.return_amount) + " · Profit " + signedMoney(row.profit), amountClass(row.profit)),
        );
        const cpy = button("Stake " + money(row.stake), () => copyText(row.stake.toFixed(2), cpy), "calc-copy");
        item.append(left, cpy);
        list.append(item);
      }
      out.append(hero, list);
      return;
    }

    if (kind === "partial_lay") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Remaining lay stake", money(res.remaining_lay_stake), res.remaining_lay_stake.toFixed(2), "New liability " + money(res.remaining_liability)),
        copyCard("Total exchange liability", money(res.total_liability), null, "Already matched liab " + money(res.matched_liability)),
      );
      const outcomes = element("div", null, "calc-outcomes");
      outcomes.append(outcomeCell("Back wins", res.win), outcomeCell("Lay wins", res.lose));
      out.append(hero, outcomes);
      return;
    }

    if (kind === "rule4") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Adjusted back odds", res.adjusted_back.toFixed(3), null, "After " + res.deduction_p + "p Rule 4 deduction"),
        copyCard("Recommended lay stake", money(res.recommended_lay_stake), res.recommended_lay_stake.toFixed(2), "Liability " + money(res.recommended_liability)),
      );
      const outcomes = element("div", null, "calc-outcomes");
      outcomes.append(outcomeCell("New Back wins", res.win), outcomeCell("New Lay wins", res.lose));
      if (res.existing_win != null && res.existing_lose != null) {
        outcomes.append(
          outcomeCell("Existing lay (Back wins)", res.existing_win),
          outcomeCell("Existing lay (Lay wins)", res.existing_lose),
        );
      }
      out.append(hero, outcomes);
      return;
    }

    if (kind === "odds_boost") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Equal-profit lay stake", money(res.equal_profit.lay_stake), res.equal_profit.lay_stake.toFixed(2), "Liability " + money(res.equal_profit.liability)),
        copyCard(
          "Guaranteed boost profit",
          signedMoney(res.equal_profit.expected_pence / 100),
          null,
          res.extra_profit_vs_normal != null ? "Boost adds " + signedMoney(res.extra_profit_vs_normal) + " vs normal odds" : "Arb locked across both outcomes",
        ),
      );
      const table = element("div", null, "calc-compare-grid");
      for (const [name, opt] of [
        ["Equal profit", res.equal_profit],
        ["All profit on Bookie", res.profit_on_bookie],
        ["All profit on Exchange", res.profit_on_exchange],
      ]) {
        const row = element("div", null, "calc-compare-card");
        const head = element("div", null, "calc-metric-head");
        const cpy = button("Copy " + money(opt.lay_stake), () => copyText(opt.lay_stake.toFixed(2), cpy), "calc-copy");
        head.append(element("strong", name), cpy);
        row.append(
          head,
          element("span", "Back wins: " + signedMoney(opt.win) + " · Lay wins: " + signedMoney(opt.lose), "muted small"),
        );
        table.append(row);
      }
      out.append(hero, table);
      return;
    }

    if (kind === "rollover") {
      const hero = element("div", null, "calc-hero");
      hero.append(
        copyCard("Conservative EV (full wagering)", signedMoney(res.conservative_ev), null, "Turnover " + money(res.total_wagering) + " · Est. cost " + money(res.full_rollover_cost)),
        copyCard("Estimated Bust-Out EV", signedMoney(res.bustout_ev), null, "Est. turnover " + money(res.bustout_expected_turnover)),
      );
      const meta = element("div", null, "calc-meta");
      meta.append(
        element("span", "Break-even qualifying loss: " + res.breakeven_loss_pct.toFixed(2) + "%", "amount"),
        badge(res.positive_ev ? "Positive EV" : "Negative EV — skip", res.positive_ev ? "good" : "bad"),
      );
      out.append(hero, meta);
    }
  }

  function openAccaCatcher(payload) {
    if (Array.isArray(payload?.legs) && payload.legs.length >= 2) {
      accaLegs = payload.legs.slice(0, 10).map((leg, i) => ({
        label: leg.selection || leg.label || ("Leg " + (i + 1)),
        back: leg.back,
        lay: leg.lay,
      }));
      renderAccaLegInputs();
    }
    if (payload?.stake != null) {
      $("cs-acca-stake").value = String(payload.stake);
      $("cs-acca-stake").dataset.touched = "1";
    }
    if (payload?.commission != null) {
      $("cs-acca-comm").value = String(payload.commission);
      $("cs-acca-comm").dataset.touched = "1";
    }
    if (payload?.refund_amount != null) {
      $("cs-acca-refund").value = String(payload.refund_amount);
      $("cs-acca-refund").dataset.touched = "1";
    }
    if (payload?.retention_pct != null) {
      $("cs-acca-retention").value = String(payload.retention_pct);
      $("cs-acca-retention").dataset.touched = "1";
    }
    selectTab("acca");
  }

  function openWith(payload = {}) {
    const target = payload.kind && CALCULATORS.some(c => c.id === payload.kind) ? payload.kind : "standard";
    if (payload.back != null) {
      $("cs-std-back").value = String(payload.back);
      $("cs-mb-back").value = String(payload.back);
      $("cs-ep-back").value = String(payload.back);
      $("cs-ob-boost").value = String(payload.back);
    }
    if (payload.lay != null) {
      $("cs-std-lay").value = String(payload.lay);
      $("cs-mb-lay").value = String(payload.lay);
      $("cs-ep-lay").value = String(payload.lay);
      $("cs-ob-lay").value = String(payload.lay);
    }
    if (payload.stake != null) {
      for (const id of ["cs-std-stake", "cs-mb-stake", "cs-ep-stake", "cs-ob-stake"]) {
        $(id).value = String(payload.stake);
        $(id).dataset.touched = "1";
      }
    }
    if (payload.refund_amount != null) {
      $("cs-mb-refund").value = String(payload.refund_amount);
      $("cs-mb-refund").dataset.touched = "1";
    }
    if (payload.retention_pct != null) {
      $("cs-mb-retention").value = String(payload.retention_pct);
      $("cs-mb-retention").dataset.touched = "1";
    }
    selectTab(target);
  }

  // Wire listeners
  buildTabs();
  renderAccaLegInputs();
  renderDutchInputs();

  $("calc-forms").addEventListener("input", event => {
    if (event.target.id) event.target.dataset.touched = "1";
    if (event.target.id === "cs-std-mode") {
      $("cs-std-custom-wrap").hidden = $("cs-std-mode").value !== "custom";
    }
    if (event.target.id === "cs-dutch-snr") {
      renderDutchInputs();
    }
    scheduleCompute();
  });
  $("calc-forms").addEventListener("change", event => {
    if (event.target.id === "cs-std-mode") {
      $("cs-std-custom-wrap").hidden = $("cs-std-mode").value !== "custom";
    }
    if (event.target.id === "cs-dutch-snr") {
      renderDutchInputs();
    }
    scheduleCompute(true);
  });

  $("cs-acca-add-leg").addEventListener("click", () => {
    if (accaLegs.length >= 10) return;
    accaLegs.push({ label: "Leg " + (accaLegs.length + 1), back: 1.5, lay: 1.52 });
    renderAccaLegInputs();
    scheduleCompute(true);
  });

  $("cs-dutch-add").addEventListener("click", () => {
    if (dutchOutcomes.length >= 6) return;
    dutchOutcomes.push({ label: "Outcome " + (dutchOutcomes.length + 1), odds: 3.0, commission: 0 });
    renderDutchInputs();
    scheduleCompute(true);
  });

  $("cs-mb-presets").addEventListener("click", event => {
    const btn = event.target.closest("button[data-ret], button[data-trig]");
    if (!btn) return;
    if (btn.dataset.ret) {
      $("cs-mb-retention").value = btn.dataset.ret;
      $("cs-mb-retention").dataset.touched = "1";
    }
    if (btn.dataset.trig) {
      $("cs-mb-trigger").value = btn.dataset.trig;
      $("cs-mb-trigger").dataset.touched = "1";
    }
    scheduleCompute(true);
  });

  $("cs-r4-presets").addEventListener("click", event => {
    const btn = event.target.closest("button[data-r4]");
    if (!btn) return;
    $("cs-r4-deduction").value = btn.dataset.r4;
    $("cs-r4-deduction").dataset.touched = "1";
    scheduleCompute(true);
  });

  selectTab("standard", { compute: false });

  return { configure, selectTab, openAccaCatcher, openWith, computeNow };
}
