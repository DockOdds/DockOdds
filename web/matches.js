import { accaRequest, clearAccas, setAccaRules, showAccas } from "./accas.js";
import { setupCalculator } from "./calculator.js";
import {
  $, amountClass, api, badge, bookName, button, currencySymbol, dateTime, element, exchangeName,
  goodBookOptions, modeName, money, notice, number, options, providerName, run, setCountBadge,
  signedMoney, submit, todoTitleWithBook,
} from "./ui.js";

const statusMeta = {
  ready: ["Ready", "good"],
  expired: ["Prices expired", "bad"],
  check_liquidity: ["Check liquidity", "warn"],
  unverified: ["Check price times", "warn"],
};

const LIVE_REFRESH_INTERVAL_MS = 60_000;
const IDLE_TIMEOUT_MS = 5 * 60 * 1000;

export function setupMatcher({ onLogged, onBookUpdated, onRefreshed, switchExchange, openCalculator, openAccaCatcher }) {
  let workspace;
  let task = null;
  let version = 0;
  let quote = null;
  let lastProvider = null;
  let selectedKey = "";
  let currentMatches = [];
  let accaMode = false;
  let evRateLoaded = false;
  let defaultRetentionPct = 75;
  let lastRefreshedAt = null;
  let lastUserActivityAt = Date.now();
  let lastMoveMarkAt = 0;
  let liveRefreshInFlight = false;
  let lastLiveAttemptAt = 0;
  let livePausedReason = "";

  function formatTimeSince(iso) {
    if (!iso) return "Not refreshed yet";
    const ts = Date.parse(iso);
    if (!Number.isFinite(ts)) return "Not refreshed yet";
    const diffSec = Math.max(0, Math.floor((Date.now() - ts) / 1000));
    if (diffSec < 10) return "Last refreshed just now";
    if (diffSec < 60) return "Last refreshed " + diffSec + "s ago";
    const mins = Math.floor(diffSec / 60);
    if (mins < 60) return "Last refreshed " + mins + "m ago";
    const hrs = Math.floor(mins / 60);
    const remMins = mins % 60;
    if (hrs < 24) return "Last refreshed " + hrs + "h " + remMins + "m ago";
    const days = Math.floor(hrs / 24);
    return "Last refreshed " + days + "d ago";
  }

  function isActivelyViewingMatcher() {
    const page = $("matches");
    return document.visibilityState === "visible"
      && Boolean(page && !page.hidden)
      && (Date.now() - lastUserActivityAt) < IDLE_TIMEOUT_MS;
  }

  function updateRefreshMeta() {
    const ageEl = $("match-refreshed-age");
    if (ageEl) ageEl.textContent = formatTimeSince(lastRefreshedAt);
    const toggle = $("match-auto-refresh");
    const stateEl = $("match-auto-refresh-state");
    const enabled = Boolean(workspace?.settings?.value?.auto_refresh_enabled);
    const manual = workspace?.settings?.provider === "manual";
    if (toggle) {
      toggle.checked = enabled;
      toggle.disabled = manual;
    }
    if (!stateEl) return;
    if (!enabled || manual) {
      stateEl.hidden = true;
      stateEl.textContent = "";
      return;
    }
    stateEl.hidden = false;
    if (liveRefreshInFlight) {
      stateEl.textContent = "Refreshing cache…";
    } else if (livePausedReason === "quota_limit") {
      stateEl.textContent = "Paused (API cap reached)";
    } else if (livePausedReason === "provider_error") {
      stateEl.textContent = "Last live refresh failed — keeping cached odds";
    } else if (document.visibilityState !== "visible" || $("matches")?.hidden) {
      stateEl.textContent = "Paused (saving API)";
    } else if ((Date.now() - lastUserActivityAt) >= IDLE_TIMEOUT_MS) {
      stateEl.textContent = "Paused (idle — saving API)";
    } else {
      const refMs = Math.max(
        lastLiveAttemptAt,
        lastRefreshedAt ? (Date.parse(lastRefreshedAt) || 0) : 0,
      );
      const waitSec = Math.max(0, Math.ceil((refMs + LIVE_REFRESH_INTERVAL_MS - Date.now()) / 1000));
      stateEl.textContent = waitSec > 0 ? "Live · next in " + waitSec + "s" : "Live · due now";
    }
  }

  function setLastRefreshed(iso) {
    lastRefreshedAt = iso ?? null;
    updateRefreshMeta();
  }

  function markUserActivity() {
    const wasIdle = (Date.now() - lastUserActivityAt) >= IDLE_TIMEOUT_MS;
    lastUserActivityAt = Date.now();
    if (wasIdle) {
      updateRefreshMeta();
      maybeLiveRefresh();
    }
  }

  for (const evt of ["pointerdown", "keydown", "scroll", "touchstart"]) {
    window.addEventListener(evt, markUserActivity, { passive: true });
  }
  window.addEventListener("mousemove", () => {
    const now = Date.now();
    if (now - lastMoveMarkAt >= 10_000) {
      lastMoveMarkAt = now;
      markUserActivity();
    }
  }, { passive: true });
  document.addEventListener("visibilitychange", () => {
    if (document.visibilityState === "visible") {
      lastUserActivityAt = Date.now();
      maybeLiveRefresh();
    }
    updateRefreshMeta();
  });

  async function maybeLiveRefresh() {
    updateRefreshMeta();
    if (!workspace?.settings?.value?.auto_refresh_enabled) return;
    if (workspace?.settings?.provider === "manual") return;
    if (!isActivelyViewingMatcher()) return;
    if (liveRefreshInFlight || livePausedReason === "quota_limit") return;
    if (!$("match-book").value) return;
    const now = Date.now();
    const refMs = Math.max(
      lastLiveAttemptAt,
      lastRefreshedAt ? (Date.parse(lastRefreshedAt) || 0) : 0,
    );
    if (now - refMs < LIVE_REFRESH_INTERVAL_MS) return;

    liveRefreshInFlight = true;
    lastLiveAttemptAt = now;
    const started = version;
    updateRefreshMeta();
    try {
      const res = await api("/api/matches/refresh/live", "POST", scope());
      if (version !== started) return;
      if (res.last_refreshed_at) lastRefreshedAt = res.last_refreshed_at;
      if (res.skipped_reason === "quota_limit") {
        livePausedReason = "quota_limit";
      } else if (res.skipped_reason === "provider_error") {
        livePausedReason = "provider_error";
      } else if (res.refreshed) {
        livePausedReason = "";
        if (accaMode) {
          await compareAccas();
        } else if (res.board) {
          render(res.board, { synced: false });
        }
        if (onRefreshed) onRefreshed().catch(() => {});
      }
    } catch {
      if (version === started) livePausedReason = "provider_error";
    } finally {
      liveRefreshInFlight = false;
      updateRefreshMeta();
    }
  }

  window.setInterval(maybeLiveRefresh, 5_000);
  const calculator = setupCalculator({
    scope,
    settings: () => workspace.settings.value,
    logging: () => workspace?.maintenance?.config,
    bookInfo: id => workspace?.books.find(row => row.id === id) ?? null,
    beforeLog: () => ensureTaskStake(),
    onLogged,
  });

  function sameStake(a, b) {
    if (a == null && b == null) return true;
    if (a == null || b == null) return false;
    return Math.round(a * 100) === Math.round(b * 100);
  }

  function syncTaskStakeButton() {
    const btn = $("save-task-stake");
    if (!btn) return;
    if (!task) {
      btn.hidden = true;
      return;
    }
    const entered = number("match-stake");
    const valid = entered != null && entered >= 0.01 && entered <= 10000;
    if (valid && !sameStake(entered, task.value.stake)) {
      btn.textContent = "Update to-do stake to " + money(entered);
      btn.hidden = false;
    } else {
      btn.hidden = true;
    }
  }

  async function ensureTaskStake({ notify = false } = {}) {
    if (!task) return false;
    const targetId = task.id;
    const entered = number("match-stake");
    if (entered == null || entered < 0.01 || entered > 10000) return false;
    if (sameStake(entered, task.value.stake)) return false;
    const updated = await api("/api/tasks/" + encodeURIComponent(targetId) + "/stake", "PUT", { stake: entered });
    if (!task || task.id !== targetId) return false;
    task = { ...task, value: { ...task.value, stake: updated.value.stake } };
    $("match-stake").value = updated.value.stake ?? workspace.settings.value.stake;
    syncStakePresets();
    syncTaskStakeButton();
    if (onBookUpdated) await onBookUpdated();
    if (notify) {
      notice("match-status", "Updated to-do stake to " + money(updated.value.stake) + ".", "success");
    }
    return true;
  }

  function enabledSports() {
    const sports = workspace?.settings.sports ?? [];
    const active = sports.filter(sport => sport.enabled && sport.leagues?.length);
    return active.length ? active : sports.filter(sport => sport.leagues?.length);
  }

  function defaultSportId() {
    const active = enabledSports();
    return active.find(sport => sport.id === "football")?.id ?? active[0]?.id ?? "football";
  }

  function sportForLeague(leagueKey) {
    if (!leagueKey) return null;
    return (workspace?.settings.sports ?? []).find(sport =>
      sport.leagues?.some(item => item.key === leagueKey)
    ) ?? null;
  }

  function leagueLabel(leagueKey) {
    for (const sport of workspace?.settings.sports ?? []) {
      const found = sport.leagues?.find(item => item.key === leagueKey);
      if (found) return found.name;
    }
    return leagueKey;
  }

  function fillLeaguesForSport(sportId, selectedLeague = "") {
    const sport = (workspace?.settings.sports ?? []).find(item => item.id === sportId);
    const choices = (sport?.leagues ?? []).map(item => [item.key, item.name]);
    if (selectedLeague && !choices.some(([key]) => key === selectedLeague)) {
      choices.push([selectedLeague, leagueLabel(selectedLeague)]);
    }
    const days = workspace?.settings.value.match_days ?? 7;
    const unit = days === 1 ? "day" : "days";
    const label = sport
      ? "Next " + days + " " + unit + " (all " + sport.name + ")"
      : "Next " + days + " " + unit + " (all events)";
    options("match-league", choices, label, selectedLeague);
  }

  function currentBookId() {
    return task?.value.book ?? $("match-book").value;
  }

  function currentSportId() {
    return $("match-sport").value || defaultSportId();
  }

  function currentLeague() {
    return task?.value.plan.league ?? ($("match-league").value || null);
  }

  function hideSimilar() {
    $("match-similar-panel").hidden = true;
    $("match-similar-note").textContent = "";
    $("match-similar").replaceChildren();
    $("match-exchange-similar-panel").hidden = true;
    $("match-exchange-similar-note").textContent = "";
    $("match-exchange-similar").replaceChildren();
    $("match-provider-panel").hidden = true;
    $("match-provider-note").textContent = "";
    $("match-provider-select").replaceChildren();
  }

  function showProviderPrompt(data, { synced = false, mapped = "" } = {}) {
    const configured = (data.available_providers ?? []).length
      ? data.available_providers
      : Object.entries(workspace?.settings?.keys ?? {})
          .filter(([, hasKey]) => Boolean(hasKey))
          .map(([id]) => ({ id, name: providerName(id), active: id === data.provider }));
    const alternatives = configured.filter(item => !item.active);
    if (!alternatives.length) return false;
    const choices = configured.map(item => [
      item.id,
      item.active ? item.name + " (current)" : item.name,
    ]);
    const preferred = alternatives[0].id;
    const prefix = synced ? "Synced — no matches found with " : "No saved matches found with ";
    $("match-provider-note").textContent =
      prefix + providerName(data.provider) + "." + mapped + " Select a configured odds API supplier:";
    options("match-provider-select", choices, "Choose odds API supplier", preferred);
    $("match-provider-panel").hidden = false;
    return true;
  }

  function scope() {
    const sport = currentSportId() || null;
    const league = $("match-league").value || null;
    const rawMode = $("match-mode").value;
    const isMoneyBack = !accaMode && rawMode === "money_back";
    const isBoost = rawMode === "boost";
    const stake = number("match-stake");
    const triggerVal = number("match-mb-trigger");
    return {
      book: $("match-book").value || null,
      sport,
      league,
      next_3_days: !league,
      task_id: task?.id ?? null,
      mode: isMoneyBack ? "qualifying" : rawMode,
      stake,
      stake_returned: rawMode === "freebet" && $("match-returned").checked,
      boost_pct: isBoost ? (number("match-boost-pct") ?? 25) : null,
      money_back: isMoneyBack ? {
        refund_amount: number("match-mb-refund") ?? stake ?? 10,
        retention_pct: number("match-mb-retention") ?? defaultRetentionPct,
        trigger_probability_pct: triggerVal != null && triggerVal < 100 ? triggerVal : null,
        sequential_only: false,
      } : null,
    };
  }

  function syncExchangeDisplay(settings) {
    $("match-exchange").value = settings.value.exchange;
    const ex = exchangeName(settings.value.exchange);
    const matched = settings.value.matched_exchange && settings.value.matched_exchange !== settings.value.exchange
      ? ex + " (matched: " + exchangeName(settings.value.matched_exchange) + ")"
      : ex;
    $("matcher-source").textContent = [providerName(settings.provider), matched, "saved odds"].join(" · ");
    $("commission-note").textContent = ex + " " + settings.value.commission + "%";
    updateRefreshMeta();
  }

  function configure(data, reset) {
    workspace = data;
    syncExchangeDisplay(data.settings);
    if (!evRateLoaded) {
      evRateLoaded = true;
      api("/api/tasks/ev").then(ev => {
        const snr = ev?.rates?.freebet_single_snr?.rate_pct;
        if (Number.isFinite(snr) && snr > 0 && snr <= 100) {
          defaultRetentionPct = Math.round(snr * 10) / 10;
          if (!$("match-mb-retention").dataset.touched) {
            $("match-mb-retention").value = String(defaultRetentionPct);
          }
          if (!$("acca-mb-retention").dataset.touched) {
            $("acca-mb-retention").value = String(defaultRetentionPct);
          }
        }
      }).catch(() => {});
    }
    const current = task && data.tasks.find(row => row.id === task.id);
    if (reset || (task && !current)) {
      open(current || null);
    } else {
      if (task && current) {
        const hadUnsavedStake = !sameStake(number("match-stake"), task.value.stake);
        task = current;
        if (!hadUnsavedStake) {
          $("match-stake").value = current.value.stake ?? data.settings.value.stake;
          syncStakePresets();
        }
        syncTaskStakeButton();
      }
      const prevSport = $("match-sport").value;
      const prevLeague = $("match-league").value;
      const sportChoices = enabledSports().map(sport => [sport.id, sport.name]);
      const nextSport = sportChoices.some(([id]) => id === prevSport) ? prevSport : defaultSportId();
      options("match-sport", sportChoices, "Choose sport", nextSport);
      const sportObj = (workspace?.settings.sports ?? []).find(item => item.id === nextSport);
      const validLeague = task || !prevLeague || sportObj?.leagues?.some(item => item.key === prevLeague)
        ? prevLeague
        : "";
      fillLeaguesForSport(nextSport, validLeague);
      if (accaMode) clearMatches();
      else calculator.recalculate();
    }
  }

  function open(row) {
    task = row;
    const settings = workspace.settings;
    const value = task?.value;
    const books = goodBookOptions(workspace.books);
    if (value && !books.some(([id]) => id === value.book)) books.push([value.book, bookName(workspace, value.book)]);
    options("match-book", books, "Choose bookmaker", value?.book);

    const taskLeague = value?.plan.league ?? "";
    const taskSport = sportForLeague(taskLeague);
    const sportChoices = enabledSports().map(sport => [sport.id, sport.name]);
    if (taskSport && !sportChoices.some(([id]) => id === taskSport.id)) {
      sportChoices.push([taskSport.id, taskSport.name]);
    }
    const chosenSport = taskSport?.id ?? defaultSportId();
    options("match-sport", sportChoices, "Choose sport", chosenSport);
    fillLeaguesForSport(chosenSport, taskLeague);

    $("match-book").disabled = Boolean(value);
    $("match-sport").disabled = Boolean(taskLeague);
    $("match-league").disabled = Boolean(taskLeague);
    $("match-mode").value = value?.mode ?? "qualifying";
    $("match-mode").disabled = Boolean(value);
    $("match-stake").value = value?.stake ?? settings.value.stake;
    if (!$("match-mb-refund").dataset.touched) {
      $("match-mb-refund").value = $("match-stake").value;
    }
    if (!$("acca-mb-refund").dataset.touched) {
      $("acca-mb-refund").value = $("match-stake").value;
    }
    $("match-stake").readOnly = false;
    $("match-stake-presets").hidden = false;
    syncStakePresets();
    syncTaskStakeButton();
    $("match-returned").disabled = Boolean(value);
    $("match-returned").checked = Boolean(value?.plan.free_stake_returned);
    if (value?.mode === "boost" && value?.plan?.boost_pct != null) {
      $("match-boost-pct").value = String(value.plan.boost_pct);
    }
    $("match-boost-pct").readOnly = Boolean(value && value.mode === "boost");
    syncBoostPresets();
    $("open-task").hidden = !value;
    $("open-task-title").textContent = value ? todoTitleWithBook(workspace, value.book, value.title) : "";
    $("open-task-terms").textContent = taskTerms(value);
    syncExchangeDisplay(settings);
    $("search-kind").hidden = Boolean(task);
    setAccaRules(value?.acca);
    setSearchKind(value?.format === "accumulator");
  }

  function setSearchKind(accas) {
    accaMode = accas;
    $("search-singles").setAttribute("aria-pressed", String(!accas));
    $("search-accas").setAttribute("aria-pressed", String(accas));
    $("saved-title").textContent = accas ? "Acca search" : "Saved matches";
    $("match-mode-label").hidden = false;
    const mbOpt = $("match-mode").querySelector('option[value="money_back"]');
    if (mbOpt) mbOpt.hidden = accas;
    if (accas && $("match-mode").value === "money_back") {
      $("match-mode").value = "qualifying";
    }
    $("acca-legs-label").hidden = !accas;
    const stakeTemplate = accas ? "Acca stake ({sym})" : "Stake ({sym})";
    $("match-stake-label").dataset.currencyLabel = stakeTemplate;
    $("match-stake-label").textContent = stakeTemplate.replace("{sym}", currencySymbol());
    $("acca-filters").hidden = !accas;
    $("acca-filters").disabled = !accas;
    $("compare").textContent = accas ? "Find accas" : "Search matches";
    $("refresh").hidden = false;
    $("single-calculator").hidden = accas;
    $("acca-panel").hidden = !accas;
    $("search-columns").classList.toggle("acca-columns", accas);
    clearMatches({ resetCalculator: true });
  }

  function openBook(book, league, pick = null) {
    open(null);
    $("match-book").value = book;
    const sport = sportForLeague(league);
    if (sport) {
      if (![...$("match-sport").options].some(opt => opt.value === sport.id)) {
        $("match-sport").append(new Option(sport.name, sport.id));
      }
      $("match-sport").value = sport.id;
      fillLeaguesForSport(sport.id, league);
    } else {
      $("match-league").value = league;
    }
    if (pick && $("match-book").value) run($("compare"), "match-status", () => compare(pick));
  }

  function clearMatches({ resetCalculator = false } = {}) {
    version += 1;
    quote = null;
    selectedKey = "";
    currentMatches = [];
    setCountBadge("match-count", 0);
    const isMoneyBack = !accaMode && $("match-mode").value === "money_back";
    const isBoost = $("match-mode").value === "boost";
    $("match-returned-label").hidden = accaMode || $("match-mode").value !== "freebet";
    $("match-money-back").hidden = !isMoneyBack;
    $("match-money-back").disabled = !isMoneyBack;
    $("match-boost").hidden = !isBoost;
    $("match-boost").disabled = !isBoost;
    if (accaMode && isBoost && $("acca-money-back").checked) {
      $("acca-money-back").checked = false;
    }
    $("acca-mb-fields").hidden = !accaMode || isBoost || !$("acca-money-back").checked;
    syncBoostPresets();
    clearAccas();
    $("match-list").replaceChildren();
    if (resetCalculator) calculator.reset();
    else calculator.recalculate();
    hideSimilar();
    notice("match-status");
    livePausedReason = "";
    setLastRefreshed(null);
  }

  async function compareAccas({ synced = false } = {}) {
    await ensureTaskStake();
    const started = ++version;
    clearAccas();
    hideSimilar();
    notice("match-status", "Comparing saved odds…", "info");
    const request = accaRequest(scope());
    const exchange = workspace.settings.value.exchange;
    const data = await api("/api/accas", "POST", request);
    if (started !== version) return;
    setLastRefreshed(data.last_refreshed_at);
    lastProvider = data.provider ?? workspace?.settings.provider;
    const mappedParts = [
      data.mapped_from && "back prices from " + data.mapped_from,
      data.mapped_exchange && "lay prices from " + data.mapped_exchange,
    ].filter(Boolean);
    const mapped = mappedParts.length ? " Using similar " + mappedParts.join(" and ") + "." : "";
    const legsNeeded = Number($("acca-legs").value);
    if (!data.deadline_passed && data.provider !== "manual") {
      if (data.exchange_linked === false) {
        const choices = (data.similar_exchanges ?? []).map(item => [
          item.id,
          item.fixtures > 0
            ? item.name + " (" + item.fixtures + (item.fixtures === 1 ? " fixture" : " fixtures") + ")"
            : item.name,
        ]);
        if (choices.length) {
          const ex = exchangeName(workspace.settings.value.exchange);
          $("match-exchange-similar-note").textContent =
            providerName(data.provider) + " has no feed for " + ex
            + ". Choose a matched exchange for similar lay prices:";
          options("match-exchange-similar", choices, "Choose matched exchange");
          $("match-exchange-similar-panel").hidden = false;
        }
        showProviderPrompt(data, { synced, mapped });
      } else if (data.feed_linked === false) {
        const choices = (data.similar_books ?? []).map(book => [
          book.id,
          book.fixtures > 0
            ? book.name + " (" + book.fixtures + (book.fixtures === 1 ? " fixture" : " fixtures") + ")"
            : book.name + " (direct feed)",
        ]);
        if (choices.length) {
          const name = bookName(workspace, currentBookId());
          const hasSaved = (data.similar_books ?? []).some(book => book.fixtures > 0);
          $("match-similar-note").textContent = hasSaved
            ? "No direct feed for " + name + " in this search. Pick a bookmaker with saved odds to use similar prices:"
            : "No direct feed for " + name + " on " + providerName(data.provider) + ". Link a supported bookmaker to use similar prices:";
          options("match-similar", choices, "Choose similar bookmaker");
          $("match-similar-panel").hidden = false;
        }
        showProviderPrompt(data, { synced, mapped });
      } else if (data.fixtures < legsNeeded) {
        const choices = (data.similar_books ?? []).map(book => [
          book.id,
          book.name + " (" + book.fixtures + (book.fixtures === 1 ? " fixture" : " fixtures") + ")",
        ]);
        if (choices.length) {
          $("match-similar-note").textContent = "Or use similar prices from a bookmaker with saved odds:";
          options("match-similar", choices, "Choose bookmaker with odds");
          $("match-similar-panel").hidden = false;
        }
        if (data.fixtures === 0 && (data.filtered_fixtures ?? 0) === 0) {
          showProviderPrompt(data, { synced, mapped });
        }
      }
    }
    notice("match-status");
    const log = request.task_id ? async (acca, id) => {
      if (started !== version) return;
      const book = bookName(workspace, request.book);
      const message = "Log this " + money(request.stake) + " acca at " + book
        + " and complete the to-do? Confirm you placed these legs at the shown back prices"
        + " and checked lay liquidity. Enter the actual result later in Bet log.";
      if (!window.confirm(message)) return;
      await api("/api/bets/acca", "POST", { id, scope: request, exchange, legs: acca.legs });
      await onLogged({ fromCalculator: true, hadTask: true, message: "Acca logged and to-do completed." });
    } : null;
    showAccas(data, leagueLabel, log, openAccaCatcher ? acca => {
      openAccaCatcher({
        stake: request.stake ?? workspace.settings.value.stake,
        commission: workspace.settings.value.commission,
        refund_amount: request.money_back?.refund_amount ?? 0,
        retention_pct: request.money_back?.retention_pct ?? defaultRetentionPct,
        legs: acca.legs,
      });
    } : null, { synced, providerLabel: providerName(data.provider ?? workspace?.settings.provider) });
  }

  async function compare(pick = null) {
    await ensureTaskStake();
    const started = ++version;
    if (!pick) {
      selectedKey = "";
      calculator.clearFixture();
    }
    hideSimilar();
    notice("match-status", "Checking saved matches…", "info");
    const data = await api("/api/matches", "POST", scope());
    if (version !== started) return;
    render(data);
    if (pick) {
      const target = data.matches.find(
        match => match.fixture.id === pick.eventId && match.selection === pick.selection
      );
      if (target) await selectMatch(target);
    }
  }

  async function selectMatch(match, trigger = null) {
    await ensureTaskStake();
    const started = ++version;
    const selected = await api("/api/matches/select", "POST", {
      scope: scope(), event_id: match.fixture.id, selection: match.selection,
    });
    if (version !== started) return;
    selectedKey = matchKey(match);
    drawRows();
    calculator.fill(selected);
    if (trigger && window.innerWidth <= 820) {
      $("calculator-title").scrollIntoView({ behavior: "smooth", block: "start" });
    }
  }

  function render(data, { synced = false } = {}) {
    lastProvider = data.provider;
    setLastRefreshed(data.last_refreshed_at);
    hideSimilar();
    currentMatches = data.matches;
    if (!currentMatches.some(match => matchKey(match) === selectedKey)) {
      selectedKey = "";
    }
    setCountBadge("match-count", currentMatches.length);
    drawRows();
    const mappedParts = [
      data.mapped_from && "back prices from " + data.mapped_from,
      data.mapped_exchange && "lay prices from " + data.mapped_exchange,
    ].filter(Boolean);
    const mapped = mappedParts.length ? " Using similar " + mappedParts.join(" and ") + "." : "";
    if (data.deadline_passed) notice("match-status", "This to-do's deadline has passed.", true);
    else if (data.provider === "manual") notice("match-status", "Enter prices directly in the calculator.", "info");
    else if (data.exchange_linked === false) {
      const choices = (data.similar_exchanges ?? []).map(item => [
        item.id,
        item.fixtures > 0
          ? item.name + " (" + item.fixtures + (item.fixtures === 1 ? " fixture" : " fixtures") + ")"
          : item.name,
      ]);
      if (choices.length) {
        if (data.coverage_note) notice("match-status", data.coverage_note, "info");
        else notice("match-status");
        const ex = exchangeName(workspace.settings.value.exchange);
        $("match-exchange-similar-note").textContent =
          providerName(data.provider) + " has no feed for " + ex
          + ". Choose a matched exchange for similar lay prices (keeping " + ex + " " + workspace.settings.value.commission + "% for calculations & Bet log):";
        options("match-exchange-similar", choices, "Choose matched exchange");
        $("match-exchange-similar-panel").hidden = false;
      } else {
        notice("match-status", data.coverage_note || (providerName(data.provider) + " has no feed for this lay exchange."));
      }
      showProviderPrompt(data, { synced, mapped });
    }
    else if (!data.feed_linked) {
      const choices = (data.similar_books ?? []).map(book => [
        book.id,
        book.fixtures > 0
          ? book.name + " (" + book.fixtures + (book.fixtures === 1 ? " fixture" : " fixtures") + ")"
          : book.name + " (direct feed)",
      ]);
      if (choices.length) {
        if (data.coverage_note) notice("match-status", data.coverage_note, "info");
        else notice("match-status");
        const name = bookName(workspace, currentBookId());
        const hasSaved = (data.similar_books ?? []).some(book => book.fixtures > 0);
        $("match-similar-note").textContent = hasSaved
          ? "No direct feed for " + name + " in this league. Pick a bookmaker with saved odds to use similar prices:"
          : "No direct feed for " + name + " on " + providerName(data.provider) + ". Link a supported bookmaker to use similar prices:";
        options("match-similar", choices, "Choose similar bookmaker");
        $("match-similar-panel").hidden = false;
        showProviderPrompt(data, { synced, mapped });
      } else if (showProviderPrompt(data, { synced, mapped })) {
        if (data.coverage_note) notice("match-status", data.coverage_note, "info");
        else notice("match-status");
      } else if (data.coverage_note) {
        notice("match-status", data.coverage_note, "info");
      } else {
        notice("match-status", "No direct feed for this bookmaker and league on " + providerName(data.provider) + ", and no other odds API suppliers are configured yet.");
      }
    }
    else if (!data.matches.length) {
      const choices = (data.similar_books ?? []).map(book => [
        book.id,
        book.name + " (" + book.fixtures + (book.fixtures === 1 ? " fixture" : " fixtures") + ")",
      ]);
      if (choices.length) {
        const suffix = data.coverage_note ? " " + data.coverage_note : "";
        notice("match-status", (synced ? "Synced — no" : "No") + " saved matches for " + bookName(workspace, currentBookId()) + " yet." + mapped + suffix);
        $("match-similar-note").textContent = "Or use similar prices from a bookmaker with saved odds:";
        options("match-similar", choices, "Choose bookmaker with odds");
        $("match-similar-panel").hidden = false;
        showProviderPrompt(data, { synced, mapped });
      } else if (showProviderPrompt(data, { synced, mapped })) {
        if (data.coverage_note) notice("match-status", data.coverage_note, "info");
        else notice("match-status");
      } else if ((data.available_providers ?? []).length) {
        const prefix = synced ? "Synced — no matches found with " : "No saved matches found with ";
        const tail = data.coverage_note
          ? " " + data.coverage_note
          : " Refresh odds or add another supplier in Settings → APIs & Quota.";
        notice("match-status", prefix + providerName(data.provider) + "." + mapped + tail, "info");
      } else {
        notice("match-status", "No odds API suppliers configured yet. Add an API key in Settings → APIs & Quota or enter prices manually.");
      }
    }
    else if (synced) notice("match-status", "Synced " + currentMatches.length + (currentMatches.length === 1 ? " match." : " matches.") + mapped + (data.coverage_note ? " " + data.coverage_note : ""), "success");
    else if (data.coverage_note) notice("match-status", data.coverage_note, "info");
    else if (mappedParts.length) notice("match-status", "Showing matches using similar " + mappedParts.join(" and ") + ".", "info");
    else notice("match-status");
  }

  function formatOdds(value) {
    if (!Number.isFinite(value)) return "—";
    return value.toFixed(2);
  }

  function diffTone(diff) {
    if (diff <= 0.05) return "good";
    if (diff <= 0.2) return "neutral";
    if (diff <= 0.5) return "warn";
    return "bad";
  }

  function drawRows() {
    const best = currentMatches.find(match => match.status === "ready" || match.status === "check_liquidity");
    const bestKey = best ? matchKey(best) : "";
    $("match-list").replaceChildren(...currentMatches.map(match => matchRow(match, matchKey(match) === bestKey)));
  }

  function matchRow(match, isBest = false) {
    const key = matchKey(match);
    const active = key === selectedKey;
    const row = element("li", null, active ? "row active" : "row");
    const detail = element("div");
    const showLeague = !$("match-league").value;
    const metaParts = [showLeague && leagueLabel(match.fixture.league), dateTime(match.fixture.starts_at)].filter(Boolean);

    const betSummary = match.prices
      ? (match.result
        ? "Back " + match.selection + " " + money(match.prices.stake) + " @ " + formatOdds(match.prices.back)
          + (match.boosted_back != null ? " → " + formatOdds(match.boosted_back) + " (+" + match.prices.boost_pct + "%)" : "")
          + " · Lay " + money(match.result.lay_stake) + " @ " + formatOdds(match.prices.lay)
        : "Bet: " + match.selection + " · Back " + formatOdds(match.prices.back) + " / Lay " + formatOdds(match.prices.lay))
      : "Bet: " + match.selection;

    detail.append(
      element("strong", match.event),
      element("span", betSummary, "match-bet-line"),
      element("span", metaParts.join(" · "), "muted"),
    );

    const badges = element("div", null, "badge-row");
    if (isBest) {
      badges.append(badge("Best return", "good"));
    }
    const [statusLabel, statusTone] = statusMeta[match.status] ?? [match.status, "neutral"];
    badges.append(badge(statusLabel, statusTone));
    if (match.prices) {
      if (match.boosted_back != null) {
        badges.append(badge("+" + match.prices.boost_pct + "% boost → " + formatOdds(match.boosted_back), "good"));
      }
      badges.append(badge("Back " + formatOdds(match.prices.back) + " / Lay " + formatOdds(match.prices.lay), "neutral"));
      const diff = match.odds_diff ?? Math.abs(match.prices.lay - match.prices.back);
      badges.append(badge("Diff " + diff.toFixed(2), diffTone(diff)));
    }
    if (match.money_back) {
      badges.append(badge("Refund " + money(match.money_back.refund_value), "accent"));
      if (match.money_back.is_conditional) {
        badges.append(badge("EV @" + match.money_back.trigger_probability_pct + "%", "good"));
      } else {
        badges.append(badge("Money back", "good"));
      }
    }
    if (match.available != null) {
      badges.append(badge(money(match.available) + " lay avail", "neutral"));
    }
    detail.append(badges);

    const side = element("div", null, "row-side");
    if (match.result) {
      const value = match.result.expected_pence / 100;
      side.append(element("strong", signedMoney(value), amountClass(value)));
    }
    const use = button(active ? "Selected" : "Use match", () => run(use, "match-status", () => selectMatch(match, use)), active ? "primary small" : "small");
    use.setAttribute("aria-pressed", String(active));
    use.setAttribute("aria-label", "Use match " + match.selection + " in " + match.event);
    side.append(use);

    row.append(detail, side);
    return row;
  }

  function syncStakePresets() {
    const current = $("match-stake").value;
    for (const chip of $("match-stake-presets").querySelectorAll("button[data-stake]")) {
      chip.setAttribute("aria-pressed", String(chip.dataset.stake === current));
    }
  }

  function syncBoostPresets() {
    const input = $("match-boost-pct");
    const group = $("match-boost-presets");
    if (!input || !group) return;
    const current = input.value;
    for (const chip of group.querySelectorAll("button[data-boost]")) {
      chip.disabled = input.readOnly || $("match-boost").disabled;
      chip.setAttribute("aria-pressed", String(!chip.disabled && chip.dataset.boost === current));
    }
  }

  function onScopeChange(event) {
    if (event.target.id === "match-exchange") return;
    if (["match-mb-refund", "match-mb-retention", "match-mb-trigger", "acca-mb-refund", "acca-mb-retention"].includes(event.target.id)) {
      event.target.dataset.touched = "1";
    }
    if (event.target.id === "match-stake") {
      if (!$("match-mb-refund").dataset.touched) $("match-mb-refund").value = $("match-stake").value;
      if (!$("acca-mb-refund").dataset.touched) $("acca-mb-refund").value = $("match-stake").value;
    }
    if (event.target.id === "match-sport") {
      fillLeaguesForSport($("match-sport").value, "");
      calculator.clearFixture();
    } else if (event.target.id === "match-book" || event.target.id === "match-league") {
      calculator.clearFixture();
    }
    clearMatches();
    syncStakePresets();
    syncTaskStakeButton();
  }

  $("scope-form").addEventListener("input", onScopeChange);
  $("scope-form").addEventListener("change", event => {
    if (event.target.id === "acca-money-back" || event.target.id === "acca-mb-sequential") {
      clearMatches();
    }
  });
  $("match-mb-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-ret], button[data-trig]");
    if (!chip) return;
    if (chip.dataset.ret) {
      $("match-mb-retention").value = chip.dataset.ret;
      $("match-mb-retention").dataset.touched = "1";
    }
    if (chip.dataset.trig) {
      $("match-mb-trigger").value = chip.dataset.trig;
      $("match-mb-trigger").dataset.touched = "1";
    }
    clearMatches();
  });
  $("acca-mb-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-ret]");
    if (!chip) return;
    $("acca-mb-retention").value = chip.dataset.ret;
    $("acca-mb-retention").dataset.touched = "1";
    clearMatches();
  });
  $("match-boost-presets")?.addEventListener("click", event => {
    const chip = event.target.closest("button[data-boost]");
    if (!chip || $("match-boost-pct").readOnly) return;
    $("match-boost-pct").value = chip.dataset.boost;
    syncBoostPresets();
    clearMatches();
  });
  $("open-all-calculators").addEventListener("click", () => {
    if (!openCalculator) return;
    const rawMode = $("match-mode").value;
    const backVal = number("back");
    const boostPct = rawMode === "boost" ? (number("match-boost-pct") ?? 25) : 0;
    const boostedBack = rawMode === "boost" && backVal != null
      ? Math.round((1 + (backVal - 1) * (1 + boostPct / 100)) * 10000) / 10000
      : backVal;
    openCalculator({
      kind: rawMode === "money_back" ? "money_back" : rawMode === "boost" ? "odds_boost" : "standard",
      back: boostedBack,
      lay: number("lay"),
      stake: number("match-stake"),
      refund_amount: number("match-mb-refund"),
      retention_pct: number("match-mb-retention"),
    });
  });
  $("match-exchange").addEventListener("change", () => run($("match-exchange"), "match-status", async () => {
    clearMatches();
    await switchExchange($("match-exchange").value);
  }));
  $("match-stake-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("match-stake").readOnly) return;
    $("match-stake").value = chip.dataset.stake;
    if (!$("match-mb-refund").dataset.touched) $("match-mb-refund").value = chip.dataset.stake;
    if (!$("acca-mb-refund").dataset.touched) $("acca-mb-refund").value = chip.dataset.stake;
    syncStakePresets();
    syncTaskStakeButton();
    clearMatches();
  });
  $("search-singles").addEventListener("click", () => {
    if (accaMode) setSearchKind(false);
  });
  $("search-accas").addEventListener("click", () => {
    if (!task && !accaMode) setSearchKind(true);
  });
  submit("scope-form", "match-status", () => accaMode ? compareAccas() : compare());
  submit("match-exchange-similar-form", "match-status", async () => {
    const matched_exchange = $("match-exchange-similar").value;
    if (!matched_exchange) return;
    const started = version;
    await api("/api/settings/matched-exchange", "PUT", { matched_exchange });
    if (version !== started) return;
    if (onBookUpdated) await onBookUpdated();
    if (version !== started) return;
    await (accaMode ? compareAccas() : compare());
  });
  submit("match-similar-form", "match-status", async () => {
    const bookId = currentBookId();
    const league = currentLeague();
    const sport = currentSportId();
    const related_to = $("match-similar").value;
    const provider = lastProvider ?? workspace?.settings.provider;
    if (!bookId || (!league && !sport) || !related_to || !provider) return;
    const started = version;
    await api("/api/books/" + encodeURIComponent(bookId) + "/link", "PUT", {
      related_to, league: league || null, sport: sport || null, provider,
    });
    if (version !== started) return;
    if (onBookUpdated) await onBookUpdated();
    if (version !== started) return;
    await (accaMode ? compareAccas() : compare());
  });
  submit("match-provider-form", "match-status", async () => {
    const provider = $("match-provider-select").value;
    if (!provider) return;
    const started = version;
    await api("/api/settings/provider", "PUT", { provider });
    if (version !== started) return;
    if (onBookUpdated) await onBookUpdated();
    if (version !== started) return;
    await (accaMode ? compareAccas() : compare());
  });
  $("save-task-stake")?.addEventListener("click", () => run($("save-task-stake"), "match-status", async () => {
    await ensureTaskStake({ notify: true });
    calculator.recalculate();
  }));
  $("clear-task").addEventListener("click", () => open(null));
  $("match-auto-refresh")?.addEventListener("change", () => run($("match-auto-refresh"), "match-status", async () => {
    const enabled = $("match-auto-refresh").checked;
    const saved = await api("/api/settings/auto-refresh", "PUT", { enabled });
    if (workspace?.settings?.value) {
      workspace.settings.value.auto_refresh_enabled = Boolean(saved.auto_refresh_enabled);
    }
    const settingsToggle = $("auto-refresh-enabled");
    if (settingsToggle) settingsToggle.checked = Boolean(saved.auto_refresh_enabled);
    livePausedReason = "";
    lastLiveAttemptAt = 0;
    updateRefreshMeta();
    if (saved.auto_refresh_enabled) {
      maybeLiveRefresh();
    }
  }));
  async function executeRefresh(id, started) {
    notice("match-status", "Refreshing odds…", "info");
    try {
      const data = await api("/api/matches/refresh/confirm", "POST", { id });
      if (version === started) {
        selectedKey = "";
        livePausedReason = "";
        if (accaMode) {
          await compareAccas({ synced: true });
        } else {
          render(data, { synced: true });
        }
      }
    } finally {
      if (onRefreshed) onRefreshed().catch(() => {});
    }
  }
  $("refresh").addEventListener("click", () => run($("refresh"), "match-status", async () => {
    if (!$("scope-form").reportValidity()) return;
    await ensureTaskStake();
    const started = version;
    const estimate = await api("/api/matches/refresh", "POST", scope());
    if (version !== started) return;
    if (workspace?.settings?.value?.confirm_refresh_popup) {
      quote = estimate;
      $("refresh-estimate").textContent = estimateText(estimate);
      $("refresh-dialog").showModal();
      return;
    }
    await executeRefresh(estimate.id, started);
  }));
  $("confirm-refresh").addEventListener("click", () => run($("confirm-refresh"), "match-status", async () => {
    if (!quote) return;
    const id = quote.id;
    const started = version;
    quote = null;
    $("refresh-dialog").close();
    await executeRefresh(id, started);
  }));

  return { configure, open, openBook };
}

function matchKey(match) {
  return match.fixture.id + "\0" + match.selection;
}

function taskTerms(task) {
  if (!task) return "";
  return [
    task.format === "accumulator" && [
      modeName(task.mode) + " acca",
      task.mode === "freebet" && task.plan.free_stake_returned && "Stake returned",
      task.mode === "boost" && task.plan.boost_pct != null && "+" + task.plan.boost_pct + "% boost",
    ].filter(Boolean).join(" · "),
    task.format !== "accumulator" && task.mode === "boost" && task.plan.boost_pct != null
      && "+" + task.plan.boost_pct + "% profit boost",
    task.plan.due && "Due " + task.plan.due,
    task.note,
    task.offer?.title,
    task.offer?.expiry && "Offer expires " + task.offer.expiry,
    task.offer?.terms,
  ].filter(Boolean).join("\n");
}

function estimateText(estimate) {
  const ex = estimate.mapped_exchange
    ? exchangeName(estimate.exchange) + " (lay via " + estimate.mapped_exchange + ")"
    : exchangeName(estimate.exchange);
  const scope = [estimate.bookmaker, estimate.league, ex].join(" · ");
  const cost = providerName(estimate.provider) + " can use up to " + estimate.cost + " " + estimate.units + ".";
  const balance = estimate.remaining == null ? "Provider balance will be checked before fetching." :
    estimate.remaining + " remaining at the last provider check.";
  const pct = estimate.limit > 0
    ? Math.min(100, Math.round((estimate.spent / estimate.limit) * 100))
    : (estimate.spent > 0 ? 100 : 0);
  const windowLabel = estimate.period === "daily" ? "today" : "this month";
  return [
    scope,
    cost,
    balance,
    "App usage " + windowLabel + " " + estimate.spent + " of " + estimate.limit + " (" + pct + "%).",
  ].join("\n");
}
