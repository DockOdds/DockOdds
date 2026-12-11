import {
  $, api, badge, bookName, button, dueBadge, element, goodBookOptions, modeName, money,
  notice, number, options, run, setCountBadge, submit,
} from "./ui.js";

export function setupTasks({ open, reload }) {
  $("task-mode").addEventListener("change", showStakeReturned);
  $("task-stake").addEventListener("input", syncStakePresets);
  $("task-stake-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip) return;
    $("task-stake").value = chip.dataset.stake;
    syncStakePresets();
  });

  submit("task-form", "task-status", async () => {
    await api("/api/tasks", "POST", taskInput());
    $("task-form").reset();
    showStakeReturned();
    syncStakePresets();
    await reload();
    notice("task-status", "To-do added.", "success");
  });

  return workspace => {
    const book = $("task-book").value;
    const league = $("task-league").value;
    const bookies = goodBookOptions(workspace.books);
    options("task-book", bookies, bookies.length ? "Choose bookmaker" : "No Good bookies", book);
    options("task-league", workspace.settings.leagues, "Any league", league);
    setCountBadge("task-count", workspace.tasks.length);
    setCountBadge("nav-tasks-count", workspace.tasks.length);
    const rows = workspace.tasks.map(row => taskRow(row, workspace, open, reload));
    $("task-list").replaceChildren(...(rows.length ? rows : [element("li", "No open to-dos. Add an offer on the right to start.", "empty-row")]));
  };
}

function taskRow(row, workspace, open, reload) {
  const task = row.value;
  const openable = task.format === "single" && task.mode !== "manual";
  const detail = element("div");
  const due = [task.plan.due, task.offer?.expiry].filter(Boolean).sort()[0];
  const summary = [bookName(workspace, task.book), task.stake && money(task.stake)].filter(Boolean);
  detail.append(element("strong", task.title), element("span", summary.join(" · "), "muted"));

  const badges = element("div", null, "badge-row");
  badges.append(badge(modeName(task.mode), task.mode === "freebet" ? "accent" : "neutral"));
  if (task.mode === "freebet" && task.plan.free_stake_returned) {
    badges.append(badge("Stake returned", "accent"));
  }
  const dueInfo = dueBadge(due);
  if (dueInfo) badges.append(badge(dueInfo.text, dueInfo.tone));
  for (const label of requirementLabels(task.plan.filters)) {
    badges.append(badge(label, "neutral"));
  }
  if (!openable) badges.append(badge("Separate bet format", "warn"));
  detail.append(badges);

  const note = task.note?.trim() || task.offer?.terms?.trim();
  if (note) {
    const preview = note.length > 110 ? note.slice(0, 107) + "…" : note;
    detail.append(element("span", preview, "muted"));
  }

  const actions = element("div", null, "actions row-actions");
  if (openable) actions.append(button("Open", () => open(row), "primary small"));
  const remove = button("Remove", () => run(remove, "task-status", async () => {
    if (!window.confirm("Remove this to-do?")) return;
    await api("/api/tasks/" + encodeURIComponent(row.id), "DELETE");
    await reload();
    notice("task-status", "To-do removed.", "success");
  }), "danger-ghost small");
  actions.append(remove);

  const item = element("li", null, "row");
  item.append(detail, actions);
  return item;
}

function requirementLabels(filters) {
  if (!filters) return [];
  const items = [];
  if (filters.min_back != null && filters.max_back != null) {
    items.push("Odds " + filters.min_back + "–" + filters.max_back);
  } else if (filters.min_back != null) {
    items.push("Min odds " + filters.min_back);
  } else if (filters.max_back != null) {
    items.push("Max odds " + filters.max_back);
  }
  if (filters.max_liability != null) items.push("Max liab " + money(filters.max_liability));
  if (filters.min_liquidity != null) items.push("Min liq " + money(filters.min_liquidity));
  return items;
}

function syncStakePresets() {
  const current = $("task-stake").value;
  for (const chip of $("task-stake-presets").querySelectorAll("button[data-stake]")) {
    chip.setAttribute("aria-pressed", String(chip.dataset.stake === current));
  }
}

function showStakeReturned() {
  $("task-returned-label").hidden = $("task-mode").value !== "freebet";
}

function taskInput() {
  const mode = $("task-mode").value;
  return {
    book: $("task-book").value, title: $("task-title").value, note: $("task-note").value,
    mode, stake: number("task-stake"),
    plan: {
      league: $("task-league").value || null, due: $("task-due").value || null,
      free_stake_returned: mode === "freebet" && $("task-returned").checked,
      filters: {
        min_back: number("min-back"), max_back: number("max-back"),
        max_liability: number("max-liability"), min_liquidity: number("min-liquidity"),
      },
    },
  };
}
