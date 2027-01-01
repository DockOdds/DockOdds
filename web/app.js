import { setupBookies } from "./bookies.js";
import { setupCalculators } from "./calculators.js";
import { setupClubs } from "./clubs.js";
import { setupDailyOffers } from "./daily.js";
import { setupGmail } from "./gmail.js";
import { setupLedger } from "./ledger.js";
import { setupMatcher } from "./matches.js";
import { setupOverall } from "./overall.js";
import { setupSettings } from "./settings.js";
import { setupSummaries } from "./summaries.js";
import { setupTasks } from "./tasks.js";
import { $, api, badge, dateTime, element, notice, providerName, run, setCountBadge, setCurrency, submit } from "./ui.js";

const pages = ["overall", "summaries", "bookies", "matches", "calculators", "tasks", "daily", "clubs", "gmail", "history", "settings"];
let workspace;
let access;
const renderHistory = setupLedger(() => workspace);
const renderSummaries = setupSummaries(() => workspace);
const renderOverall = setupOverall({
  onSwitchProfile: async (profileId, profileName, targetPage = "summaries") => {
    const updated = await api("/api/profiles/select", "POST", { id: profileId });
    location.hash = targetPage;
    await applyProfileSwitch(updated, "Switched to " + profileName + ".");
  },
});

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
const defaultTheme = {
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
let apiPaneOpen = false;
let userPaneOpen = false;
let renamingUserId = null;
try {
  apiPaneOpen = window.localStorage.getItem(paneStorageKey) === "1";
} catch {}

function parseHex(hex) {
  const clean = /^#[0-9a-f]{6}$/i.test(hex ?? "") ? hex : "#0f6b4a";
  return [
    parseInt(clean.slice(1, 3), 16),
    parseInt(clean.slice(3, 5), 16),
    parseInt(clean.slice(5, 7), 16),
  ];
}

function toHex([r, g, b]) {
  const part = value => Math.round(Math.min(255, Math.max(0, value))).toString(16).padStart(2, "0");
  return "#" + part(r) + part(g) + part(b);
}

function darkenHex(hex, factor) {
  const [r, g, b] = parseHex(hex);
  return toHex([r * factor, g * factor, b * factor]);
}

function mixHex(a, b, t) {
  const ca = parseHex(a);
  const cb = parseHex(b);
  const k = Math.min(1, Math.max(0, t));
  return toHex([
    ca[0] + (cb[0] - ca[0]) * k,
    ca[1] + (cb[1] - ca[1]) * k,
    ca[2] + (cb[2] - ca[2]) * k,
  ]);
}

function activeTheme(settings) {
  return { ...defaultTheme, ...(settings?.theme ?? {}) };
}

function applyTheme(raw, { reloadSheet = false } = {}) {
  const theme = { ...defaultTheme, ...(raw ?? {}) };
  const root = document.documentElement.style;
  root.setProperty("--banner-start", theme.banner_start);
  root.setProperty("--banner-end", theme.banner_end);
  root.setProperty("--banner-angle", theme.banner_angle + "deg");
  root.setProperty("--green", theme.accent);
  root.setProperty("--green-hover", darkenHex(theme.accent, 0.8));
  root.setProperty("--page-bg", theme.background);
  root.setProperty("--usage-high", theme.usage_high);
  root.setProperty("--usage-mid", theme.usage_mid);
  root.setProperty("--usage-low", theme.usage_low);
  if (reloadSheet) {
    const link = $("theme-css");
    if (link) link.href = "/theme.css?v=" + Date.now();
  }
}

function gradientColorAt(ratio, theme) {
  const warnRatio = Math.min(0.99, Math.max(0.01, (theme.usage_warn_pct ?? 80) / 100));
  if (ratio <= warnRatio) {
    return mixHex(theme.usage_high, theme.usage_mid, ratio / warnRatio);
  }
  return mixHex(theme.usage_mid, theme.usage_low, (ratio - warnRatio) / (1 - warnRatio));
}

function usageStats(item, theme) {
  const used = item.spent ?? 0;
  const limit = item.limit ?? 0;
  const ratio = limit > 0 ? Math.min(1, Math.max(0, used / limit)) : (used > 0 ? 1 : 0);
  const pct = Math.round(ratio * 100);
  const warnRatio = (theme?.usage_warn_pct ?? 80) / 100;
  const low = (limit > 0 && used >= limit) || item.remaining === 0;
  const warn = !low && (ratio >= warnRatio || (item.remaining != null && item.remaining <= 10));
  const tone = low ? "api-tone-low" : warn ? "api-tone-warn" : "";
  return { used, limit, ratio, pct, tone };
}

function usageRing(provider, used, ratio, theme) {
  const visibleRatio = used > 0 ? Math.max(ratio, 0.03) : 0;
  const offset = ringCircumference * (1 - visibleRatio);

  const wrap = element("span", null, "api-ring");
  wrap.setAttribute("aria-hidden", "true");

  const svg = document.createElementNS(svgNs, "svg");
  svg.setAttribute("viewBox", "0 0 36 36");

  let stroke = null;
  if (theme.usage_smooth) {
    const gradId = "api-grad-" + provider;
    const defs = document.createElementNS(svgNs, "defs");
    const grad = document.createElementNS(svgNs, "linearGradient");
    grad.setAttribute("id", gradId);
    grad.setAttribute("x1", "0%");
    grad.setAttribute("y1", "0%");
    grad.setAttribute("x2", "100%");
    grad.setAttribute("y2", "100%");

    const startColor = gradientColorAt(0, theme);
    const endColor = gradientColorAt(ratio, theme);
    const stop1 = document.createElementNS(svgNs, "stop");
    stop1.setAttribute("offset", "0%");
    stop1.setAttribute("stop-color", startColor);
    const stop2 = document.createElementNS(svgNs, "stop");
    stop2.setAttribute("offset", "100%");
    stop2.setAttribute("stop-color", endColor);
    grad.append(stop1, stop2);
    defs.append(grad);
    svg.append(defs);
    stroke = "url(#" + gradId + ")";
  }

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
  if (stroke) fill.setAttribute("stroke", stroke);

  svg.append(track, fill);

  const text = String(used);
  const numClass = text.length >= 4 ? "api-ring-num api-ring-num-sm" : "api-ring-num";
  wrap.append(svg, element("span", text, numClass));
  return wrap;
}

const topHeader = document.querySelector("header.top");
let lastHeaderHeight = -1;
let lastHeaderBottom = -1;

function syncHeaderOffset() {
  if (!topHeader) return;
  const rect = topHeader.getBoundingClientRect();
  const height = Math.ceil(rect.height);
  const bottom = Math.ceil(Math.max(0, rect.bottom));
  if (height > 0 && height !== lastHeaderHeight) {
    lastHeaderHeight = height;
    document.documentElement.style.setProperty("--header-height", height + "px");
  }
  if (bottom > 0 && bottom !== lastHeaderBottom) {
    lastHeaderBottom = bottom;
    document.documentElement.style.setProperty("--header-bottom", bottom + "px");
  }
}

function syncApiPane(hasItems) {
  const open = hasItems && apiPaneOpen;
  if (open) syncHeaderOffset();
  $("api-pane").hidden = !open;
  $("nav-api-toggle").setAttribute("aria-expanded", String(open));
}

function syncUserPane() {
  const hasProfiles = Boolean(workspace?.profiles?.items?.length);
  const open = hasProfiles && userPaneOpen;
  if (open) syncHeaderOffset();
  $("user-pane").hidden = !open;
  $("nav-user-toggle").setAttribute("aria-expanded", String(open));
}

function setUserPaneOpen(open) {
  userPaneOpen = Boolean(open);
  if (userPaneOpen && apiPaneOpen) setApiPaneOpen(false);
  if (!userPaneOpen) {
    renamingUserId = null;
    notice("user-pane-status");
  }
  syncUserPane();
  if (userPaneOpen && workspace?.profiles) renderProfiles(workspace.profiles);
}

async function applyProfileSwitch(nextProfiles, message) {
  userPaneOpen = false;
  renamingUserId = null;
  notice("user-pane-status");
  syncUserPane();
  await reload({ resetMatcher: true });
  await showPage();
  if (message) flashStatus(message);
  else if (nextProfiles?.active_name) flashStatus("Switched to " + nextProfiles.active_name + ".");
}

function renderProfiles(profiles) {
  const menu = $("nav-user-menu");
  const nameEl = $("nav-user-name");
  const list = $("user-pane-list");
  if (!menu || !nameEl || !list) return;
  const items = profiles?.items ?? [];
  if (!items.length) {
    menu.hidden = true;
    list.replaceChildren();
    syncUserPane();
    return;
  }

  menu.hidden = false;
  nameEl.textContent = profiles.active_name || "Default";
  $("nav-user-toggle").title = "Active user: " + (profiles.active_name || "Default") + " · Click to switch or manage users";

  list.replaceChildren(...items.map(item => {
    const row = element("div", null, item.active ? "user-pane-row api-pane-active" : "user-pane-row");
    const main = element("div", null, "user-pane-main");

    const switchBtn = element("button", null, "user-pane-switch");
    switchBtn.type = "button";
    const metaText = item.good_count + " good · " + item.book_count + (item.book_count === 1 ? " bookie" : " bookies");
    switchBtn.append(element("strong", item.name), element("small", metaText, "muted"));
    if (item.active) {
      switchBtn.disabled = true;
      switchBtn.setAttribute("aria-current", "true");
    } else {
      switchBtn.addEventListener("click", () => run(switchBtn, "user-pane-status", async () => {
        const updated = await api("/api/profiles/select", "POST", { id: item.id });
        await applyProfileSwitch(updated, "Switched to " + item.name + ".");
      }));
    }

    const actions = element("div", null, "user-pane-actions");
    if (item.active) actions.append(badge("Active", "good"));

    const renameBtn = element("button", renamingUserId === item.id ? "Cancel" : "Rename", "small");
    renameBtn.type = "button";
    renameBtn.addEventListener("click", event => {
      event.stopPropagation();
      renamingUserId = renamingUserId === item.id ? null : item.id;
      notice("user-pane-status");
      renderProfiles(workspace.profiles);
      if (renamingUserId === item.id) {
        const input = list.querySelector(".user-rename-form input");
        if (input) {
          input.focus();
          input.select();
        }
      }
    });
    actions.append(renameBtn);

    if (!item.is_default) {
      const delBtn = element("button", "Delete", "small danger");
      delBtn.type = "button";
      delBtn.addEventListener("click", () => run(delBtn, "user-pane-status", async () => {
        const msg = "Delete user \"" + item.name + "\"? This permanently removes their bookies list, balances, to-dos, and bet log.";
        if (!window.confirm(msg)) return;
        const updated = await api("/api/profiles/" + encodeURIComponent(item.id), "DELETE");
        if (item.active) {
          await applyProfileSwitch(updated, "Deleted " + item.name + " and switched to " + updated.active_name + ".");
        } else {
          workspace = { ...workspace, profiles: updated };
          renderProfiles(updated);
          notice("user-pane-status", "Deleted " + item.name + ".", "success");
        }
      }));
      actions.append(delBtn);
    }

    main.append(switchBtn, actions);
    row.append(main);

    if (renamingUserId === item.id) {
      const form = element("form", null, "user-rename-form");
      const input = document.createElement("input");
      input.type = "text";
      input.maxLength = 48;
      input.required = true;
      input.value = item.name;
      input.setAttribute("aria-label", "New name for " + item.name);
      const saveBtn = element("button", "Save", "primary small");
      saveBtn.type = "submit";
      form.append(input, saveBtn);
      form.addEventListener("submit", event => {
        event.preventDefault();
        run(saveBtn, "user-pane-status", async () => {
          const updated = await api("/api/profiles/" + encodeURIComponent(item.id), "PUT", { name: input.value });
          renamingUserId = null;
          workspace = { ...workspace, profiles: updated };
          renderProfiles(updated);
          notice("user-pane-status", "Renamed user to " + input.value.trim() + ".", "success");
        });
      });
      row.append(form);
    }

    return row;
  }));

  syncUserPane();
}

function setApiPaneOpen(open) {
  apiPaneOpen = Boolean(open);
  if (apiPaneOpen && userPaneOpen) setUserPaneOpen(false);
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

  const theme = activeTheme(settings);
  const primary = items.find(item => item.active) ?? items[0];
  const primaryStats = usageStats(primary, theme);
  const primaryName = providerName(primary.provider) ?? primary.provider;
  const primaryWindow = primary.period === "daily" ? "today" : "this month";
  toggle.className = ["api-pct-btn", primaryStats.tone].filter(Boolean).join(" ");
  toggle.replaceChildren(element("span", null, "api-dot"), document.createTextNode(primaryStats.pct + "%"));
  toggle.title = primaryName + ": " + primaryStats.used + " of " + primaryStats.limit + " used " + primaryWindow + " (" + primaryStats.pct + "%) · Click to show or hide API usage";
  toggle.setAttribute("aria-label", primaryName + " " + (primary.period === "daily" ? "daily " : "") + "usage: " + primaryStats.pct + "%. Toggle API usage pane.");
  host.hidden = false;

  list.replaceChildren(...items.map(item => {
    const { used, limit, ratio, pct, tone } = usageStats(item, theme);
    const fullName = providerName(item.provider) ?? item.provider;
    const isDaily = item.period === "daily";
    const classes = ["api-pane-item", item.active ? "api-pane-active" : "", tone].filter(Boolean);
    const card = element("div", null, classes.join(" "));

    const ring = usageRing(item.provider, used, ratio, theme);
    const meta = element("div", null, "grow");
    const title = element("div", null, "actions");
    title.append(element("span", fullName));
    if (item.active) title.append(badge("Default", "good"));

    const subParts = [
      pct + (isDaily ? "% today" : "% used"),
      used + "/" + limit + (isDaily ? "/day" : ""),
    ];
    if (item.remaining != null) subParts.push(item.remaining + " left");
    const sub = element("div", subParts.join(" · "), "muted");
    meta.append(title, sub);
    card.append(ring, meta);

    const parts = [
      fullName + (item.active ? " (default)" : ""),
      used + " of " + limit + (isDaily ? " used today (" : " used (") + pct + "%)",
    ];
    if (item.remaining != null) parts.push("Provider balance: " + item.remaining + " remaining");
    if (item.checked_at) parts.push("Checked " + dateTime(item.checked_at));
    if (item.resets_on) {
      parts.push(
        isDaily
          ? "Daily quota resets 00:00 UTC (" + resetDateFmt.format(new Date(item.resets_on + "T00:00:00Z")) + ")"
          : "Quota refreshes " + resetDateFmt.format(new Date(item.resets_on + "T00:00:00Z"))
      );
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

let statusTimer = null;

function flashStatus(message) {
  window.clearTimeout(statusTimer);
  notice("app-status", message, "success");
  statusTimer = window.setTimeout(() => {
    if ($("app-status").textContent === message) notice("app-status");
  }, 6000);
}

const calculatorsView = setupCalculators();
const matcher = setupMatcher({
  onLogged: async info => {
    await reload({ resetMatcher: true });
    if (info?.fromCalculator) {
      location.hash = "tasks";
      flashStatus(info.message || "Bet logged.");
      window.scrollTo(0, 0);
    }
  },
  onBookUpdated: () => reload({ resetMatcher: false }),
  onRefreshed: refreshUsage,
  switchExchange,
  openCalculator: payload => {
    calculatorsView.openWith(payload);
    location.hash = "calculators";
    window.scrollTo(0, 0);
  },
  openAccaCatcher: payload => {
    calculatorsView.openAccaCatcher(payload);
    location.hash = "calculators";
    window.scrollTo(0, 0);
  },
});
const tasksView = setupTasks({
  reload,
  open: task => {
    location.hash = "matches";
    matcher.open(task);
    window.scrollTo(0, 0);
  },
});
const bookies = setupBookies({
  reload,
  switchExchange,
  openMatcher: (book, league, pick = null) => {
    location.hash = "matches";
    matcher.openBook(book, league, pick);
    window.scrollTo(0, 0);
  },
  openWelcomeOffer: payload => {
    location.hash = "tasks";
    tasksView.prefillWelcomeOffer(payload);
  },
});
const dailyView = setupDailyOffers({
  reload,
  openAddTodo: payload => {
    location.hash = "tasks";
    tasksView.prefillWelcomeOffer(payload);
  },
});
const renderClubs = setupClubs({
  reload,
  openTasks: () => {
    location.hash = "tasks";
    window.scrollTo(0, 0);
  },
});
const settingsView = setupSettings(reload, {
  onThemePreview(theme) {
    applyTheme(theme);
    if (workspace) renderApiUsage({ ...workspace.settings, theme });
  },
  onThemeSaved(theme) {
    applyTheme(theme, { reloadSheet: true });
  },
});
const gmailView = setupGmail({
  reload,
  openEmailSettings: () => {
    settingsView.openTab("email");
    location.hash = "settings";
    window.scrollTo(0, 0);
  },
});

async function reload({ resetMatcher = false } = {}) {
  const [books, tasks, clubs, settings, maintenance, profiles] = await Promise.all([
    api("/api/books"),
    api("/api/tasks"),
    api("/api/clubs"),
    api("/api/settings"),
    api("/api/maintenance"),
    api("/api/profiles"),
  ]);
  const first = !workspace;
  workspace = { books, tasks, clubs, settings, maintenance, profiles };
  setCurrency(settings.value.currency);
  applyTheme(settings.theme);
  renderProfiles(profiles);
  $("nav-overall").hidden = (profiles?.items?.length ?? 0) < 2;
  renderApiUsage(settings);
  $("nav-gmail").hidden = !Boolean(settings.email_scanner?.enabled);
  const dailySummary = settings.daily_offers ?? { configured_count: 0, remaining_today: 0 };
  const dailyOptIn = settings.value?.daily_offers_enabled ?? true;
  $("nav-daily").hidden = !(dailyOptIn && dailySummary.configured_count > 0);
  setCountBadge("nav-daily-count", dailySummary.remaining_today ?? 0);
  bookies.configure(workspace);
  tasksView.render(workspace);
  renderClubs(workspace);
  gmailView.configure(workspace);
  settingsView.render(workspace);
  calculatorsView.configure(workspace);
  matcher.configure(workspace, first || resetMatcher);
}

async function enter() {
  access = await api("/api/session");
  await reload({ resetMatcher: true });
  $("setup").hidden = true;
  $("signin").hidden = true;
  $("workspace").hidden = false;
  $("nav").hidden = false;
  $("logout").hidden = access.gateway || access.local || access.open;
  await showPage();
}

function hideWorkspaceChrome() {
  workspace = null;
  access = null;
  userPaneOpen = false;
  renamingUserId = null;
  $("workspace").hidden = true;
  $("nav").hidden = true;
  $("nav-user-menu").hidden = true;
  $("user-pane-list").replaceChildren();
  $("user-pane").hidden = true;
  $("nav-api-usage").hidden = true;
  $("nav-api-toggle").replaceChildren();
  $("api-pane-list").replaceChildren();
  $("api-pane").hidden = true;
  $("logout").hidden = true;
  $("password").value = "";
}

let setupCredentialsRequired = false;

function evaluatePasswordStrength(password, username) {
  const len = Array.from(password).length;
  const hasLower = /[a-z]/.test(password);
  const hasUpper = /[A-Z]/.test(password);
  const hasDigit = /\d/.test(password);
  const hasSymbol = /[^A-Za-z0-9]/.test(password);
  const classes = Number(hasLower) + Number(hasUpper) + Number(hasDigit) + Number(hasSymbol);
  const trimmedUser = (username || "").trim().toLowerCase();
  const containsUser = trimmedUser.length >= 3 && password.toLowerCase().includes(trimmedUser);
  const passesCloud = !containsUser && ((len >= 16 && classes >= 2) || (len >= 12 && classes >= 3));

  if (len === 0) return { score: 0, label: "", passesCloud: false };
  if (containsUser) return { score: 1, label: "Weak — do not include your username", passesCloud: false };
  if (passesCloud && (len >= 16 || classes === 4)) return { score: 4, label: "Strong password", passesCloud: true };
  if (passesCloud) return { score: 3, label: "Good password", passesCloud: true };
  if (len >= 8 && classes >= 2) return { score: 2, label: "Fair — use 12+ chars with 3 types (upper, lower, number, symbol)", passesCloud: false };
  return { score: 1, label: "Weak — use 12+ chars with a mix of letters, numbers, and symbols", passesCloud: false };
}

function updateSetupStrength() {
  const password = $("setup-password").value;
  const wrap = $("setup-strength");
  if (!password) {
    wrap.hidden = true;
    return;
  }
  const result = evaluatePasswordStrength(password, $("setup-username").value);
  $("setup-strength-meter").value = result.score;
  $("setup-strength-text").textContent = result.label;
  wrap.hidden = false;
}

async function showAuthScreen() {
  hideWorkspaceChrome();
  let status = { setup_required: false, username_required: false, credentials_required: false };
  try {
    status = await api("/api/setup/status");
  } catch {}
  if (status.setup_required) {
    setupCredentialsRequired = Boolean(status.credentials_required);
    $("setup-username").required = setupCredentialsRequired;
    $("setup-password").required = setupCredentialsRequired;
    $("setup-password-confirm").required = setupCredentialsRequired;
    $("setup-username").placeholder = setupCredentialsRequired ? "e.g. alex" : "Optional — e.g. alex";
    $("setup-password").placeholder = setupCredentialsRequired ? "12+ chars (mix of letters, numbers, symbols)" : "Optional — leave blank for no password";
    $("setup-password-confirm").placeholder = setupCredentialsRequired ? "Re-enter password" : "Optional";
    $("setup-creds-hint").textContent = setupCredentialsRequired
      ? "Cloud deployment requires a username and a strong password (12+ chars with 3 types, or a 16+ char passphrase)."
      : "Optional on local installs — leave password blank to open your workspace without a sign-in screen.";
    updateSetupStrength();
    $("setup").hidden = false;
    $("signin").hidden = true;
  } else {
    $("setup").hidden = true;
    $("signin").hidden = false;
    const needUser = Boolean(status.username_required);
    $("login-username-label").hidden = !needUser;
    $("login-username").required = needUser;
  }
}

function showSignIn() {
  showAuthScreen();
}

async function showPage() {
  if (!$("workspace").hidden) {
    const requested = location.hash.slice(1).split("?")[0];
    const emailEnabled = Boolean(workspace?.settings?.email_scanner?.enabled);
    const dailyOptIn = workspace?.settings?.value?.daily_offers_enabled ?? true;
    const dailyEnabled = dailyOptIn && (workspace?.settings?.daily_offers?.configured_count ?? 0) > 0;
    const allowed = pages.includes(requested)
      && (requested !== "gmail" || emailEnabled)
      && (requested !== "daily" || dailyEnabled);
    const page = allowed ? requested : "summaries";
    for (const id of pages) {
      $(id).hidden = id !== page;
      const link = $("nav").querySelector("a[href='#" + id + "']");
      if (id === page) link.setAttribute("aria-current", "page");
      else link.removeAttribute("aria-current");
    }
    if (page === "overall") await renderOverall();
    if (page === "bookies") await bookies.load();
    if (page === "calculators") calculatorsView.computeNow();
    if (page === "daily") await dailyView.load();
    if (page === "gmail") await gmailView.load();
    if (page === "history") await renderHistory();
    if (page === "summaries") await renderSummaries();
  }
}

syncHeaderOffset();
if (topHeader && typeof ResizeObserver === "function") {
  new ResizeObserver(syncHeaderOffset).observe(topHeader);
}
window.addEventListener("resize", syncHeaderOffset);
window.addEventListener("scroll", syncHeaderOffset, { passive: true });
window.addEventListener("hashchange", showPage);
window.addEventListener("session-expired", showSignIn);
$("nav-api-toggle").addEventListener("click", () => setApiPaneOpen(!apiPaneOpen));
$("api-pane-close").addEventListener("click", () => setApiPaneOpen(false));
$("nav-user-toggle").addEventListener("click", () => setUserPaneOpen(!userPaneOpen));
$("user-pane-close").addEventListener("click", () => setUserPaneOpen(false));
$("user-pane-overall").addEventListener("click", () => {
  setUserPaneOpen(false);
  location.hash = "overall";
  window.scrollTo(0, 0);
});
$("user-pane").addEventListener("click", event => event.stopPropagation());
document.addEventListener("click", event => {
  if (!userPaneOpen) return;
  const pane = $("user-pane");
  const menu = $("nav-user-menu");
  const path = typeof event.composedPath === "function" ? event.composedPath() : [];
  const inside = path.includes(pane) || path.includes(menu)
    || pane.contains(event.target) || menu.contains(event.target);
  if (!inside) {
    setUserPaneOpen(false);
  }
});
document.addEventListener("keydown", event => {
  if (event.key === "Escape") {
    if (!$("api-pane").hidden) setApiPaneOpen(false);
    if (!$("user-pane").hidden) setUserPaneOpen(false);
  }
});
submit("user-add-form", "user-pane-status", async () => {
  const name = $("user-add-name").value;
  const book_seed = $("user-add-seed").value;
  const updated = await api("/api/profiles", "POST", { name, book_seed, switch_to: true });
  $("user-add-name").value = "";
  await applyProfileSwitch(updated, "Added and switched to " + updated.active_name + ".");
});
$("api-pane").querySelector("a").addEventListener("click", () => {
  settingsView.openTab("apis");
  if (window.innerWidth <= 820) setApiPaneOpen(false);
});
const setupCommissions = { smarkets: "2", betfair_ex_uk: "5", matchbook: "2" };
$("setup-exchange").addEventListener("change", () => {
  $("setup-commission").value = setupCommissions[$("setup-exchange").value] ?? "2";
});
$("setup-provider").addEventListener("change", () => {
  $("setup-api-key-label").hidden = $("setup-provider").value === "manual";
});
$("setup-password").addEventListener("input", updateSetupStrength);
$("setup-username").addEventListener("input", updateSetupStrength);
submit("setup-form", "setup-status", async () => {
  const username = $("setup-username").value;
  const password = $("setup-password").value;
  if (password !== $("setup-password-confirm").value) {
    throw new Error("Passwords do not match.");
  }
  if (setupCredentialsRequired) {
    if (!username.trim()) throw new Error("Enter a username before finishing setup.");
    const strength = evaluatePasswordStrength(password, username);
    if (!strength.passesCloud) throw new Error(strength.label || "Choose a stronger password.");
  }
  await api("/api/setup", "POST", {
    username,
    password,
    currency: $("setup-currency").value,
    exchange: $("setup-exchange").value,
    commission: Number($("setup-commission").value),
    provider: $("setup-provider").value,
    api_key: $("setup-provider").value === "manual" ? "" : $("setup-api-key").value,
    auto_log_profit: $("setup-auto-log").checked,
  });
  $("setup-form").reset();
  updateSetupStrength();
  notice("setup-status");
  await enter();
});
submit("login-form", "login-status", async () => {
  await api("/api/login", "POST", {
    username: $("login-username").value,
    password: $("password").value,
  });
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
