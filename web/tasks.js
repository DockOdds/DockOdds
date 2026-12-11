import { $, api, bookName, goodBookOptions, button, element, modeName, money, notice, options, run, submit } from "./ui.js";

export function setupTasks({ open, reload }) {
  const cards = ["qualifying", "freebet"].map(mode => setupTaskCard(mode, reload));

  return workspace => {
    for (const render of cards) render(workspace);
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

function setupTaskCard(mode, reload) {
  const form = $(mode + "-task-form");
  const status = mode + "-task-status";
  const freebet = mode === "freebet";
  form.append($("task-fields").content.cloneNode(true));
  const fields = form.elements;
  fields.book.id = mode + "-task-book";
  fields.league.id = mode + "-task-league";
  if (freebet) {
    form.querySelector("[data-freebet-only]").hidden = false;
    form.querySelector("[data-stake-label]").textContent = "Free bet amount (£)";
    fields.stake.required = true;
  }
  const save = form.querySelector("button");
  save.textContent = freebet ? "Add free bet to-do" : "Add qualifying to-do";
  submit(form.id, status, async () => {
    await api("/api/tasks", "POST", taskInput(fields, mode));
    form.reset();
    await reload();
    notice(status, "To-do added.");
  });
  return workspace => {
    const books = goodBookOptions(workspace.books);
    options(fields.book.id, books, books.length ? "Choose bookmaker" : "No Good bookies", fields.book.value);
    options(fields.league.id, workspace.settings.leagues, "Any league", fields.league.value);
    save.disabled = books.length === 0;
  };
}

function taskInput(fields, mode) {
  const amount = name => fields[name].value === "" ? null : fields[name].valueAsNumber;
  return {
    book: fields.book.value, title: fields.title.value, note: fields.note.value,
    mode, stake: amount("stake"),
    plan: {
      league: fields.league.value || null, due: fields.due.value || null,
      free_stake_returned: mode === "freebet" && fields.stake_returned.checked,
      filters: {
        min_back: amount("min_back"), max_back: amount("max_back"),
        max_liability: amount("max_liability"), min_liquidity: amount("min_liquidity"),
      },
    },
  };
}
