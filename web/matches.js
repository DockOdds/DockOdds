import { setupCalculator } from "./calculator.js";
import {
  $, api, bookName, goodBookOptions, button, dateTime, element, exchangeName, money, notice,
  number, options, providerName, run, submit,
} from "./ui.js";

const statusText = {
  expired: "Prices expired",
  check_liquidity: "Check lay liquidity",
  unverified: "Check price times",
};

export function setupMatcher({ onLogged }) {
  let workspace;
  let task = null;
  let version = 0;
  let quote = null;
  const calculator = setupCalculator({ scope, settings: () => workspace.settings.value, onLogged });

  function scope() {
    return {
      book: $("match-book").value || null,
      league: $("match-league").value || null,
      task_id: task?.id ?? null,
      mode: $("match-mode").value,
      stake: number("match-stake"),
      stake_returned: $("match-mode").value === "freebet" && $("match-returned").checked,
    };
  }

  function configure(data, reset) {
    workspace = data;
    const current = task && data.tasks.find(row => row.id === task.id);
    if (reset || (task && !current)) open(current || null);
  }

  function open(row) {
    task = row;
    const settings = workspace.settings;
    const value = task?.value;
    const books = goodBookOptions(workspace.books);
    if (value && !books.some(([id]) => id === value.book)) books.push([value.book, bookName(workspace, value.book)]);
    options("match-book", books, "Choose bookmaker", value?.book);
    options("match-league", settings.leagues, "Choose league", value?.plan.league ?? "soccer_epl");
    $("match-book").disabled = Boolean(value);
    $("match-league").disabled = Boolean(value?.plan.league);
    $("match-mode").value = value?.mode ?? "qualifying";
    $("match-mode").disabled = Boolean(value);
    $("match-stake").value = value?.stake ?? settings.value.stake;
    $("match-stake").readOnly = value?.stake != null;
    $("match-returned").disabled = Boolean(value);
    $("match-returned").checked = Boolean(value?.plan.free_stake_returned);
    $("open-task").hidden = !value;
    $("open-task-title").textContent = value?.title ?? "";
    $("open-task-terms").textContent = taskTerms(value);
    $("matcher-source").textContent = [providerName(settings.provider), exchangeName(settings.value.exchange)].join(" · ");
    $("commission-note").textContent = exchangeName(settings.value.exchange) + " commission " + settings.value.commission + "%";
    clearMatches();
    if (task && $("match-book").value && $("match-league").value) {
      run($("compare"), "match-status", compare);
    }
  }

  function openBook(book, league) {
    open(null);
    $("match-book").value = book;
    $("match-league").value = league;
    if ($("match-book").value) run($("compare"), "match-status", compare);
  }

  function clearMatches() {
    version += 1;
    quote = null;
    $("match-returned-label").hidden = $("match-mode").value !== "freebet";
    $("refresh").hidden = true;
    $("match-list").replaceChildren();
    calculator.reset();
    notice("match-status");
  }

  async function compare() {
    const started = ++version;
    const data = await api("/api/matches", "POST", scope());
    if (version === started) render(data);
  }

  function render(data) {
    $("refresh").hidden = !data.feed_linked || !data.provider_configured || data.deadline_passed;
    $("match-list").replaceChildren(...data.matches.map(matchRow));
    if (data.deadline_passed) notice("match-status", "This to-do's deadline has passed.");
    else if (data.provider === "manual") notice("match-status", "Enter prices in the calculator.");
    else if (!data.feed_linked) notice("match-status", "The selected provider has no feed for this bookmaker and league.");
    else if (!data.matches.length) notice("match-status", "No saved matches meet these requirements.");
    else notice("match-status");
  }

  function matchRow(match) {
    const row = element("li", null, "row");
    const detail = element("div");
    detail.append(element("strong", match.event), element("span", match.selection + " · " + dateTime(match.fixture.starts_at), "muted"));
    if (match.prices) {
      const prices = match.prices.back + " back / " + match.prices.lay + " lay";
      detail.append(element("span", prices + " · " + money(match.result.expected_pence / 100) + " minimum"));
    } else {
      detail.append(element("span", statusText[match.status], "muted"));
    }
    const use = button("Use match", () => run(use, "match-status", async () => {
      const started = ++version;
      const selected = await api("/api/matches/select", "POST", {
        scope: scope(), event_id: match.fixture.id, selection: match.selection,
      });
      if (version === started) calculator.fill(selected);
    }), "small");
    use.setAttribute("aria-label", "Use match " + match.selection + " in " + match.event);
    row.append(detail, use);
    return row;
  }

  $("scope-form").addEventListener("input", clearMatches);
  submit("scope-form", "match-status", compare);
  $("clear-task").addEventListener("click", () => open(null));
  $("refresh").addEventListener("click", () => run($("refresh"), "match-status", async () => {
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
    notice("match-status", "Refreshing odds…");
    const data = await api("/api/matches/refresh/confirm", "POST", { id });
    if (version === started) render(data);
  }));

  return { configure, open, openBook };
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
