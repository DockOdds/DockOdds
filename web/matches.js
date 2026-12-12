import { setupCalculator } from "./calculator.js";
import {
  $, amountClass, api, badge, bookName, button, dateTime, element, exchangeName,
  goodBookOptions, money, notice, number, options, providerName, run, setCountBadge,
  signedMoney, submit,
} from "./ui.js";

const statusMeta = {
  ready: ["Ready", "good"],
  expired: ["Prices expired", "bad"],
  check_liquidity: ["Check liquidity", "warn"],
  unverified: ["Check price times", "warn"],
};

export function setupMatcher({ onLogged, onBookUpdated, switchExchange }) {
  let workspace;
  let task = null;
  let version = 0;
  let quote = null;
  let lastProvider = null;
  let selectedKey = "";
  let currentMatches = [];
  let stakeTimer = null;
  const calculator = setupCalculator({
    scope,
    settings: () => workspace.settings.value,
    logging: () => workspace?.maintenance?.config,
    onLogged,
  });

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
    const label = sport ? "Next 3 days (all " + sport.name + ")" : "Next 3 days (all events)";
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
  }

  function scope() {
    const sport = currentSportId() || null;
    const league = $("match-league").value || null;
    return {
      book: $("match-book").value || null,
      sport,
      league,
      next_3_days: !league,
      task_id: task?.id ?? null,
      mode: $("match-mode").value,
      stake: number("match-stake"),
      stake_returned: $("match-mode").value === "freebet" && $("match-returned").checked,
    };
  }

  function syncExchangeDisplay(settings) {
    $("match-exchange").value = settings.value.exchange;
    $("matcher-source").textContent = [providerName(settings.provider), exchangeName(settings.value.exchange), "saved odds"].join(" · ");
    $("commission-note").textContent = exchangeName(settings.value.exchange) + " " + settings.value.commission + "%";
  }

  function configure(data, reset) {
    workspace = data;
    syncExchangeDisplay(data.settings);
    const current = task && data.tasks.find(row => row.id === task.id);
    if (reset || (task && !current)) {
      open(current || null);
    } else {
      const prevSport = $("match-sport").value;
      const prevLeague = $("match-league").value;
      const sportChoices = enabledSports().map(sport => [sport.id, sport.name]);
      const nextSport = sportChoices.some(([id]) => id === prevSport) ? prevSport : defaultSportId();
      options("match-sport", sportChoices, "Choose sport", nextSport);
      fillLeaguesForSport(nextSport, prevLeague);
      calculator.recalculate();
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
    $("match-stake").readOnly = value?.stake != null;
    $("match-stake-presets").hidden = value?.stake != null;
    syncStakePresets();
    $("match-returned").disabled = Boolean(value);
    $("match-returned").checked = Boolean(value?.plan.free_stake_returned);
    $("open-task").hidden = !value;
    $("open-task-title").textContent = value?.title ?? "";
    $("open-task-terms").textContent = taskTerms(value);
    syncExchangeDisplay(settings);
    clearMatches({ resetCalculator: true });
    if (task && $("match-book").value && ($("match-league").value || $("match-sport").value)) {
      run($("compare"), "match-status", () => compare());
    }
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
    if ($("match-book").value) run($("compare"), "match-status", () => compare(pick));
  }

  function clearMatches({ resetCalculator = false } = {}) {
    window.clearTimeout(stakeTimer);
    version += 1;
    quote = null;
    selectedKey = "";
    currentMatches = [];
    setCountBadge("match-count", 0);
    $("match-returned-label").hidden = $("match-mode").value !== "freebet";
    $("match-list").replaceChildren();
    if (resetCalculator) calculator.reset();
    else calculator.recalculate();
    hideSimilar();
    notice("match-status");
  }

  function canAutoCompare() {
    const stake = number("match-stake");
    return Boolean($("match-book").value && ($("match-league").value || $("match-sport").value) && stake != null && stake > 0 && stake <= 10000);
  }

  async function compare(pick = null) {
    const started = ++version;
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
    hideSimilar();
    currentMatches = data.matches;
    if (!currentMatches.some(match => matchKey(match) === selectedKey)) {
      selectedKey = "";
    }
    setCountBadge("match-count", currentMatches.length);
    drawRows();
    const mapped = data.mapped_from ? " Using similar prices mapped from " + data.mapped_from + "." : "";
    if (data.deadline_passed) notice("match-status", "This to-do's deadline has passed.", true);
    else if (data.provider === "manual") notice("match-status", "Enter prices directly in the calculator.", "info");
    else if (!data.feed_linked) {
      const choices = (data.similar_books ?? []).map(book => [
        book.id,
        book.name + " (" + book.fixtures + (book.fixtures === 1 ? " fixture" : " fixtures") + ")",
      ]);
      if (choices.length) {
        notice("match-status");
        const name = bookName(workspace, currentBookId());
        $("match-similar-note").textContent =
          "No direct feed for " + name + " in this league. Pick a bookmaker with saved odds to use similar prices:";
        options("match-similar", choices, "Choose bookmaker with odds");
        $("match-similar-panel").hidden = false;
      } else {
        notice("match-status", "No direct feed for this bookmaker and league, and no other bookmakers have saved odds for this league yet.");
      }
    }
    else if (!data.matches.length) notice("match-status", (synced ? "Synced — no" : "No") + " saved matches meet these requirements." + mapped);
    else if (synced) notice("match-status", "Synced " + currentMatches.length + (currentMatches.length === 1 ? " match." : " matches.") + mapped, "success");
    else if (data.mapped_from) notice("match-status", "Showing matches using similar prices mapped from " + data.mapped_from + ".", "info");
    else notice("match-status");
  }

  function drawRows() {
    const best = currentMatches.find(match => match.status === "ready");
    const bestKey = best ? matchKey(best) : "";
    $("match-list").replaceChildren(...currentMatches.map(match => matchRow(match, matchKey(match) === bestKey)));
  }

  function matchRow(match, isBest = false) {
    const key = matchKey(match);
    const active = key === selectedKey;
    const row = element("li", null, active ? "row active" : "row");
    const detail = element("div");
    const showLeague = !$("match-league").value;
    const subParts = [match.selection, showLeague && leagueLabel(match.fixture.league), dateTime(match.fixture.starts_at)].filter(Boolean);
    detail.append(
      element("strong", match.event),
      element("span", subParts.join(" · "), "muted"),
    );

    const badges = element("div", null, "badge-row");
    if (isBest) badges.append(badge("Best match", "good"));
    const [statusLabel, statusTone] = statusMeta[match.status] ?? [match.status, "neutral"];
    badges.append(badge(statusLabel, statusTone));
    if (match.prices) {
      badges.append(badge(match.prices.back + " / " + match.prices.lay, "neutral"));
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

  function onScopeChange(event) {
    if (event.target.id === "match-exchange") return;
    if (event.target.id === "match-sport") {
      fillLeaguesForSport($("match-sport").value, "");
      calculator.clearFixture();
    } else if (event.target.id === "match-book" || event.target.id === "match-league") {
      calculator.clearFixture();
    }
    clearMatches();
    syncStakePresets();
    if (!canAutoCompare()) return;
    if (event.target.id === "match-stake") {
      stakeTimer = window.setTimeout(() => run($("compare"), "match-status", () => compare()), 240);
    } else {
      run($("compare"), "match-status", () => compare());
    }
  }

  $("scope-form").addEventListener("input", onScopeChange);
  $("match-exchange").addEventListener("change", () => run($("match-exchange"), "match-status", async () => {
    clearMatches();
    await switchExchange($("match-exchange").value);
    if (canAutoCompare()) await compare();
  }));
  $("match-stake-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("match-stake").readOnly) return;
    $("match-stake").value = chip.dataset.stake;
    syncStakePresets();
    clearMatches();
    if (canAutoCompare()) run($("compare"), "match-status", () => compare());
  });
  submit("scope-form", "match-status", () => compare());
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
    await compare();
  });
  $("clear-task").addEventListener("click", () => open(null));
  $("refresh").addEventListener("click", () => run($("refresh"), "match-status", async () => {
    if (!$("scope-form").reportValidity()) return;
    const started = version;
    const estimate = await api("/api/matches/refresh", "POST", scope());
    if (version !== started) return;
    quote = estimate;
    $("refresh-estimate").textContent = estimateText(estimate);
    $("refresh-dialog").showModal();
  }));
  $("confirm-refresh").addEventListener("click", () => run($("confirm-refresh"), "match-status", async () => {
    if (!quote) return;
    const id = quote.id;
    const started = version;
    quote = null;
    $("refresh-dialog").close();
    notice("match-status", "Refreshing odds…", "info");
    const data = await api("/api/matches/refresh/confirm", "POST", { id });
    if (version === started) render(data, { synced: true });
  }));

  return { configure, open, openBook };
}

function matchKey(match) {
  return match.fixture.id + "\0" + match.selection;
}

function taskTerms(task) {
  if (!task) return "";
  return [
    task.plan.due && "Due " + task.plan.due,
    task.note,
    task.offer?.title,
    task.offer?.expiry && "Offer expires " + task.offer.expiry,
    task.offer?.terms,
  ].filter(Boolean).join("\n");
}

function estimateText(estimate) {
  const scope = [estimate.bookmaker, estimate.league, exchangeName(estimate.exchange)].join(" · ");
  const cost = providerName(estimate.provider) + " can use up to " + estimate.cost + " " + estimate.units + ".";
  const balance = estimate.remaining == null ? "Provider balance will be checked before fetching." :
    estimate.remaining + " remaining at the last provider check.";
  return [scope, cost, balance, "App usage this month " + estimate.spent + " of " + estimate.limit + "."].join("\n");
}
