import { setupBookies } from "./bookies.js";
import { setupMatcher } from "./matches.js";
import { setupSettings } from "./settings.js";
import { setupTasks } from "./tasks.js";
import { $, api, bookName, dateTime, element, modeName, money, notice, run, submit } from "./ui.js";

const pages = ["bookies", "matches", "tasks", "history", "settings"];
let workspace;
let access;

const matcher = setupMatcher({ onLogged: () => reload({ resetMatcher: true }) });
const bookies = setupBookies({ reload, openMatcher: (book, league) => {
  location.hash = "matches";
  matcher.openBook(book, league);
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
  const [books, tasks, settings] = await Promise.all([api("/api/books"), api("/api/tasks"), api("/api/settings")]);
  const first = !workspace;
  workspace = { books, tasks, settings };
  bookies.configure(workspace);
  renderTasks(workspace);
  if (first || resetMatcher) renderSettings(workspace);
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
    if (page === "history") {
      try {
        await renderHistory();
      } catch (error) {
        notice("history-status", error.message, true);
      }
    }
  }
}

async function renderHistory() {
  const bets = await api("/api/bets");
  if (!workspace) return;
  const rows = bets.map(({ value }) => {
    const row = element("li", null, "row");
    const details = element("div");
    details.append(
      element("strong", value.event),
      element("span", [value.selection, bookName(workspace, value.book), modeName(value.mode), dateTime(value.logged_at)].filter(Boolean).join(" · "), "muted"),
    );
    const amount = value.settlement?.net_pence ?? value.expected_pence;
    row.append(details, element("strong", amount == null ? "" : money(amount / 100), "amount"));
    return row;
  });
  $("bet-list").replaceChildren(...rows);
  notice("history-status", bets.length ? "" : "No bets logged yet.");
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
