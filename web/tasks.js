import { accaRules } from "./accas.js";
import {
  $, api, badge, bookName, button, dueBadge, element, goodBookOptions, modeName, money,
  notice, number, options, run, setCountBadge, signedMoney, submit,
} from "./ui.js";

export function setupTasks({ open, reload }) {
  setupFormat("task-qual");
  setupFormat("task-free");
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

  let latestWorkspace = null;
  let evByTaskId = new Map();
  let evRevision = 0;

  function renderTaskList(workspace) {
    const rows = workspace.tasks.map(row => taskRow(row, workspace, evByTaskId.get(row.id) ?? null, open, reload));
    $("task-list").replaceChildren(...(rows.length ? rows : [element("li", "No open to-dos. Add an offer on the right to start.", "empty-row")]));
  }

  function applyEvReport(report) {
    evByTaskId = new Map();
    for (const offer of report?.offers ?? []) {
      for (const id of offer.task_ids ?? []) {
        evByTaskId.set(id, offer.ev);
      }
    }
    const ratesNode = $("tasks-ev-rates");
    if (ratesNode && report?.rates) {
      ratesNode.textContent = formatEvRates(report.rates);
    }
    if (latestWorkspace) renderTaskList(latestWorkspace);
  }

  async function refreshEv() {
    const started = ++evRevision;
    try {
      const report = await api("/api/tasks/ev");
      if (started !== evRevision) return;
      applyEvReport(report);
    } catch {
      // Non-fatal: task list still renders normally without EV overlay.
    }
  }

  $("tasks-validate-ev")?.addEventListener("click", () => run($("tasks-validate-ev"), "task-ev-status", async () => {
    const report = await api("/api/tasks/validate-ev", "POST");
    applyEvReport(report);
    if (report.removed_tasks > 0) {
      await reload({ resetMatcher: false });
      notice(
        "task-ev-status",
        "Removed " + report.removed_tasks + " negative-EV to-do(s) across " + report.removed_offers + " offer(s).",
        "success",
      );
    } else {
      notice(
        "task-ev-status",
        report.evaluated_offers > 0
          ? "Checked " + report.evaluated_offers + " offer(s): all have positive true EV."
          : "No linked offers with complete stakes to prune.",
        "info",
      );
    }
  }));

  syncBetGroups();

  return workspace => {
    latestWorkspace = workspace;
    const book = $("task-book").value;
    const league = $("task-league").value;
    const bookies = goodBookOptions(workspace.books);
    options("task-book", bookies, bookies.length ? "Choose bookmaker" : "No Good bookies", book);
    options("task-league", workspace.settings.leagues, "Any league", league);
    setCountBadge("task-count", workspace.tasks.length);
    setCountBadge("nav-tasks-count", workspace.tasks.length);
    renderTaskList(workspace);
    refreshEv();
  };
}

function formatBucketRate(label, bucket) {
  if (!bucket) return null;
  const sign = bucket.rate_pct > 0 ? "+" : "";
  const basis = bucket.from_history ? bucket.sample_size + " logged" : "default";
  return label + " " + sign + bucket.rate_pct.toFixed(1) + "% (" + basis + ")";
}

function formatEvRates(rates) {
  const parts = [
    formatBucketRate("Quali single", rates.qualifying_single),
    formatBucketRate("Quali acca", rates.qualifying_acca),
    formatBucketRate("Free SNR", rates.freebet_single_snr),
    formatBucketRate("Free SR", rates.freebet_single_sr),
    formatBucketRate("Free acca", rates.freebet_acca),
  ].filter(Boolean);
  return "True EV rates: " + parts.join(" · ");
}

function taskRow(row, workspace, offerEv, open, reload) {
  const task = row.value;
  const acca = task.format === "accumulator";
  const openable = (task.format === "single" || acca) && task.mode !== "manual";
  const detail = element("div");
  const due = [task.plan.due, task.offer?.expiry].filter(Boolean).sort()[0];
  const summary = [bookName(workspace, task.book), task.stake && money(task.stake)].filter(Boolean);
  detail.append(element("strong", task.title), element("span", summary.join(" · "), "muted"));

  const badges = element("div", null, "badge-row");
  badges.append(badge(modeName(task.mode), task.mode === "freebet" ? "accent" : "neutral"));
  if (acca) {
    const rules = task.acca;
    badges.append(badge(rules ? rules.legs + "-leg acca" : "Acca", "accent"));
    if (rules?.min_combined > 1) badges.append(badge("Combined ≥ " + rules.min_combined));
    if (rules?.max_gap != null) badges.append(badge("Gap ≤ " + rules.max_gap));
  }
  if (task.mode === "freebet" && task.plan.free_stake_returned) {
    badges.append(badge("Stake returned", "accent"));
  }
  if (task.offer_group) {
    badges.append(badge("Linked offer", "good"));
  }
  if (offerEv?.evaluable) {
    badges.append(badge("True EV " + signedMoney(offerEv.true_ev), offerEv.profitable ? "good" : "bad"));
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
  if (openable) actions.append(button(acca ? "Open acca" : "Open", () => open(row), "primary small"));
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

// Clone the matcher controls before any to-do locks them to its saved values.
function setupFormat(group) {
  const selector = $(group + "-format");
  const fields = selector.closest(".fields");
  const legs = $("acca-legs-label").cloneNode(true);
  const filters = $("acca-filters").cloneNode(true);
  for (const container of [legs, filters]) {
    container.id = group + "-" + container.id;
    for (const field of container.querySelectorAll("[id]")) field.id = group + "-" + field.id;
  }
  fields.append(legs);
  $(group + "-presets").after(filters);
  selector.addEventListener("change", syncBetGroups);
}

function syncFormat(group, count) {
  const selector = $(group + "-format");
  selector.disabled = count === 0;
  const active = count > 0 && selector.value === "accumulator";
  $(group + "-acca-legs-label").hidden = !active;
  $(group + "-acca-filters").hidden = !active;
  $(group + "-acca-filters").disabled = !active;
  return active;
}

function syncBetGroups() {
  const qual = Number($("task-qual-count").value) || 0;
  const free = Number($("task-free-count").value) || 0;
  $("task-qual-stake").disabled = qual === 0;
  $("task-free-stake").disabled = free === 0;
  $("task-returned-label").hidden = free === 0;
  const qualifyingAcca = syncFormat("task-qual", qual);
  const freeAcca = syncFormat("task-free", free);
  $("task-acca-terms").hidden = !qualifyingAcca && !freeAcca;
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
    qualifying_acca: $("task-qual-acca-filters").disabled ? null : accaRules("task-qual-"),
    free_count,
    free_stake: free_count > 0 ? number("task-free-stake") : null,
    free_acca: $("task-free-acca-filters").disabled ? null : accaRules("task-free-"),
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
