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
  { id: "rollover", label: "Bonus Rollover", desc: "Evaluate wagering requirements, conservative EV, bust-out EV, and break-even loss %." },
];

const DEFAULT_GROUPS = [
  ["commission", ["cs-std-comm", "cs-mb-comm", "cs-acca-comm", "cs-ep-comm", "cs-ep-co-comm", "cs-ew-comm", "cs-pl-comm", "cs-r4-comm", "cs-ob-comm"]],
  ["stake", ["cs-std-stake", "cs-mb-stake", "cs-mb-refund", "cs-acca-stake", "cs-acca-refund", "cs-ep-stake", "cs-ew-stake", "cs-pl-stake", "cs-r4-stake", "cs-ob-stake"]],
  ["retentionPct", ["cs-mb-retention", "cs-acca-retention"]],
  ["qualLossPct", ["cs-roll-ql"]],
];

function wrapField(labelText, input) {
  const label = element("label");
  label.append(labelText, input);
  return label;
}

function makeInput(attrs, onInput) {
  const input = element("input");
  Object.assign(input, attrs);
  input.addEventListener("input", () => onInput(input));
  return input;
}

function setField(id, value, touch = false) {
  const el = $(id);
  if (!el || value == null) return;
  el.value = String(value);
  if (touch) el.dataset.touched = "1";
}

function num(id) {
  const el = $(id);
  if (!el || el.value === "") return null;
  return Number.isFinite(el.valueAsNumber) ? el.valueAsNumber : null;
}

function readRequired(spec) {
  const out = {};
  for (const [key, id] of Object.entries(spec)) {
    const val = num(id);
    if (val == null) return null;
    out[key] = val;
  }
  return out;
}

function copyCard(labelText, amountValue, copyValue, subtext = null) {
  const card = element("div", null, "calc-metric");
  const head = element("div", null, "panel-head");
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

function heroRow(...cards) {
  const el = element("div", null, "calc-hero");
  el.append(...cards);
  return el;
}

function outcomesRow(entries) {
  const el = element("div", null, "calc-outcomes");
  for (const [labelText, amount] of entries) {
    const cell = element("div", null, "calc-outcome");
    cell.append(
      element("span", labelText, "muted"),
      element("strong", signedMoney(amount), amountClass(amount)),
    );
    el.append(cell);
  }
  return el;
}

function metaBar(left, right) {
  const el = element("div", null, "calc-meta");
  el.append(left, right);
  return el;
}

function compareList(entries) {
  const grid = element("div", null, "stack-sm");
  for (const [name, opt] of entries) {
    const row = element("div", null, "box stack-sm");
    const head = element("div", null, "panel-head");
    const cpy = button("Copy " + money(opt.lay_stake), () => copyText(opt.lay_stake.toFixed(2), cpy), "calc-copy");
    head.append(element("strong", name), cpy);
    row.append(
      head,
      element("span", "Back wins: " + signedMoney(opt.win) + " · Lay wins: " + signedMoney(opt.lose), "muted small"),
    );
    grid.append(row);
  }
  return grid;
}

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
      if (Number.isFinite(val.ev_freebet_snr_pct)) defaults.retentionPct = val.ev_freebet_snr_pct;
      if (Number.isFinite(val.ev_qualifying_loss_pct)) defaults.qualLossPct = val.ev_qualifying_loss_pct;
    }
    syncDefaultInputs(false);
    if (!evLoaded) {
      evLoaded = true;
      api("/api/tasks/ev").then(data => {
        const snr = data?.rates?.freebet_single_snr?.rate_pct;
        const ql = data?.rates?.qualifying_single?.rate_pct;
        if (Number.isFinite(snr) && snr > 0 && snr <= 100) defaults.retentionPct = Math.round(snr * 10) / 10;
        if (Number.isFinite(ql) && ql < 0) defaults.qualLossPct = Math.round(Math.abs(ql) * 10) / 10;
        syncDefaultInputs(false);
      }).catch(() => {});
    }
  }

  function syncDefaultInputs(force) {
    for (const [key, ids] of DEFAULT_GROUPS) {
      for (const id of ids) {
        const el = $(id);
        if (el && (force || !el.dataset.touched)) el.value = String(defaults[key]);
      }
    }
  }

  function renderDynamicList({ hostId, addBtnId, items, max, noun, renderFields, rerender }) {
    $(hostId).replaceChildren(...items.map((item, idx) => {
      const row = element("div", null, "calc-dynamic-row");
      const remove = button("×", () => {
        if (items.length <= 2) return;
        items.splice(idx, 1);
        rerender();
        scheduleCompute(true);
      }, "small");
      remove.disabled = items.length <= 2;
      remove.setAttribute("aria-label", "Remove " + noun + " " + (idx + 1));
      row.append(...renderFields(item, idx), remove);
      return row;
    }));
    $(addBtnId).disabled = items.length >= max;
  }

  function renderAccaLegInputs() {
    renderDynamicList({
      hostId: "cs-acca-legs",
      addBtnId: "cs-acca-add-leg",
      items: accaLegs,
      max: 10,
      noun: "leg",
      rerender: renderAccaLegInputs,
      renderFields: (leg, idx) => [
        wrapField("Selection", makeInput(
          { type: "text", maxLength: 80, placeholder: "Leg " + (idx + 1), value: leg.label ?? "" },
          el => { accaLegs[idx].label = el.value; scheduleCompute(); },
        )),
        wrapField("Back", makeInput(
          { type: "number", min: "1.0001", max: "10000", step: "any", placeholder: "Back", value: leg.back ?? "" },
          el => { accaLegs[idx].back = el.valueAsNumber; scheduleCompute(); },
        )),
        wrapField("Lay", makeInput(
          { type: "number", min: "1.0001", max: "10000", step: "any", placeholder: "Lay", value: leg.lay ?? "" },
          el => { accaLegs[idx].lay = el.valueAsNumber; scheduleCompute(); },
        )),
      ],
    });
  }

  function renderDutchInputs() {
    const isSnr = $("cs-dutch-snr").checked;
    renderDynamicList({
      hostId: "cs-dutch-outcomes",
      addBtnId: "cs-dutch-add",
      items: dutchOutcomes,
      max: 6,
      noun: "outcome",
      rerender: renderDutchInputs,
      renderFields: (item, idx) => [
        wrapField(idx === 0 && isSnr ? "Free bet leg" : "Outcome " + (idx + 1), makeInput(
          { type: "text", maxLength: 80, placeholder: idx === 0 && isSnr ? "Free bet outcome" : "Outcome " + (idx + 1), value: item.label ?? "" },
          el => { dutchOutcomes[idx].label = el.value; scheduleCompute(); },
        )),
        wrapField("Decimal odds", makeInput(
          { type: "number", min: "1.0001", max: "10000", step: "any", placeholder: "Odds", value: item.odds ?? "" },
          el => { dutchOutcomes[idx].odds = el.valueAsNumber; scheduleCompute(); },
        )),
        wrapField("Comm (%)", makeInput(
          { type: "number", min: "0", max: "99.99", step: "any", placeholder: "Comm %", value: item.commission ?? 0 },
          el => { dutchOutcomes[idx].commission = Number.isFinite(el.valueAsNumber) ? el.valueAsNumber : 0; scheduleCompute(); },
        )),
      ],
    });
  }

  function buildApiRequest() {
    switch (active) {
      case "standard": {
        const req = readRequired({ back: "cs-std-back", lay: "cs-std-lay", stake: "cs-std-stake", commission: "cs-std-comm" });
        if (!req) return null;
        const lay_mode = $("cs-std-mode").value;
        return {
          calculator: "standard", ...req,
          kind: $("cs-std-kind").value, lay_mode,
          custom_lay_stake: lay_mode === "custom" ? num("cs-std-custom") : null,
        };
      }
      case "money_back": {
        const req = readRequired({
          back: "cs-mb-back", lay: "cs-mb-lay", stake: "cs-mb-stake", commission: "cs-mb-comm",
          refund_amount: "cs-mb-refund", retention_pct: "cs-mb-retention",
        });
        return req && {
          calculator: "money_back", ...req,
          trigger_probability_pct: num("cs-mb-trigger"),
          underlay: $("cs-mb-underlay").checked,
        };
      }
      case "acca": {
        const req = readRequired({ stake: "cs-acca-stake", commission: "cs-acca-comm" });
        if (!req || accaLegs.length < 2 || accaLegs.some(l => !Number.isFinite(l.back) || !Number.isFinite(l.lay))) {
          return null;
        }
        return {
          calculator: "acca", ...req,
          refund_amount: num("cs-acca-refund") ?? 0,
          retention_pct: num("cs-acca-retention") ?? 75,
          legs: accaLegs.map(l => ({ label: l.label || null, back: l.back, lay: l.lay })),
        };
      }
      case "early_payout": {
        const req = readRequired({
          back: "cs-ep-back", lay: "cs-ep-lay", stake: "cs-ep-stake",
          commission: "cs-ep-comm", cashout_back_odds: "cs-ep-co-back",
        });
        return req && {
          calculator: "early_payout", ...req,
          cashout_commission: num("cs-ep-co-comm"),
          custom_lay_stake: num("cs-ep-custom-lay"),
        };
      }
      case "each_way": {
        const req = readRequired({
          stake: "cs-ew-stake", win_back: "cs-ew-win-back",
          win_lay: "cs-ew-win-lay", place_lay: "cs-ew-place-lay", commission: "cs-ew-comm",
        });
        return req && { calculator: "each_way", ...req, place_fraction_den: Number($("cs-ew-fraction").value) };
      }
      case "dutching": {
        const stake = num("cs-dutch-stake");
        if (stake == null || dutchOutcomes.length < 2 || dutchOutcomes.some(o => !Number.isFinite(o.odds))) return null;
        return {
          calculator: "dutching", stake,
          mode: $("cs-dutch-mode").value,
          first_is_freebet_snr: $("cs-dutch-snr").checked,
          outcomes: dutchOutcomes.map(o => ({
            label: o.label || null, odds: o.odds, commission: Number.isFinite(o.commission) ? o.commission : 0,
          })),
        };
      }
      case "partial_lay": {
        const req = readRequired({
          back: "cs-pl-back", stake: "cs-pl-stake", matched_lay_stake: "cs-pl-matched-stake",
          matched_lay_odds: "cs-pl-matched-odds", new_lay_odds: "cs-pl-new-odds", commission: "cs-pl-comm",
        });
        return req && { calculator: "partial_lay", ...req, kind: $("cs-pl-kind").value };
      }
      case "rule4": {
        const req = readRequired({
          back: "cs-r4-back", lay: "cs-r4-lay", stake: "cs-r4-stake",
          commission: "cs-r4-comm", deduction_p: "cs-r4-deduction",
        });
        return req && {
          calculator: "rule4", ...req,
          kind: $("cs-r4-kind").value, existing_lay_stake: num("cs-r4-existing-lay"),
        };
      }
      case "odds_boost": {
        const req = readRequired({
          boosted_back: "cs-ob-boost", lay: "cs-ob-lay", stake: "cs-ob-stake", commission: "cs-ob-comm",
        });
        return req && { calculator: "odds_boost", ...req, normal_back: num("cs-ob-normal") };
      }
      case "rollover": {
        const req = readRequired({
          bonus: "cs-roll-bonus", wagering_multiplier: "cs-roll-mult", qualifying_loss_pct: "cs-roll-ql",
        });
        return req && {
          calculator: "rollover", ...req,
          deposit: num("cs-roll-deposit") ?? 0,
          applies_to_deposit_and_bonus: $("cs-roll-both").checked,
          avg_odds: num("cs-roll-odds") ?? 3.0,
        };
      }
      default:
        return null;
    }
  }

  function scheduleCompute(immediate = false) {
    window.clearTimeout(timer);
    if (immediate) computeNow();
    else timer = window.setTimeout(computeNow, 110);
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

  function renderResult(res) {
    const out = $("calc-suite-output");
    const renderers = {
      standard: () => {
        const a = res.active;
        const ratingLabel = $("cs-std-kind").value === "qualifying" ? "Match rating" : "Free bet retention";
        return [
          heroRow(
            copyCard("Lay stake", money(a.lay_stake), a.lay_stake.toFixed(2)),
            copyCard("Lay liability", money(a.liability), null, "Cash needed: " + money(a.cash)),
          ),
          outcomesRow([["Back wins", a.win], ["Lay wins", a.lose]]),
          metaBar(
            element("span", ratingLabel + ": " + res.rating_pct.toFixed(2) + "%", "amount"),
            element("strong", "Min " + signedMoney(a.expected_pence / 100), amountClass(a.expected_pence)),
          ),
          compareList([["Standard", res.standard], ["Underlay", res.underlay], ["Overlay", res.overlay]]),
        ];
      },
      money_back: () => {
        const rows = [["Back wins", res.win], ["Back loses + refund", res.lose_with_refund]];
        if (res.is_conditional) rows.push(["Back loses (no refund)", res.lose_no_refund]);
        const label = res.is_conditional ? "Expected Value (" + res.trigger_probability_pct + "% trigger)" : "Guaranteed profit";
        return [
          heroRow(
            copyCard("Lay stake", money(res.lay_stake), res.lay_stake.toFixed(2)),
            copyCard("Lay liability", money(res.liability), null, "Refund value: " + money(res.refund_value)),
          ),
          outcomesRow(rows),
          metaBar(
            element("span", "Cash needed: " + money(res.cash), "amount"),
            element("strong", label + ": " + signedMoney(res.expected_pence / 100), amountClass(res.expected_pence)),
          ),
        ];
      },
      acca: () => {
        const list = element("div", null, "stack-sm");
        for (const leg of res.legs) {
          const item = element("div", null, "box panel-head");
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
        return [
          heroRow(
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
          ),
          metaBar(
            element("span", "Refund value: " + money(res.refund_value) + " · Plain seq: " + signedMoney(res.standard_seq_profit_pence / 100), "muted small"),
            badge(res.lock_in_profit_pence >= 0 ? "Positive lock-in" : "Negative lock-in", res.lock_in_profit_pence >= 0 ? "good" : "bad"),
          ),
          list,
        ];
      },
      early_payout: () => [
        heroRow(
          copyCard("Initial lay stake", money(res.init_lay_stake), res.init_lay_stake.toFixed(2), "Liability " + money(res.init_liability) + " · QL " + signedMoney(res.qualifying_loss)),
          copyCard("2UP Cash-out BACK stake", money(res.cashout_back_stake), res.cashout_back_stake.toFixed(2), "Place BACK bet on exchange once 2UP triggers"),
        ),
        outcomesRow([
          ["Locked (Team wins)", res.locked_profit_win],
          ["Locked (Comeback)", res.locked_profit_comeback],
          ["No cash-out jackpot (Full turnaround)", res.full_turnaround_profit],
        ]),
        metaBar(
          element("span", "Guaranteed 2UP locked profit", "muted"),
          element("strong", signedMoney(res.guaranteed_locked_profit), amountClass(res.guaranteed_locked_profit)),
        ),
      ],
      each_way: () => [
        heroRow(
          copyCard("Win lay stake", money(res.win_lay_stake), res.win_lay_stake.toFixed(2), "Liability " + money(res.win_liability)),
          copyCard("Place lay stake", money(res.place_lay_stake), res.place_lay_stake.toFixed(2), "Place back " + res.place_back.toFixed(2) + " · Liab " + money(res.place_liability)),
        ),
        outcomesRow([
          ["Wins", res.profit_win],
          ["Places", res.profit_place],
          ["Loses", res.profit_lose],
          ["EXTRA PLACE HIT", res.profit_extra_place],
        ]),
        metaBar(
          element("span", "Total stake " + money(res.total_stake) + " · Total liability " + money(res.total_liability), "muted small"),
          element("strong", "QL " + signedMoney(res.qualifying_loss) + (res.implied_odds > 0 ? " · Implied " + res.implied_odds.toFixed(1) + "/1" : ""), amountClass(res.qualifying_loss)),
        ),
      ],
      dutching: () => {
        const list = element("div", null, "stack-sm");
        for (const row of res.outcomes) {
          const item = element("div", null, "box panel-head");
          const left = element("div");
          left.append(
            element("strong", row.label + " @ " + row.odds.toFixed(2)),
            element("span", "Return " + money(row.return_amount) + " · Profit " + signedMoney(row.profit), amountClass(row.profit)),
          );
          const cpy = button("Stake " + money(row.stake), () => copyText(row.stake.toFixed(2), cpy), "calc-copy");
          item.append(left, cpy);
          list.append(item);
        }
        return [
          heroRow(
            copyCard("Guaranteed profit", signedMoney(res.guaranteed_profit), null, "Market overround " + res.overround_pct.toFixed(2) + "%"),
            copyCard("Total cash outlay", money(res.total_cash_outlay), null, res.outcomes.length + " outcomes covered"),
          ),
          list,
        ];
      },
      partial_lay: () => [
        heroRow(
          copyCard("Remaining lay stake", money(res.remaining_lay_stake), res.remaining_lay_stake.toFixed(2), "New liability " + money(res.remaining_liability)),
          copyCard("Total exchange liability", money(res.total_liability), null, "Already matched liab " + money(res.matched_liability)),
        ),
        outcomesRow([["Back wins", res.win], ["Lay wins", res.lose]]),
      ],
      rule4: () => {
        const rows = [["New Back wins", res.win], ["New Lay wins", res.lose]];
        if (res.existing_win != null && res.existing_lose != null) {
          rows.push(["Existing lay (Back wins)", res.existing_win], ["Existing lay (Lay wins)", res.existing_lose]);
        }
        return [
          heroRow(
            copyCard("Adjusted back odds", res.adjusted_back.toFixed(3), null, "After " + res.deduction_p + "p Rule 4 deduction"),
            copyCard("Recommended lay stake", money(res.recommended_lay_stake), res.recommended_lay_stake.toFixed(2), "Liability " + money(res.recommended_liability)),
          ),
          outcomesRow(rows),
        ];
      },
      odds_boost: () => [
        heroRow(
          copyCard("Equal-profit lay stake", money(res.equal_profit.lay_stake), res.equal_profit.lay_stake.toFixed(2), "Liability " + money(res.equal_profit.liability)),
          copyCard(
            "Guaranteed boost profit",
            signedMoney(res.equal_profit.expected_pence / 100),
            null,
            res.extra_profit_vs_normal != null ? "Boost adds " + signedMoney(res.extra_profit_vs_normal) + " vs normal odds" : "Arb locked across both outcomes",
          ),
        ),
        compareList([
          ["Equal profit", res.equal_profit],
          ["All profit on Bookie", res.profit_on_bookie],
          ["All profit on Exchange", res.profit_on_exchange],
        ]),
      ],
      rollover: () => [
        heroRow(
          copyCard("Conservative EV (full wagering)", signedMoney(res.conservative_ev), null, "Turnover " + money(res.total_wagering) + " · Est. cost " + money(res.full_rollover_cost)),
          copyCard("Estimated Bust-Out EV", signedMoney(res.bustout_ev), null, "Est. turnover " + money(res.bustout_expected_turnover)),
        ),
        metaBar(
          element("span", "Break-even qualifying loss: " + res.breakeven_loss_pct.toFixed(2) + "%", "amount"),
          badge(res.positive_ev ? "Positive EV" : "Negative EV — skip", res.positive_ev ? "good" : "bad"),
        ),
      ],
    };
    const nodes = renderers[res.calculator]?.() ?? [];
    out.replaceChildren(...nodes);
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
    setField("cs-acca-stake", payload?.stake, true);
    setField("cs-acca-comm", payload?.commission, true);
    setField("cs-acca-refund", payload?.refund_amount, true);
    setField("cs-acca-retention", payload?.retention_pct, true);
    selectTab("acca");
  }

  function openWith(payload = {}) {
    const target = payload.kind && CALCULATORS.some(c => c.id === payload.kind) ? payload.kind : "standard";
    for (const id of ["cs-std-back", "cs-mb-back", "cs-ep-back", "cs-ob-boost"]) setField(id, payload.back);
    for (const id of ["cs-std-lay", "cs-mb-lay", "cs-ep-lay", "cs-ob-lay"]) setField(id, payload.lay);
    for (const id of ["cs-std-stake", "cs-mb-stake", "cs-ep-stake", "cs-ob-stake"]) setField(id, payload.stake, true);
    setField("cs-mb-refund", payload.refund_amount, true);
    setField("cs-mb-retention", payload.retention_pct, true);
    selectTab(target);
  }

  function syncFormToggles(targetId) {
    if (targetId === "cs-std-mode") $("cs-std-custom-wrap").hidden = $("cs-std-mode").value !== "custom";
    if (targetId === "cs-dutch-snr") renderDutchInputs();
  }

  buildTabs();
  renderAccaLegInputs();
  renderDutchInputs();

  $("calc-forms").addEventListener("input", event => {
    if (event.target.id) event.target.dataset.touched = "1";
    syncFormToggles(event.target.id);
    scheduleCompute();
  });
  $("calc-forms").addEventListener("change", event => {
    syncFormToggles(event.target.id);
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
    setField("cs-mb-retention", btn.dataset.ret, true);
    setField("cs-mb-trigger", btn.dataset.trig, true);
    scheduleCompute(true);
  });
  $("cs-r4-presets").addEventListener("click", event => {
    const btn = event.target.closest("button[data-r4]");
    if (!btn) return;
    setField("cs-r4-deduction", btn.dataset.r4, true);
    scheduleCompute(true);
  });

  selectTab("standard", { compute: false });

  return { configure, selectTab, openAccaCatcher, openWith, computeNow };
}
