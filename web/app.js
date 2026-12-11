import { setupBookies } from "./bookies.js";
import { setupLedger } from "./ledger.js";
import { setupMatcher } from "./matches.js";
import { setupSettings } from "./settings.js";
import { setupSummaries } from "./summaries.js";
import { setupTasks } from "./tasks.js";
import { $, api, notice, run, setCountBadge, submit } from "./ui.js";

const pages = ["bookies", "matches", "tasks", "history", "summaries", "settings"];
let workspace;
let access;
const renderHistory = setupLedger(() => workspace);
const renderSummaries = setupSummaries(() => workspace);

const matcher = setupMatcher({ onLogged: () => reload({ resetMatcher: true }) });
const bookies = setupBookies({ reload, openMatcher: (book, league, pick = null) => {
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
  const [books, tasks, settings, ledger, maintenance] = await Promise.all([
    api("/api/books"), api("/api/tasks"), api("/api/settings"), api("/api/ledger"), api("/api/maintenance"),
  ]);
  const first = !workspace;
  workspace = { books, tasks, settings, maintenance };
  setCountBadge("nav-history-count", ledger.open.length + ledger.withdrawals.length);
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
  $("logout").hidden = true;
  $("password").value = "";
}

async function showPage() {
  if (!$("workspace").hidden) {
    const requested = location.hash.slice(1);
    const page = pages.includes(requested) ? requested : "bookies";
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
