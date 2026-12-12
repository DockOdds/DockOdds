import { setupBookies } from "./bookies.js";
import { setupLedger } from "./ledger.js";
import { setupMatcher } from "./matches.js";
import { setupSettings } from "./settings.js";
import { setupSummaries } from "./summaries.js";
import { setupTasks } from "./tasks.js";
import { $, api, dateTime, element, notice, providerName, run, submit } from "./ui.js";

const pages = ["summaries", "bookies", "matches", "tasks", "history", "settings"];
let workspace;
let access;
const renderHistory = setupLedger(() => workspace);
const renderSummaries = setupSummaries(() => workspace);

async function switchExchange(exchange) {
  if (!workspace || workspace.settings.value.exchange === exchange) return;
  const { provider, value, commission_rates } = workspace.settings;
  await api("/api/settings", "PUT", {
    provider,
    value: {
      ...value,
      exchange,
      commission: commission_rates[exchange] ?? value.commission,
      matched_exchange: value.matched_exchange === exchange ? null : value.matched_exchange,
    },
  });
  await reload({ resetMatcher: false });
}

const shortProvider = { the_odds_api: "Odds API", oddspapi: "OddsPapi" };

function renderApiUsage(settings) {
  const host = $("nav-api-usage");
  if (!host) return;
  const items = settings?.api_usage ?? [];
  if (!items.length) {
    host.hidden = true;
    host.replaceChildren();
    return;
  }
  host.replaceChildren(...items.map(item => {
    const low = item.spent >= item.limit || item.remaining === 0;
    const warn = !low && (
      (item.limit > 0 && item.spent / item.limit >= 0.8) ||
      (item.remaining != null && item.remaining <= 10)
    );
    const classes = ["api-pill"];
    if (item.active) classes.push("api-pill-active");
    if (low) classes.push("api-pill-low");
    else if (warn) classes.push("api-pill-warn");

    const pill = element("a", null, classes.join(" "));
    pill.href = "#settings";

    if (item.active) pill.append(element("span", null, "api-dot"));
    const label = shortProvider[item.provider] ?? providerName(item.provider) ?? item.provider;
    const usage = item.spent + "/" + item.limit + (item.remaining != null ? " · " + item.remaining + " left" : "");
    pill.append(element("strong", label), document.createTextNode(" " + usage));

    const parts = [
      (providerName(item.provider) ?? label) + (item.active ? " (active)" : ""),
      "App usage this month: " + item.spent + " of " + item.limit,
    ];
    if (item.remaining != null) {
      parts.push(
        "Provider balance: " + item.remaining + " remaining" +
        (item.checked_at ? " (checked " + dateTime(item.checked_at) + ")" : "")
      );
    } else {
      parts.push("Provider balance not checked yet this month");
    }
    pill.title = parts.join(" · ");
    return pill;
  }));
  host.hidden = false;
}

async function refreshUsage() {
  if (!workspace) return;
  const settings = await api("/api/settings");
  if (!workspace) return;
  workspace = { ...workspace, settings };
  renderApiUsage(settings);
}

const matcher = setupMatcher({
  onLogged: () => reload({ resetMatcher: true }),
  onBookUpdated: () => reload({ resetMatcher: false }),
  onRefreshed: refreshUsage,
  switchExchange,
});
const bookies = setupBookies({ reload, switchExchange, openMatcher: (book, league, pick = null) => {
  location.hash = "matches";
  matcher.openBook(book, league, pick);
  window.scrollTo(0, 0);
} });
const renderTasks = setupTasks({
  reload,
  open: task => {
    location.hash = "matches";
    matcher.open(task);
    window.scrollTo(0, 0);
  },
});
const renderSettings = setupSettings(reload);

async function reload({ resetMatcher = false } = {}) {
  const [books, tasks, settings, maintenance] = await Promise.all([
    api("/api/books"), api("/api/tasks"), api("/api/settings"), api("/api/maintenance"),
  ]);
  const first = !workspace;
  workspace = { books, tasks, settings, maintenance };
  renderApiUsage(settings);
  bookies.configure(workspace);
  renderTasks(workspace);
  renderSettings(workspace);
  matcher.configure(workspace, first || resetMatcher);
}

async function enter() {
  access = await api("/api/session");
  await reload({ resetMatcher: true });
  $("signin").hidden = true;
  $("workspace").hidden = false;
  $("nav").hidden = false;
  $("logout").hidden = access.gateway || access.local;
  await showPage();
}

function showSignIn() {
  workspace = null;
  access = null;
  $("signin").hidden = false;
  $("workspace").hidden = true;
  $("nav").hidden = true;
  $("nav-api-usage").hidden = true;
  $("nav-api-usage").replaceChildren();
  $("logout").hidden = true;
  $("password").value = "";
}

async function showPage() {
  if (!$("workspace").hidden) {
    const requested = location.hash.slice(1);
    const page = pages.includes(requested) ? requested : "summaries";
    for (const id of pages) {
      $(id).hidden = id !== page;
      const link = $("nav").querySelector("a[href='#" + id + "']");
      if (id === page) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    if (page === "bookies") await bookies.load();
    if (page === "history") await renderHistory();
    if (page === "summaries") await renderSummaries();
  }
}

window.addEventListener("hashchange", showPage);
window.addEventListener("session-expired", showSignIn);
submit("login-form", "login-status", async () => {
  await api("/api/login", "POST", { password: $("password").value });
  $("password").value = "";
  notice("login-status");
  await enter();
});
$("logout").addEventListener("click", () => run($("logout"), "app-status", async () => {
  await api("/api/logout", "POST");
  showSignIn();
}));

enter().catch(error => {
  showSignIn();
  if (error.message !== "Sign in to open this workspace.") notice("login-status", error.message, true);
});
