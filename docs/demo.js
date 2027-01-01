/**
 * DockOdds Zero-Install Interactive Demo (100% client-side, zero network requests).
 * Mirrors DockOdds' integer-pence calculator maths, cached-first odds matcher,
 * offer to-do queue, and two-click settlement bet tracker with localStorage state.
 */
(() => {
  "use strict";

  const STORAGE_KEY = "dockodds_demo_state_v1";
  const MAX_ODDS = 10000;
  const MAX_STAKE = 10000;
  const MAX_CUSTOM_LAY = 100000;

  const EXCHANGES = {
    smarkets_2: { id: "smarkets", label: "Smarkets", commission: 2 },
    smarkets_0: { id: "smarkets", label: "Smarkets (0% promo)", commission: 0 },
    betfair_2: { id: "betfair_ex_uk", label: "Betfair Exchange", commission: 2 },
    betfair_5: { id: "betfair_ex_uk", label: "Betfair Exchange", commission: 5 },
    matchbook_2: { id: "matchbook", label: "Matchbook", commission: 2 },
  };

  const BOOKMAKERS = [
    "Coral",
    "Bet365",
    "Sky Bet",
    "Paddy Power",
    "Ladbrokes",
    "William Hill",
  ];

  const SAMPLE_MATCHES = [
    {
      id: "m1",
      book: "Coral",
      sport: "Football",
      league: "Premier League",
      event: "Arsenal v Chelsea",
      selection: "Arsenal",
      kickoff: "Sat 15:00",
      back: 2.1,
      lay: 2.14,
      liquidity: 185,
    },
    {
      id: "m2",
      book: "Bet365",
      sport: "Football",
      league: "Premier League",
      event: "Liverpool v Aston Villa",
      selection: "Liverpool",
      kickoff: "Sat 17:30",
      back: 1.62,
      lay: 1.64,
      liquidity: 410,
    },
    {
      id: "m3",
      book: "Sky Bet",
      sport: "Football",
      league: "Premier League",
      event: "Newcastle v Brighton",
      selection: "Draw",
      kickoff: "Sun 14:00",
      back: 3.6,
      lay: 3.7,
      liquidity: 92,
    },
    {
      id: "m4",
      book: "Paddy Power",
      sport: "Football",
      league: "Premier League",
      event: "Tottenham v Everton",
      selection: "Everton",
      kickoff: "Sun 16:30",
      back: 5.5,
      lay: 5.7,
      liquidity: 64,
    },
    {
      id: "m5",
      book: "Coral",
      sport: "Football",
      league: "Championship",
      event: "Leeds v Sunderland",
      selection: "Draw",
      kickoff: "Sat 15:00",
      back: 4.5,
      lay: 4.6,
      liquidity: 78,
    },
    {
      id: "m6",
      book: "Ladbrokes",
      sport: "Football",
      league: "Premier League",
      event: "West Ham v Fulham",
      selection: "West Ham",
      kickoff: "Sat 15:00",
      back: 2.4,
      lay: 2.44,
      liquidity: 132,
    },
    {
      id: "m7",
      book: "William Hill",
      sport: "Football",
      league: "Premier League",
      event: "Man City v Brentford",
      selection: "Brentford",
      kickoff: "Sun 14:00",
      back: 7.5,
      lay: 7.8,
      liquidity: 48,
    },
    {
      id: "m8",
      book: "Sky Bet",
      sport: "Horse Racing",
      league: "Cheltenham 14:25",
      event: "14:25 Cheltenham",
      selection: "Emerald Harbor",
      kickoff: "Today 14:25",
      back: 6.0,
      lay: 6.2,
      liquidity: 56,
    },
    {
      id: "m9",
      book: "Bet365",
      sport: "Football",
      league: "La Liga",
      event: "Atletico v Sevilla",
      selection: "Atletico",
      kickoff: "Sun 19:45",
      back: 1.85,
      lay: 1.88,
      liquidity: 240,
    },
    {
      id: "m10",
      book: "Paddy Power",
      sport: "Football",
      league: "Premier League",
      event: "Bournemouth v Wolves",
      selection: "Bournemouth",
      kickoff: "Sat 15:00",
      back: 1.95,
      lay: 1.98,
      liquidity: 155,
    },
  ];

  // Historical baseline months (pence) prior to the current month.
  const HISTORICAL_MONTHS_PENCE = [8420, 11260, 9640, 13480, 12150];

  /* -------------------------------------------------------------------------
   * Exact integer-pence calculator maths (matches src/calculator.rs & src/calculators.rs)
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
    return Math.round(value * 100) / 100;
  }

  function validOdds(value) {
    return Number.isFinite(value) && value > 1 && value <= MAX_ODDS;
  }

  function validStake(value) {
    return Number.isFinite(value) && value > 0 && value <= MAX_STAKE;
  }

  function validCommission(value) {
    return Number.isFinite(value) && value >= 0 && value < 100;
  }

  function evaluateStandardLay(back, lay, stake, rate, kind, rawLayStake) {
    const cashStake = kind === "qualifying" ? stake : 0;
    const backWin = kind === "freebet_sr" ? stake * back : stake * (back - 1);
    const layStake = round2(rawLayStake);
    const liability = layStake * (lay - 1);
    const winPence = pence(backWin - liability);
    const losePence = pence(layStake * (1 - rate) - cashStake);
    return {
      layStake,
      liability: round2(liability),
      cash: round2(cashStake + liability),
      winPence,
      losePence,
      win: winPence / 100,
      lose: losePence / 100,
      expectedPence: Math.min(winPence, losePence),
    };
  }

  function calculateStandard({ back, lay, stake, commission, kind, layMode, customLayStake }) {
    if (!validOdds(back) || !validOdds(lay) || !validStake(stake) || !validCommission(commission)) {
      return null;
    }
    const rate = commission / 100;
    const cashStake = kind === "qualifying" ? stake : 0;
    const backWin = kind === "freebet_sr" ? stake * back : stake * (back - 1);
    const standardStake = (backWin + cashStake) / (lay - rate);
    const underlayStake = kind === "qualifying"
      ? backWin / (lay - 1)
      : standardStake * 0.85;
    const overlayStake = kind === "qualifying"
      ? cashStake / (1 - rate)
      : standardStake * 1.15;

    const standard = evaluateStandardLay(back, lay, stake, rate, kind, standardStake);
    const underlay = evaluateStandardLay(back, lay, stake, rate, kind, underlayStake);
    const overlay = evaluateStandardLay(back, lay, stake, rate, kind, overlayStake);

    let active = standard;
    if (layMode === "underlay") {
      active = underlay;
    } else if (layMode === "overlay") {
      active = overlay;
    } else if (layMode === "custom") {
      const custom = Number.isFinite(customLayStake) ? customLayStake : standard.layStake;
      if (!Number.isFinite(custom) || custom < 0 || custom > MAX_CUSTOM_LAY) return null;
      active = evaluateStandardLay(back, lay, stake, rate, kind, custom);
    }

    const ratingPct = kind === "qualifying"
      ? round2Signed(100 + ((standard.expectedPence / 100) / stake) * 100)
      : round2Signed(((standard.expectedPence / 100) / stake) * 100);

    return {
      calculator: "standard",
      active,
      standard,
      underlay,
      overlay,
      ratingPct,
    };
  }

  function calculateMoneyBack({ back, lay, stake, commission, refundAmount, retentionPct, triggerPct, underlay }) {
    if (
      !validOdds(back)
      || !validOdds(lay)
      || !validStake(stake)
      || !validCommission(commission)
      || !Number.isFinite(refundAmount) || refundAmount <= 0 || refundAmount > MAX_STAKE
      || !Number.isFinite(retentionPct) || retentionPct < 0 || retentionPct > 100
      || !Number.isFinite(triggerPct) || triggerPct <= 0 || triggerPct > 100
    ) {
      return null;
    }
    const rate = commission / 100;
    const isConditional = triggerPct < 99.999;
    const refundExact = refundAmount * (retentionPct / 100);
    const refundValue = round2(refundExact);
    const backWin = stake * (back - 1);
    let rawLay;
    if (underlay) {
      rawLay = backWin / (lay - 1);
    } else if (isConditional) {
      rawLay = (stake * back) / (lay - rate);
    } else {
      rawLay = Math.max(0, (stake * back - refundExact) / (lay - rate));
    }
    const layStake = round2(rawLay);
    const liability = layStake * (lay - 1);
    const winPence = pence(backWin - liability);
    const loseNoRefPence = pence(layStake * (1 - rate) - stake);
    const loseWithRefPence = pence(layStake * (1 - rate) - stake + refundExact);
    const qlPence = Math.min(winPence, loseNoRefPence);
    const expectedPence = isConditional
      ? pence((qlPence / 100) + (triggerPct / 100) * refundExact)
      : Math.min(winPence, loseWithRefPence);

    return {
      calculator: "money_back",
      active: {
        layStake,
        liability: round2(liability),
        cash: round2(stake + liability),
        winPence,
        losePence: loseWithRefPence,
        loseNoRefPence,
        win: winPence / 100,
        lose: loseWithRefPence / 100,
        loseNoRefund: loseNoRefPence / 100,
        expectedPence,
      },
      refundValue,
      triggerPct,
      isConditional,
    };
  }

  /* -------------------------------------------------------------------------
   * Default demo state & persistence
   * ------------------------------------------------------------------------- */

  function createDefaultState() {
    return {
      currency: "GBP",
      exchangeKey: "smarkets_2",
      activeTab: "workspace",
      nextId: 100,
      todos: [
        {
          id: "t1",
          book: "Coral",
          title: "Bet £10 Get £5 Free (Qualifying)",
          kind: "qualifying",
          stake: 10,
          minOdds: 1.5,
          due: "Sun",
          done: false,
        },
        {
          id: "t2",
          book: "Sky Bet",
          title: "Weekly Bet Club — Free Bet",
          kind: "freebet_snr",
          stake: 5,
          minOdds: 3.0,
          due: "Sun",
          done: false,
        },
        {
          id: "t3",
          book: "Paddy Power",
          title: "Premier League Free Bet",
          kind: "freebet_snr",
          stake: 10,
          minOdds: 3.0,
          due: "Mon",
          done: false,
        },
      ],
      openBets: [
        {
          id: "b1",
          book: "Coral",
          exchange: "Smarkets",
          event: "Arsenal v Chelsea",
          selection: "Arsenal",
          kind: "freebet_snr",
          stake: 10,
          back: 3.1,
          lay: 3.15,
          commission: 2,
          layStake: 6.71,
          liability: 14.43,
          winPence: 657,
          losePence: 658,
          expectedPence: 657,
          loggedAt: "Today 11:20",
        },
        {
          id: "b2",
          book: "Bet365",
          exchange: "Smarkets",
          event: "Liverpool v Aston Villa",
          selection: "Liverpool",
          kind: "qualifying",
          stake: 10,
          back: 1.62,
          lay: 1.64,
          commission: 2,
          layStake: 10.0,
          liability: 6.4,
          winPence: -20,
          losePence: -20,
          expectedPence: -20,
          loggedAt: "Today 10:05",
        },
      ],
      settledBets: [
        {
          id: "s1",
          book: "Paddy Power",
          exchange: "Smarkets",
          event: "Aston Villa v Fulham",
          selection: "Draw",
          kind: "freebet_snr",
          stake: 10,
          back: 4.2,
          lay: 4.3,
          outcome: "Back won",
          netPence: 722,
          settledAt: "Yesterday",
        },
        {
          id: "s2",
          book: "Sky Bet",
          exchange: "Smarkets",
          event: "Chelsea v Brentford",
          selection: "Chelsea",
          kind: "qualifying",
          stake: 10,
          back: 1.72,
          lay: 1.75,
          outcome: "Lay won",
          netPence: -34,
          settledAt: "2 days ago",
        },
        {
          id: "s3",
          book: "William Hill",
          exchange: "Smarkets",
          event: "15:15 Newbury",
          selection: "Silver Beacon",
          kind: "freebet_snr",
          stake: 20,
          back: 6.5,
          lay: 6.8,
          outcome: "Lay won",
          netPence: 1584,
          settledAt: "3 days ago",
        },
        {
          id: "s4",
          book: "Ladbrokes",
          exchange: "Smarkets",
          event: "Man Utd v Palace",
          selection: "Man Utd",
          kind: "qualifying",
          stake: 10,
          back: 1.85,
          lay: 1.88,
          outcome: "Back won",
          netPence: -36,
          settledAt: "4 days ago",
        },
      ],
      withdrawals: [
        {
          id: "w1",
          venue: "Paddy Power",
          event: "Aston Villa v Fulham · Draw",
          amountPence: 3200,
          collected: false,
        },
        {
          id: "w2",
          venue: "Smarkets",
          event: "15:15 Newbury · Silver Beacon",
          amountPence: 11068,
          collected: true,
        },
      ],
    };
  }

  function loadState() {
    try {
      const raw = window.localStorage.getItem(STORAGE_KEY);
      if (!raw) return createDefaultState();
      const parsed = JSON.parse(raw);
      if (
        !parsed
        || !Array.isArray(parsed.todos)
        || !Array.isArray(parsed.openBets)
        || !Array.isArray(parsed.settledBets)
        || !Array.isArray(parsed.withdrawals)
      ) {
        return createDefaultState();
      }
      return {
        ...createDefaultState(),
        ...parsed,
      };
    } catch {
      return createDefaultState();
    }
  }

  function saveState(state) {
    try {
      window.localStorage.setItem(STORAGE_KEY, JSON.stringify(state));
    } catch {
      // Ignore storage errors in restricted/private contexts.
    }
  }

  /* -------------------------------------------------------------------------
   * Formatting & safe DOM helpers
   * ------------------------------------------------------------------------- */

  function el(tag, text, className) {
    const node = document.createElement(tag);
    if (text != null) node.textContent = text;
    if (className) node.className = className;
    return node;
  }

  function btn(text, onClick, className) {
    const node = el("button", text, className);
    node.type = "button";
    node.addEventListener("click", onClick);
    return node;
  }

  function formatMoneyFactory(currencyCode) {
    const clean = ["GBP", "EUR", "USD", "AUD", "CAD"].includes(currencyCode) ? currencyCode : "GBP";
    const fmt = new Intl.NumberFormat("en-GB", { style: "currency", currency: clean });
    return {
      money(value) {
        return fmt.format(value);
      },
      signed(value) {
        return value > 0 ? "+" + fmt.format(value) : fmt.format(value);
      },
      penceMoney(p) {
        return fmt.format(p / 100);
      },
      penceSigned(p) {
        const val = p / 100;
        return val > 0 ? "+" + fmt.format(val) : fmt.format(val);
      },
    };
  }

  function amountTone(value) {
    if (value > 0) return "demo-pos";
    if (value < 0) return "demo-neg";
    return "";
  }

  function kindLabel(kind) {
    if (kind === "freebet_snr") return "Free bet (SNR)";
    if (kind === "freebet_sr") return "Free bet (SR)";
    if (kind === "money_back") return "Money Back";
    return "Qualifying";
  }

  function shortMonthLabels() {
    const labels = [];
    const now = new Date();
    const fmt = new Intl.DateTimeFormat("en-GB", { month: "short" });
    for (let i = 5; i >= 0; i -= 1) {
      const d = new Date(now.getFullYear(), now.getMonth() - i, 1);
      labels.push(fmt.format(d));
    }
    return labels;
  }

  async function copyToClipboard(text, control) {
    const original = control.textContent;
    let ok = false;
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        ok = true;
      }
    } catch {
      ok = false;
    }
    if (!ok) {
      try {
        const ta = document.createElement("textarea");
        ta.value = text;
        ta.style.position = "fixed";
        ta.style.opacity = "0";
        document.body.append(ta);
        ta.select();
        ok = document.execCommand("copy");
        ta.remove();
      } catch {
        ok = false;
      }
    }
    control.textContent = ok ? "Copied!" : "Copy";
    window.clearTimeout(control._timer);
    control._timer = window.setTimeout(() => {
      control.textContent = original;
    }, 1300);
  }

  /* -------------------------------------------------------------------------
   * Interactive Demo Controller
   * ------------------------------------------------------------------------- */

  function initDemo() {
    const root = document.getElementById("dockodds-demo");
    if (!root) return;

    const $ = id => document.getElementById(id);

    let state = loadState();
    let selectedMatchId = "m1";
    let activeTodoId = null;
    let calcType = "standard"; // "standard" | "money_back"
    let currentCalc = null;
    let toastTimer = null;

    function activeExchange() {
      return EXCHANGES[state.exchangeKey] || EXCHANGES.smarkets_2;
    }

    function fmt() {
      return formatMoneyFactory(state.currency);
    }

    function showToast(message, tone = "success") {
      const node = $("demo-toast");
      if (!node) return;
      node.textContent = message;
      node.className = "demo-toast demo-toast-" + tone;
      node.hidden = false;
      window.clearTimeout(toastTimer);
      toastTimer = window.setTimeout(() => {
        node.hidden = true;
      }, 3600);
    }

    function setTab(tabName) {
      state.activeTab = tabName;
      saveState(state);
      for (const tabBtn of root.querySelectorAll("[data-demo-tab]")) {
        const isCurrent = tabBtn.dataset.demoTab === tabName;
        tabBtn.setAttribute("aria-selected", String(isCurrent));
        tabBtn.classList.toggle("is-active", isCurrent);
      }
      for (const panel of root.querySelectorAll("[data-demo-panel]")) {
        panel.hidden = panel.dataset.demoPanel !== tabName;
      }
      if (tabName === "tracker") renderTracker();
      if (tabName === "todos") renderTodos();
    }

    function updateBadges() {
      const openCount = state.openBets.length;
      const openBadge = $("demo-badge-tracker");
      if (openBadge) {
        openBadge.textContent = String(openCount);
        openBadge.hidden = openCount === 0;
      }
      const pendingTodos = state.todos.filter(t => !t.done).length;
      const todoBadge = $("demo-badge-todos");
      if (todoBadge) {
        todoBadge.textContent = String(pendingTodos);
        todoBadge.hidden = pendingTodos === 0;
      }
    }

    function syncTopControls() {
      $("demo-currency").value = state.currency;
      $("demo-exchange").value = state.exchangeKey;
      const ex = activeExchange();
      $("demo-calc-comm").value = String(ex.commission);
    }

    /* ----- Odds Search (Sample Cached Odds, 0 Credits) ----- */

    function renderMatches() {
      const bookFilter = $("demo-filter-book").value;
      const kind = $("demo-calc-kind").value;
      const stake = Number($("demo-calc-stake").value) || 10;
      const ex = activeExchange();
      const f = fmt();

      const scored = SAMPLE_MATCHES
        .filter(m => !bookFilter || m.book === bookFilter)
        .map(m => {
          const calc = calculateStandard({
            back: m.back,
            lay: m.lay,
            stake: validStake(stake) ? stake : 10,
            commission: ex.commission,
            kind,
            layMode: "standard",
            customLayStake: null,
          });
          return { match: m, calc, diff: Math.abs(m.lay - m.back) };
        })
        .filter(row => row.calc != null)
        .sort((a, b) => {
          if (b.calc.active.expectedPence !== a.calc.active.expectedPence) {
            return b.calc.active.expectedPence - a.calc.active.expectedPence;
          }
          return a.diff - b.diff;
        });

      const list = $("demo-match-list");
      const countEl = $("demo-match-count");
      if (countEl) {
        countEl.textContent = scored.length + " saved matches · sorted by "
          + (kind === "qualifying" ? "lowest qualifying loss" : "highest free-bet profit");
      }

      if (scored.length === 0) {
        list.replaceChildren(el("li", "No sample matches for that bookmaker filter. Switch to All bookmakers.", "demo-empty"));
        return;
      }

      const nodes = scored.map(({ match, calc }) => {
        const li = el("li", null, "demo-match-row" + (match.id === selectedMatchId ? " is-selected" : ""));
        const info = el("div", null, "demo-match-info");
        const titleLine = el("div", null, "demo-match-title");
        titleLine.append(
          el("strong", match.event),
          el("span", match.selection, "demo-chip-sel"),
        );
        const sub = el(
          "div",
          match.book + " " + match.back.toFixed(2) + " back / " + ex.label.split(" ")[0]
            + " " + match.lay.toFixed(2) + " lay · " + f.money(match.liquidity) + " avail · " + match.kickoff,
          "demo-match-meta",
        );
        info.append(titleLine, sub);

        const right = el("div", null, "demo-match-right");
        const metric = el("div", null, "demo-match-metric");
        metric.append(
          el("strong", f.penceSigned(calc.active.expectedPence), amountTone(calc.active.expectedPence)),
          el("small", calc.ratingPct.toFixed(1) + "% " + (kind === "qualifying" ? "rating" : "SNR")),
        );
        const useBtn = btn(
          match.id === selectedMatchId ? "Loaded" : "Use match",
          () => loadMatchIntoCalculator(match),
          "demo-btn-sm" + (match.id === selectedMatchId ? " is-loaded" : ""),
        );
        right.append(metric, useBtn);

        li.append(info, right);
        return li;
      });

      list.replaceChildren(...nodes);
    }

    function loadMatchIntoCalculator(match) {
      selectedMatchId = match.id;
      $("demo-calc-book").value = match.book;
      $("demo-calc-event").value = match.event;
      $("demo-calc-selection").value = match.selection;
      $("demo-calc-back").value = match.back.toFixed(2);
      $("demo-calc-lay").value = match.lay.toFixed(2);
      renderMatches();
      recalculate();
    }

    /* ----- Live Calculator ----- */

    function renderActiveTodoBanner() {
      const banner = $("demo-active-todo");
      if (!banner) return;
      const todo = activeTodoId ? state.todos.find(t => t.id === activeTodoId && !t.done) : null;
      if (!todo) {
        activeTodoId = null;
        banner.hidden = true;
        $("demo-log-bet").textContent = "Log bet to tracker →";
        return;
      }
      banner.hidden = false;
      const text = el("span", "Linked to-do: " + todo.book + " — " + todo.title + " (" + fmt().money(todo.stake) + ")");
      const unlink = btn("Unlink", () => {
        activeTodoId = null;
        renderActiveTodoBanner();
      }, "demo-link-btn");
      banner.replaceChildren(text, unlink);
      $("demo-log-bet").textContent = "Log bet & complete to-do →";
    }

    function setCalcType(nextType) {
      calcType = nextType === "money_back" ? "money_back" : "standard";
      for (const pill of root.querySelectorAll("[data-calc-type]")) {
        const active = pill.dataset.calcType === calcType;
        pill.setAttribute("aria-pressed", String(active));
        pill.classList.toggle("is-active", active);
      }
      $("demo-std-fields").hidden = calcType !== "standard";
      $("demo-mb-fields").hidden = calcType !== "money_back";
      recalculate();
    }

    function recalculate() {
      const stake = Number($("demo-calc-stake").value);
      const back = Number($("demo-calc-back").value);
      const lay = Number($("demo-calc-lay").value);
      const commission = Number($("demo-calc-comm").value);
      const kind = $("demo-calc-kind").value;
      const layMode = $("demo-calc-laymode").value;
      $("demo-custom-lay-wrap").hidden = calcType !== "standard" || layMode !== "custom";

      const out = $("demo-calc-output");
      const logBtn = $("demo-log-bet");
      const f = fmt();

      if (calcType === "money_back") {
        const refundAmount = Number($("demo-mb-refund").value);
        const retentionPct = Number($("demo-mb-retention").value);
        const triggerPct = Number($("demo-mb-trigger").value);
        const underlay = $("demo-mb-underlay").checked;
        currentCalc = calculateMoneyBack({
          back, lay, stake, commission, refundAmount, retentionPct, triggerPct, underlay,
        });
      } else {
        const customLayStake = $("demo-calc-custom-lay").value === ""
          ? null
          : Number($("demo-calc-custom-lay").value);
        currentCalc = calculateStandard({
          back, lay, stake, commission, kind, layMode, customLayStake,
        });
      }

      if (!currentCalc) {
        logBtn.disabled = true;
        out.replaceChildren(
          el("p", "Enter valid decimal odds (> 1.00), stake, and commission (< 100%) to see live results.", "demo-calc-placeholder"),
        );
        return;
      }

      logBtn.disabled = false;
      const a = currentCalc.active;
      const hero = el("div", null, "demo-calc-hero");

      // Lay stake card with one-click copy
      const layCard = el("div", null, "demo-metric-card demo-metric-primary");
      const layHead = el("div", null, "demo-metric-head");
      layHead.append(el("span", "Lay stake", "demo-metric-label"));
      const copyBtn = btn("Copy", () => copyToClipboard(a.layStake.toFixed(2), copyBtn), "demo-copy-btn");
      copyBtn.setAttribute("aria-label", "Copy lay stake");
      layHead.append(copyBtn);
      layCard.append(layHead, el("strong", f.money(a.layStake), "demo-metric-val"));

      // Lay liability card
      const liabCard = el("div", null, "demo-metric-card");
      liabCard.append(
        el("span", "Lay liability", "demo-metric-label"),
        el("strong", f.money(a.liability), "demo-metric-val"),
        el("small", "Cash needed: " + f.money(a.cash), "demo-metric-sub"),
      );

      hero.append(layCard, liabCard);

      // Outcomes strip
      const outcomes = el("div", null, "demo-outcomes");
      const outcomeRows = currentCalc.calculator === "money_back"
        ? [
          ["Back wins", a.winPence],
          ["Back loses + refund (" + f.money(currentCalc.refundValue) + ")", a.losePence],
          ...(currentCalc.isConditional ? [["Back loses (no refund)", a.loseNoRefPence]] : []),
        ]
        : [
          ["Back wins", a.winPence],
          ["Lay wins", a.losePence],
        ];

      for (const [labelText, pVal] of outcomeRows) {
        const cell = el("div", null, "demo-outcome-cell");
        cell.append(
          el("span", labelText, "demo-outcome-label"),
          el("strong", f.penceSigned(pVal), "demo-outcome-val " + amountTone(pVal)),
        );
        outcomes.append(cell);
      }

      // Meta summary bar
      const meta = el("div", null, "demo-calc-meta");
      if (currentCalc.calculator === "money_back") {
        const evLabel = currentCalc.isConditional
          ? "Expected EV (" + currentCalc.triggerPct + "% trigger)"
          : "Guaranteed profit";
        meta.append(
          el("span", "Refund cash value: " + f.money(currentCalc.refundValue)),
          el("strong", evLabel + ": " + f.penceSigned(a.expectedPence), amountTone(a.expectedPence)),
        );
      } else {
        const rLabel = kind === "qualifying" ? "Match rating" : "Free bet retention";
        meta.append(
          el("span", rLabel + ": " + currentCalc.ratingPct.toFixed(1) + "%"),
          el("strong", "Guaranteed min: " + f.penceSigned(a.expectedPence), amountTone(a.expectedPence)),
        );
      }

      const children = [hero, outcomes, meta];

      // Underlay / Standard / Overlay quick comparison strip for Standard calculator
      if (currentCalc.calculator === "standard") {
        const compare = el("div", null, "demo-strategy-strip");
        const modes = [
          ["standard", "Standard", currentCalc.standard],
          ["underlay", "Underlay", currentCalc.underlay],
          ["overlay", "Overlay", currentCalc.overlay],
        ];
        for (const [modeId, title, opt] of modes) {
          const card = btn("", () => {
            $("demo-calc-laymode").value = modeId;
            recalculate();
          }, "demo-strategy-btn" + (layMode === modeId ? " is-selected" : ""));
          card.append(
            el("span", title, "demo-strategy-title"),
            el("strong", f.money(opt.layStake) + " lay"),
            el("small", "B: " + f.penceSigned(opt.winPence) + " · L: " + f.penceSigned(opt.losePence)),
          );
          compare.append(card);
        }
        children.push(compare);
      }

      out.replaceChildren(...children);
    }

    function logCalculatedBet() {
      if (!currentCalc) return;
      const stake = Number($("demo-calc-stake").value);
      const back = Number($("demo-calc-back").value);
      const lay = Number($("demo-calc-lay").value);
      const commission = Number($("demo-calc-comm").value);
      const book = $("demo-calc-book").value.trim() || "Coral";
      const event = $("demo-calc-event").value.trim() || "Custom Match";
      const selection = $("demo-calc-selection").value.trim() || "Selection";
      const kind = calcType === "money_back" ? "money_back" : $("demo-calc-kind").value;
      const ex = activeExchange();

      const betId = "b" + (++state.nextId);
      const a = currentCalc.active;
      state.openBets.unshift({
        id: betId,
        book,
        exchange: ex.label.split(" ")[0],
        event,
        selection,
        kind,
        stake,
        back,
        lay,
        commission,
        layStake: a.layStake,
        liability: a.liability,
        winPence: a.winPence,
        losePence: a.losePence,
        expectedPence: a.expectedPence,
        loggedAt: "Just now",
      });

      let completedTitle = null;
      if (activeTodoId) {
        const todo = state.todos.find(t => t.id === activeTodoId);
        if (todo) {
          todo.done = true;
          completedTitle = todo.book + " — " + todo.title;
        }
        activeTodoId = null;
      }

      saveState(state);
      updateBadges();
      renderActiveTodoBanner();
      renderTracker();
      renderTodos();

      if (completedTitle) {
        showToast("Bet logged & to-do completed: " + completedTitle + ". Open Bet Tracker to settle it!");
      } else {
        showToast("Logged \"" + event + " · " + selection + "\" to Bet Tracker. Try two-click settlement!");
      }
    }

    /* ----- Bet Tracker, Two-Click Settlements, Withdrawals & Profit Chart ----- */

    function settleBet(betId, side) {
      const idx = state.openBets.findIndex(b => b.id === betId);
      if (idx === -1) return;
      const bet = state.openBets[idx];
      state.openBets.splice(idx, 1);

      const isBack = side === "back";
      const netPence = isBack ? bet.winPence : bet.losePence;
      const outcomeLabel = isBack ? "Back won" : "Lay won";

      state.settledBets.unshift({
        id: "s" + (++state.nextId),
        book: bet.book,
        exchange: bet.exchange,
        event: bet.event,
        selection: bet.selection,
        kind: bet.kind,
        stake: bet.stake,
        back: bet.back,
        lay: bet.lay,
        outcome: outcomeLabel,
        netPence,
        settledAt: "Just now",
      });

      // Mirror DockOdds' applyQuickFill withdrawal payout calculation.
      if (isBack) {
        const bookReturn = bet.kind === "freebet_snr"
          ? bet.stake * (bet.back - 1)
          : bet.stake * bet.back;
        state.withdrawals.unshift({
          id: "w" + (++state.nextId),
          venue: bet.book,
          event: bet.event + " · " + bet.selection,
          amountPence: pence(bookReturn),
          collected: false,
        });
      } else {
        const exReturn = bet.liability + bet.layStake * (1 - bet.commission / 100);
        state.withdrawals.unshift({
          id: "w" + (++state.nextId),
          venue: bet.exchange,
          event: bet.event + " · " + bet.selection,
          amountPence: pence(exReturn),
          collected: false,
        });
      }

      saveState(state);
      updateBadges();
      renderTracker();
      showToast(
        "Settled (" + outcomeLabel + "): " + fmt().penceSigned(netPence) + " added to Settled P&L and Pending Withdrawals.",
      );
    }

    function markWithdrawn(withdrawalId) {
      const entry = state.withdrawals.find(w => w.id === withdrawalId);
      if (!entry) return;
      entry.collected = true;
      saveState(state);
      renderTracker();
      showToast("Marked " + entry.venue + " withdrawal (" + fmt().penceMoney(entry.amountPence) + ") as collected.");
    }

    function renderProfitChart(currentMonthPence) {
      const host = $("demo-profit-chart");
      if (!host) return;
      const labels = shortMonthLabels();
      const values = [...HISTORICAL_MONTHS_PENCE, currentMonthPence];
      const maxAbs = Math.max(1000, ...values.map(v => Math.abs(v)));
      const f = fmt();

      const bars = values.map((val, idx) => {
        const isCurrent = idx === values.length - 1;
        const pct = Math.max(8, Math.round((Math.abs(val) / maxAbs) * 100));
        const col = el("div", null, "demo-bar-col" + (isCurrent ? " is-current" : ""));
        const valEl = el("span", f.penceSigned(val), "demo-bar-val " + amountTone(val));
        const track = el("div", null, "demo-bar-track");
        const fill = el("div", null, "demo-bar-fill" + (val < 0 ? " is-neg" : ""));
        fill.style.height = pct + "%";
        track.append(fill);
        const label = el("span", labels[idx] + (isCurrent ? "*" : ""), "demo-bar-label");
        col.append(valEl, track, label);
        return col;
      });

      host.replaceChildren(...bars);
    }

    function renderTracker() {
      const f = fmt();
      const settledTotal = state.settledBets.reduce((sum, b) => sum + b.netPence, 0);
      const openExpected = state.openBets.reduce((sum, b) => sum + b.expectedPence, 0);
      const pendingWithdraw = state.withdrawals
        .filter(w => !w.collected)
        .reduce((sum, w) => sum + w.amountPence, 0);

      // KPI Strip
      const kpis = [
        { label: "Settled P&L", value: f.penceSigned(settledTotal), tone: amountTone(settledTotal) },
        { label: "Expected (open bets)", value: f.penceSigned(openExpected), tone: amountTone(openExpected) },
        { label: "Pending withdrawals", value: f.penceMoney(pendingWithdraw), tone: "" },
        { label: "Tracked bets", value: String(state.openBets.length + state.settledBets.length), tone: "" },
      ];
      $("demo-kpi-strip").replaceChildren(...kpis.map(k => {
        const card = el("div", null, "demo-kpi-card");
        card.append(
          el("span", k.label, "demo-kpi-label"),
          el("strong", k.value, "demo-kpi-val " + k.tone),
        );
        return card;
      }));

      // 6-Month Chart (current month includes settledTotal + base month offset so bars scale cleanly)
      renderProfitChart(settledTotal);

      // Open Bets
      const openList = $("demo-open-bets");
      if (state.openBets.length === 0) {
        openList.replaceChildren(
          el("li", "No open bets right now. Log a match from the Odds Search & Calculator tab!", "demo-empty"),
        );
      } else {
        openList.replaceChildren(...state.openBets.map(bet => {
          const li = el("li", null, "demo-bet-row");
          const left = el("div", null, "demo-bet-info");
          left.append(
            el("strong", bet.event + " · " + bet.selection),
            el(
              "span",
              bet.book + " / " + bet.exchange + " · " + f.money(bet.stake) + " @ "
                + bet.back.toFixed(2) + " / " + bet.lay.toFixed(2) + " · " + bet.loggedAt,
              "demo-bet-meta",
            ),
          );
          const badges = el("div", null, "demo-badge-row");
          badges.append(
            el("span", kindLabel(bet.kind), "demo-pill " + (bet.kind.startsWith("freebet") ? "demo-pill-accent" : "")),
            el("span", "Lay " + f.money(bet.layStake), "demo-pill"),
            el("span", "Exp " + f.penceSigned(bet.expectedPence), "demo-pill " + amountTone(bet.expectedPence)),
          );
          left.append(badges);

          const actions = el("div", null, "demo-settle-actions");
          actions.append(
            btn(
              "Back won (" + f.penceSigned(bet.winPence) + ")",
              () => settleBet(bet.id, "back"),
              "demo-btn-settle demo-btn-back",
            ),
            btn(
              "Lay won (" + f.penceSigned(bet.losePence) + ")",
              () => settleBet(bet.id, "lay"),
              "demo-btn-settle demo-btn-lay",
            ),
          );

          li.append(left, actions);
          return li;
        }));
      }

      // Pending Withdrawals
      const wList = $("demo-withdrawals");
      const pending = state.withdrawals.filter(w => !w.collected);
      if (pending.length === 0) {
        wList.replaceChildren(el("li", "All withdrawals collected! Settle an open bet above to see payouts appear here.", "demo-empty"));
      } else {
        wList.replaceChildren(...pending.map(w => {
          const li = el("li", null, "demo-bet-row demo-row-compact");
          const left = el("div", null, "demo-bet-info");
          left.append(
            el("strong", w.venue + " · " + f.penceMoney(w.amountPence)),
            el("span", w.event, "demo-bet-meta"),
          );
          li.append(left, btn("Mark withdrawn", () => markWithdrawn(w.id), "demo-btn-sm"));
          return li;
        }));
      }

      // Settled Bets History
      const sList = $("demo-settled-bets");
      if (state.settledBets.length === 0) {
        sList.replaceChildren(el("li", "No settled bets yet.", "demo-empty"));
      } else {
        sList.replaceChildren(...state.settledBets.slice(0, 12).map(bet => {
          const li = el("li", null, "demo-bet-row demo-row-compact");
          const left = el("div", null, "demo-bet-info");
          left.append(
            el("strong", bet.event + " · " + bet.selection),
            el(
              "span",
              bet.book + " · " + kindLabel(bet.kind) + " · " + bet.outcome + " · " + bet.settledAt,
              "demo-bet-meta",
            ),
          );
          const pnl = el("strong", f.penceSigned(bet.netPence), "demo-settled-pnl " + amountTone(bet.netPence));
          li.append(left, pnl);
          return li;
        }));
      }
    }

    /* ----- Offer To-dos ----- */

    function openTodoInWorkspace(todo) {
      activeTodoId = todo.id;
      setCalcType("standard");
      $("demo-filter-book").value = BOOKMAKERS.includes(todo.book) ? todo.book : "";
      $("demo-calc-book").value = todo.book;
      $("demo-calc-kind").value = todo.kind;
      $("demo-calc-stake").value = String(todo.stake);
      $("demo-calc-laymode").value = "standard";

      // Auto-pick best matching saved sample fixture for that bookmaker
      const ex = activeExchange();
      const candidates = SAMPLE_MATCHES.filter(m => m.book === todo.book && m.back >= (todo.minOdds || 1.01));
      const pool = candidates.length ? candidates : SAMPLE_MATCHES;
      let best = pool[0];
      let bestPence = -Infinity;
      for (const m of pool) {
        const res = calculateStandard({
          back: m.back,
          lay: m.lay,
          stake: todo.stake,
          commission: ex.commission,
          kind: todo.kind,
          layMode: "standard",
          customLayStake: null,
        });
        if (res && res.active.expectedPence > bestPence) {
          bestPence = res.active.expectedPence;
          best = m;
        }
      }
      if (best) loadMatchIntoCalculator(best);
      renderActiveTodoBanner();
      setTab("workspace");
      showToast("Opened \"" + todo.book + " — " + todo.title + "\". Review the match and click Log bet & complete to-do!");
    }

    function renderTodos() {
      const f = fmt();
      const pending = state.todos.filter(t => !t.done);
      const completed = state.todos.filter(t => t.done);

      const list = $("demo-todo-list");
      if (pending.length === 0) {
        list.replaceChildren(el("li", "All offer to-dos completed! Add a new one below or reset demo data.", "demo-empty"));
      } else {
        list.replaceChildren(...pending.map(todo => {
          const li = el("li", null, "demo-bet-row");
          const left = el("div", null, "demo-bet-info");
          left.append(
            el("strong", todo.book + " — " + todo.title),
            el(
              "span",
              kindLabel(todo.kind) + " · " + f.money(todo.stake) + " stake · Min odds "
                + Number(todo.minOdds || 1.5).toFixed(2) + " · Due " + todo.due,
              "demo-bet-meta",
            ),
          );
          const actions = el("div", null, "demo-settle-actions");
          actions.append(
            btn("Open in calculator →", () => openTodoInWorkspace(todo), "demo-btn-primary-sm"),
            btn("Done", () => {
              todo.done = true;
              if (activeTodoId === todo.id) activeTodoId = null;
              saveState(state);
              updateBadges();
              renderActiveTodoBanner();
              renderTodos();
            }, "demo-btn-sm"),
          );
          li.append(left, actions);
          return li;
        }));
      }

      const doneList = $("demo-todo-done");
      if (completed.length === 0) {
        doneList.replaceChildren(el("li", "Complete a to-do by opening it and logging a bet.", "demo-empty"));
      } else {
        doneList.replaceChildren(...completed.map(todo => {
          const li = el("li", null, "demo-bet-row demo-row-compact demo-todo-completed");
          const left = el("div", null, "demo-bet-info");
          left.append(
            el("strong", "✓ " + todo.book + " — " + todo.title),
            el("span", kindLabel(todo.kind) + " · " + f.money(todo.stake), "demo-bet-meta"),
          );
          li.append(left);
          return li;
        }));
      }
    }

    /* ----- Event Wiring ----- */

    for (const tabBtn of root.querySelectorAll("[data-demo-tab]")) {
      tabBtn.addEventListener("click", () => setTab(tabBtn.dataset.demoTab));
    }

    for (const pill of root.querySelectorAll("[data-calc-type]")) {
      pill.addEventListener("click", () => setCalcType(pill.dataset.calcType));
    }

    $("demo-currency").addEventListener("change", e => {
      state.currency = e.target.value;
      saveState(state);
      renderMatches();
      recalculate();
      renderActiveTodoBanner();
      renderTracker();
      renderTodos();
    });

    $("demo-exchange").addEventListener("change", e => {
      state.exchangeKey = e.target.value;
      const ex = activeExchange();
      $("demo-calc-comm").value = String(ex.commission);
      saveState(state);
      renderMatches();
      recalculate();
    });

    $("demo-reset").addEventListener("click", () => {
      state = createDefaultState();
      selectedMatchId = "m1";
      activeTodoId = null;
      calcType = "standard";
      saveState(state);
      syncTopControls();
      $("demo-filter-book").value = "";
      $("demo-calc-kind").value = "qualifying";
      $("demo-calc-stake").value = "10";
      $("demo-calc-laymode").value = "standard";
      setCalcType("standard");
      loadMatchIntoCalculator(SAMPLE_MATCHES[0]);
      renderActiveTodoBanner();
      updateBadges();
      renderTracker();
      renderTodos();
      showToast("Demo reset to default sample odds and bets.", "info");
    });

    $("demo-filter-book").addEventListener("change", renderMatches);

    const calcInputs = [
      "demo-calc-stake",
      "demo-calc-back",
      "demo-calc-lay",
      "demo-calc-comm",
      "demo-calc-kind",
      "demo-calc-laymode",
      "demo-calc-custom-lay",
      "demo-mb-refund",
      "demo-mb-retention",
      "demo-mb-trigger",
      "demo-mb-underlay",
    ];
    for (const id of calcInputs) {
      const node = $(id);
      if (!node) continue;
      const evt = node.tagName === "SELECT" || node.type === "checkbox" ? "change" : "input";
      node.addEventListener(evt, () => {
        if (id === "demo-calc-kind" || id === "demo-calc-stake" || id === "demo-calc-comm") {
          renderMatches();
        }
        recalculate();
      });
    }

    $("demo-log-bet").addEventListener("click", logCalculatedBet);

    $("demo-todo-form").addEventListener("submit", e => {
      e.preventDefault();
      const book = $("demo-todo-book").value;
      const kind = $("demo-todo-kind").value;
      const stake = Number($("demo-todo-stake").value);
      const title = $("demo-todo-title").value.trim() || (kind === "qualifying" ? "Qualifying Bet" : "Free Bet Offer");
      if (!validStake(stake)) {
        showToast("Enter a valid stake between 0.01 and 10,000.", "error");
        return;
      }
      state.todos.unshift({
        id: "t" + (++state.nextId),
        book,
        title,
        kind,
        stake,
        minOdds: kind === "qualifying" ? 1.5 : 3.0,
        due: "Sun",
        done: false,
      });
      $("demo-todo-title").value = "";
      saveState(state);
      updateBadges();
      renderTodos();
      showToast("Added to-do: " + book + " — " + title);
    });

    // Boot initial UI
    syncTopControls();
    loadMatchIntoCalculator(SAMPLE_MATCHES[0]);
    renderActiveTodoBanner();
    updateBadges();
    renderTracker();
    renderTodos();
    setTab(state.activeTab || "workspace");
  }

  // Expose pure calculation functions for automated verification in Node if needed.
  if (typeof module !== "undefined" && module.exports) {
    module.exports = { pence, round2, calculateStandard, calculateMoneyBack };
  } else if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initDemo);
  } else {
    initDemo();
  }
})();
