import { setupBookies } from "./bookies.js";
import { setupLedger } from "./ledger.js";
import { setupMatcher } from "./matches.js";
import { setupSettings } from "./settings.js";
import { setupSummaries } from "./summaries.js";
import { setupTasks } from "./tasks.js";
import { $, api, badge, dateTime, element, notice, providerName, run, submit } from "./ui.js";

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
const svgNs = "http://www.w3.org/2000/svg";
const ringRadius = 15;
const ringCircumference = 2 * Math.PI * ringRadius;
const paneStorageKey = "dockodds.apiPaneOpen";
let apiPaneOpen = false;
try {
  apiPaneOpen = window.localStorage.getItem(paneStorageKey) === "1";
} catch {}

function remainingStats(item) {
  const appLeft = Math.max(0, (item.limit ?? 0) - (item.spent ?? 0));
  const left = item.remaining != null ? Math.min(item.remaining, appLeft) : appLeft;
  const ratio = item.limit > 0 ? Math.min(1, Math.max(0, left / item.limit)) : 0;
  const pct = Math.round(ratio * 100);
  const low = left === 0;
  const warn = !low && (ratio <= 0.2 || left <= 10);
  const tone = low ? "api-tone-low" : warn ? "api-tone-warn" : "";
  return { left, ratio, pct, tone };
}

function usageLeftRing(left, ratio) {
  const visibleRatio = left > 0 ? Math.max(ratio, 0.03) : 0;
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

  const text = String(left);
  const numClass = text.length >= 4 ? "api-ring-num api-ring-num-sm" : "api-ring-num";
  wrap.append(svg, element("span", text, numClass));
  return wrap;
}

function syncApiPane(hasItems) {
  const open = hasItems && apiPaneOpen;
  $("api-pane").hidden = !open;
  $("nav-api-toggle").setAttribute("aria-expanded", String(open));
}

function setApiPaneOpen(open) {
  apiPaneOpen = Boolean(open);
  try {
    window.localStorage.setItem(paneStorageKey, apiPaneOpen ? "1" : "0");
  } catch {}
  const hasItems = Boolean(workspace?.settings?.api_usage?.length);
  syncApiPane(hasItems);
}

function renderApiUsage(settings) {
  const host = $("nav-api-usage");
  const toggle = $("nav-api-toggle");
  const list = $("api-pane-list");
  if (!host || !toggle || !list) return;
  const items = settings?.api_usage ?? [];
  if (!items.length) {
    host.hidden = true;
    toggle.replaceChildren();
    list.replaceChildren();
    syncApiPane(false);
    return;
  }

  const primary = items.find(item => item.active) ?? items[0];
  const primaryStats = remainingStats(primary);
  const primaryName = providerName(primary.provider) ?? primary.provider;
  toggle.className = ["api-pct-btn", primaryStats.tone].filter(Boolean).join(" ");
  toggle.replaceChildren(element("span", null, "api-dot"), document.createTextNode(primaryStats.pct + "%"));
  toggle.title = primaryName + ": " + primaryStats.left + " left (" + primaryStats.pct + "%) · Click to show or hide API usage";
  toggle.setAttribute("aria-label", primaryName + " usage left: " + primaryStats.pct + "%. Toggle API usage pane.");
  host.hidden = false;

  list.replaceChildren(...items.map(item => {
    const { left, ratio, pct, tone } = remainingStats(item);
    const fullName = providerName(item.provider) ?? item.provider;
    const classes = ["api-pane-item", item.active ? "api-pane-active" : "", tone].filter(Boolean);
    const card = element("div", null, classes.join(" "));

    const ring = usageLeftRing(left, ratio);
    const meta = element("div", null, "api-pane-meta");
    const title = element("div", null, "api-pane-title");
    title.append(element("span", fullName));
    if (item.active) title.append(badge("Default", "good"));

    const sub = element("div", pct + "% left · " + item.spent + "/" + item.limit + " used", "api-pane-sub");
    meta.append(title, sub);
    card.append(ring, meta);

    const parts = [
      fullName + (item.active ? " (default)" : ""),
      left + " left (" + pct + "%)",
      item.spent + " of " + item.limit + " used this month",
    ];
    if (item.checked_at) parts.push("Checked " + dateTime(item.checked_at));
    if (item.resets_on) {
      parts.push("Quota refreshes " + resetDateFmt.format(new Date(item.resets_on + "T00:00:00Z")));
    }
    card.title = parts.join(" · ");
    return card;
  }));

  syncApiPane(true);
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
  $("nav-api-toggle").replaceChildren();
  $("api-pane-list").replaceChildren();
  $("api-pane").hidden = true;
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
$("nav-api-toggle").addEventListener("click", () => setApiPaneOpen(!apiPaneOpen));
$("api-pane-close").addEventListener("click", () => setApiPaneOpen(false));
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && !$("api-pane").hidden) setApiPaneOpen(false);
});
$("api-pane").querySelector(".api-pane-link").addEventListener("click", () => {
  if (window.innerWidth <= 820) setApiPaneOpen(false);
});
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
