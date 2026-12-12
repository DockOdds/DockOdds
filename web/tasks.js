import {
  $, api, badge, bookName, button, dueBadge, element, goodBookOptions, modeName, money,
  notice, number, options, run, setCountBadge, submit,
} from "./ui.js";

export function setupTasks({ open, reload }) {
  $("task-qual-count").addEventListener("change", syncBetGroups);
  $("task-free-count").addEventListener("change", syncBetGroups);
  $("task-qual-stake").addEventListener("input", () => syncStakePresets("task-qual-stake", "task-qual-presets"));
  $("task-free-stake").addEventListener("input", () => syncStakePresets("task-free-stake", "task-free-presets"));
  $("task-qual-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("task-qual-stake").disabled) return;
    $("task-qual-stake").value = chip.dataset.stake;
    syncStakePresets("task-qual-stake", "task-qual-presets");
  });
  $("task-free-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("task-free-stake").disabled) return;
    $("task-free-stake").value = chip.dataset.stake;
    syncStakePresets("task-free-stake", "task-free-presets");
  });

  submit("task-form", "task-status", async () => {
    const payload = taskBatchInput();
    const total = payload.qualifying_count + payload.free_count;
    if (total === 0) {
      throw new Error("Choose at least 1 qualifying bet or free bet.");
    }
    const created = await api("/api/tasks/batch", "POST", payload);
    $("task-form").reset();
    syncBetGroups();
    await reload();
    const count = created?.length ?? total;
    notice("task-status", count === 1 ? "To-do added." : "Added " + count + " to-dos.", "success");
  });

  syncBetGroups();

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

function syncStakePresets(inputId, groupId) {
  const input = $(inputId);
  const current = input.value;
  for (const chip of $(groupId).querySelectorAll("button[data-stake]")) {
    chip.disabled = input.disabled;
    chip.setAttribute("aria-pressed", String(!input.disabled && chip.dataset.stake === current));
  }
}

function syncBetGroups() {
  const qual = Number($("task-qual-count").value) || 0;
  const free = Number($("task-free-count").value) || 0;
  $("task-qual-stake").disabled = qual === 0;
  $("task-free-stake").disabled = free === 0;
  $("task-returned-label").hidden = free === 0;
  syncStakePresets("task-qual-stake", "task-qual-presets");
  syncStakePresets("task-free-stake", "task-free-presets");

  const total = qual + free;
  const parts = [];
  if (qual > 0) parts.push(qual + " qualifying");
  if (free > 0) parts.push(free + (free === 1 ? " free bet" : " free bets"));
  const label = total === 0
    ? "Add to-do"
    : total === 1
      ? "Add 1 " + parts[0] + " to-do"
      : "Add " + total + " to-dos (" + parts.join(" + ") + ")";
  $("task-submit").textContent = label;
}

function taskBatchInput() {
  const qualifying_count = Number($("task-qual-count").value) || 0;
  const free_count = Number($("task-free-count").value) || 0;
  return {
    book: $("task-book").value,
    title: $("task-title").value,
    note: $("task-note").value,
    qualifying_count,
    qualifying_stake: qualifying_count > 0 ? number("task-qual-stake") : null,
    free_count,
    free_stake: free_count > 0 ? number("task-free-stake") : null,
    plan: {
      league: $("task-league").value || null,
      due: $("task-due").value || null,
      free_stake_returned: free_count > 0 && $("task-returned").checked,
      filters: {
        min_back: number("min-back"),
        max_back: number("max-back"),
        max_liability: number("max-liability"),
        min_liquidity: number("min-liquidity"),
      },
    },
  };
}
