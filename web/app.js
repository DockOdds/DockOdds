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

const resetDateFmt = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
const shortProvider = { the_odds_api: "Odds API", oddspapi: "OddsPapi" };
const svgNs = "http://www.w3.org/2000/svg";
const ringRadius = 15;
const ringCircumference = 2 * Math.PI * ringRadius;

function usageRing(spent, limit) {
  const ratio = limit > 0 ? Math.min(1, Math.max(0, spent / limit)) : (spent > 0 ? 1 : 0);
  const visibleRatio = spent > 0 ? Math.max(ratio, 0.03) : 0;
  const offset = ringCircumference * (1 - visibleRatio);

  const wrap = element("span", null, "api-ring");
  wrap.setAttribute("aria-hidden", "true");

  const svg = document.createElementNS(svgNs, "svg");
  svg.setAttribute("viewBox", "0 0 36 36");

  const track = document.createElementNS(svgNs, "circle");
  track.setAttribute("class", "api-ring-track");
  track.setAttribute("cx", "18");
  track.setAttribute("cy", "18");
  track.setAttribute("r", String(ringRadius));

  const fill = document.createElementNS(svgNs, "circle");
  fill.setAttribute("class", "api-ring-fill");
  fill.setAttribute("cx", "18");
  fill.setAttribute("cy", "18");
  fill.setAttribute("r", String(ringRadius));
  fill.setAttribute("stroke-dasharray", ringCircumference.toFixed(2));
  fill.setAttribute("stroke-dashoffset", offset.toFixed(2));

  svg.append(track, fill);

  const text = String(spent);
  const numClass = text.length >= 4 ? "api-ring-num api-ring-num-sm" : "api-ring-num";
  wrap.append(svg, element("span", text, numClass));
  return { wrap, pct: Math.round(ratio * 100) };
}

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

    const label = shortProvider[item.provider] ?? providerName(item.provider) ?? item.provider;
    const { wrap, pct } = usageRing(item.spent, item.limit);
    pill.append(wrap, element("span", label, "api-label"));

    const fullName = providerName(item.provider) ?? label;
    const parts = [
      fullName + (item.active ? " (active)" : ""),
      item.spent + " of " + item.limit + " used (" + pct + "%)",
    ];
    if (item.remaining != null) {
      parts.push(
        "Provider balance: " + item.remaining + " remaining" +
        (item.checked_at ? " (checked " + dateTime(item.checked_at) + ")" : "")
      );
    } else {
      parts.push("Provider balance not checked yet this month");
    }
    if (item.resets_on) {
      parts.push("Quota refreshes " + resetDateFmt.format(new Date(item.resets_on + "T00:00:00Z")));
    }
    pill.title = parts.join(" · ");
    pill.setAttribute("aria-label", fullName + ": " + item.spent + " of " + item.limit + " used (" + pct + "%)");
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
  settingsView.renderUsage(settings);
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
const settingsView = setupSettings(reload);

async function reload({ resetMatcher = false } = {}) {
  const [books, tasks, settings, maintenance] = await Promise.all([
    api("/api/books"), api("/api/tasks"), api("/api/settings"), api("/api/maintenance"),
  ]);
  const first = !workspace;
  workspace = { books, tasks, settings, maintenance };
  renderApiUsage(settings);
  bookies.configure(workspace);
  renderTasks(workspace);
  settingsView.render(workspace);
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
