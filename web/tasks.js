import { $, api, bookName, goodBookOptions, button, element, modeName, money, notice, number, options, run, submit } from "./ui.js";

export function setupTasks({ open, reload }) {
  $("task-mode").addEventListener("change", showStakeReturned);
  submit("task-form", "task-status", async () => {
    await api("/api/tasks", "POST", taskInput());
    $("task-form").reset();
    showStakeReturned();
    await reload();
    notice("task-status", "To-do added.");
  });

  return workspace => {
    const book = $("task-book").value;
    const league = $("task-league").value;
    const bookies = goodBookOptions(workspace.books);
    options("task-book", bookies, bookies.length ? "Choose bookmaker" : "No Good bookies", book);
    options("task-league", workspace.settings.leagues, "Any league", league);
    const rows = workspace.tasks.map(row => {
      const task = row.value;
      const openable = task.format === "single" && task.mode !== "manual";
      const title = element("div");
      const due = [task.plan.due, task.offer?.expiry].filter(Boolean).sort()[0];
      const summary = [bookName(workspace, task.book), modeName(task.mode), task.stake && money(task.stake), due && "Due " + due].filter(Boolean);
      title.append(element("strong", task.title), element("span", summary.join(" · "), "muted"));
      if (!openable) title.append(element("span", "Separate bet format", "muted"));
      const actions = element("div", null, "actions row-actions");
      if (openable) actions.append(button("Open", () => open(row), "small"));
      const remove = button("Remove", () => run(remove, "task-status", async () => {
        if (!window.confirm("Remove this to-do?")) return;
        await api("/api/tasks/" + encodeURIComponent(row.id), "DELETE");
        await reload();
        notice("task-status", "To-do removed.");
      }), "small");
      actions.append(remove);
      const item = element("li", null, "row");
      item.append(title, actions);
      return item;
    });
    $("task-list").replaceChildren(...(rows.length ? rows : [element("li", "No open to-dos.", "muted")]));
  };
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
