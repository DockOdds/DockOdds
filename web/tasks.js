import { accaRules } from "./accas.js";
import {
  $, api, badge, bookName, button, currencySymbol, dueBadge, element, goodBookOptions, modeName,
  money, newRequestId, notice, number, options, run, setCountBadge, signedMoney, submit,
  todoTitleWithBook,
} from "./ui.js";

export function setupTasks({ open, reload }) {
  setupFormat("task-qual");
  setupFormat("task-free");
  setupFormat("task-boost");
  $("task-qual-count").addEventListener("change", syncBetGroups);
  $("task-free-count").addEventListener("change", syncBetGroups);
  $("task-boost-count").addEventListener("change", syncBetGroups);
  $("task-qual-stake").addEventListener("input", () => syncStakePresets("task-qual-stake", "task-qual-presets"));
  $("task-free-stake").addEventListener("input", () => syncStakePresets("task-free-stake", "task-free-presets"));
  $("task-boost-stake").addEventListener("input", () => syncStakePresets("task-boost-stake", "task-boost-presets"));
  $("task-boost-pct").addEventListener("input", () => syncBoostPresets("task-boost-pct", "task-boost-pct-presets"));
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
  $("task-boost-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("task-boost-stake").disabled) return;
    $("task-boost-stake").value = chip.dataset.stake;
    syncStakePresets("task-boost-stake", "task-boost-presets");
  });
  $("task-boost-pct-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-boost]");
    if (!chip || $("task-boost-pct").disabled) return;
    $("task-boost-pct").value = chip.dataset.boost;
    syncBoostPresets("task-boost-pct", "task-boost-pct-presets");
  });

  let latestWorkspace = null;
  let evByTaskId = new Map();
  let evRevision = 0;
  let pendingWelcome = null;

  submit("task-form", "task-status", async () => {
    const payload = taskBatchInput(pendingWelcome?.offerGroup ?? null);
    const total = payload.qualifying_count + payload.free_count + payload.boost_count;
    if (total === 0) {
      throw new Error("Choose at least 1 qualifying, free, or boosted bet.");
    }
    const created = await api("/api/tasks/batch", "POST", payload);
    const completedWelcome = pendingWelcome;
    pendingWelcome = null;
    if (completedWelcome && payload.book === completedWelcome.bookId && completedWelcome.offer) {
      try {
        await api("/api/books/" + encodeURIComponent(completedWelcome.bookId) + "/welcome-offer", "PUT", {
          ...completedWelcome.offer,
          completed: true,
        });
      } catch {
        // Non-fatal: to-dos were already created and grouped.
      }
    }
    $("task-form").reset();
    syncBetGroups();
    await reload();
    const count = created?.length ?? total;
    notice("task-status", count === 1 ? "To-do added." : "Added " + count + " grouped to-dos.", "success");
  });

  function renderTaskList(workspace) {
    const items = buildTaskListItems(workspace, evByTaskId, open, reload);
    $("task-list").replaceChildren(...(items.length ? items : [element("li", "No open to-dos. Add an offer on the right to start.", "empty-row")]));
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

  function render(workspace) {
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
  }

  function prefillWelcomeOffer({ bookId, bookLabel, offer }) {
    $("task-form").reset();
    const bookSelect = $("task-book");
    if (bookId && ![...bookSelect.options].some(opt => opt.value === bookId)) {
      bookSelect.append(new Option(bookLabel || bookId, bookId));
    }
    bookSelect.value = bookId || "";
    $("task-title").value = [bookLabel, offer?.title].filter(Boolean).join(" — ");
    const qualCount = Math.min(10, Math.max(0, Number(offer?.qualifying_count) || 0));
    const freeCount = Math.min(10, Math.max(0, Number(offer?.free_count) || 0));
    $("task-qual-count").value = String(qualCount);
    $("task-qual-stake").value = offer?.qualifying_stake != null ? String(offer.qualifying_stake) : "";
    $("task-qual-format").value = "single";
    $("task-free-count").value = String(freeCount);
    $("task-free-stake").value = offer?.free_stake != null ? String(offer.free_stake) : "";
    $("task-free-format").value = "single";
    $("task-returned").checked = Boolean(offer?.stake_returned);
    $("min-back").value = offer?.qualifying_min_odds != null ? String(offer.qualifying_min_odds) : "";
    $("max-back").value = "";
    $("max-liability").value = "";
    $("min-liquidity").value = "";
    const reqDetails = $("task-form").querySelector("details");
    if (reqDetails) reqDetails.open = offer?.qualifying_min_odds != null;
    $("task-note").value = offer?.terms ?? "";
    pendingWelcome = {
      bookId,
      offer,
      offerGroup: "welcome-" + bookId + "-" + newRequestId().slice(0, 8),
    };
    syncBetGroups();
    notice(
      "task-status",
      "Loaded " + (bookLabel || "welcome") + " offer — review or adjust the bets and click Add to group them together.",
      "info",
    );
    $("task-form").scrollIntoView({ behavior: "smooth", block: "nearest" });
    $("task-title").focus();
  }

  return { render, prefillWelcomeOffer };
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

function buildTaskListItems(workspace, evByTaskId, open, reload) {
  const entries = [];
  const groups = new Map();
  for (const row of workspace.tasks) {
    const groupId = row.value.offer_group;
    if (groupId) {
      let bucket = groups.get(groupId);
      if (!bucket) {
        bucket = { kind: "group", id: groupId, rows: [] };
        groups.set(groupId, bucket);
        entries.push(bucket);
      }
      bucket.rows.push(row);
    } else {
      entries.push({ kind: "single", row });
    }
  }

  const output = [];
  for (const entry of entries) {
    if (entry.kind === "single" || entry.rows.length < 2) {
      const row = entry.kind === "single" ? entry.row : entry.rows[0];
      output.push(taskRow(row, workspace, evByTaskId.get(row.id) ?? null, open, reload, false));
      continue;
    }
    output.push(taskGroupCard(entry.rows, workspace, evByTaskId, open, reload));
  }
  return output;
}

function taskGroupCard(rows, workspace, evByTaskId, open, reload) {
  const ordered = [...rows].sort((a, b) => {
    const rank = mode => (mode === "qualifying" ? 0 : mode === "freebet" ? 1 : mode === "boost" ? 2 : 3);
    return rank(a.value.mode) - rank(b.value.mode);
  });
  const first = ordered[0].value;
  const qualCount = ordered.filter(r => r.value.mode === "qualifying").length;
  const freeCount = ordered.filter(r => r.value.mode === "freebet").length;
  const boostCount = ordered.filter(r => r.value.mode === "boost").length;
  const parts = [];
  if (first.book) parts.push(bookName(workspace, first.book));
  if (qualCount > 0) parts.push(qualCount + " qualifying");
  if (freeCount > 0) parts.push(freeCount + (freeCount === 1 ? " free bet" : " free bets"));
  if (boostCount > 0) parts.push(boostCount + (boostCount === 1 ? " boosted bet" : " boosted bets"));

  const head = element("div", null, "panel-head");
  const titleBox = element("div");
  titleBox.append(
    element("strong", todoTitleWithBook(workspace, first.book, first.offer_label || first.title)),
    element("span", parts.join(" · "), "muted small"),
  );
  const headBadges = element("div", null, "badge-row");
  headBadges.append(badge("Grouped offer", "good"));
  const groupEv = ordered.map(r => evByTaskId.get(r.id)).find(ev => ev?.evaluable);
  if (groupEv) {
    headBadges.append(badge("True EV " + signedMoney(groupEv.true_ev), groupEv.profitable ? "good" : "bad"));
  }
  head.append(titleBox, headBadges);

  const subList = element("ul", null, "rows stack-sm");
  subList.replaceChildren(...ordered.map(row => taskRow(row, workspace, null, open, reload, true)));

  const card = element("li", null, "task-group");
  card.append(head, subList);
  return card;
}

function taskRow(row, workspace, offerEv, open, reload, inGroup = false) {
  const task = row.value;
  const acca = task.format === "accumulator";
  const openable = (task.format === "single" || acca) && task.mode !== "manual";
  const detail = element("div");
  const due = [task.plan.due, task.offer?.expiry].filter(Boolean).sort()[0];
  const displayTitle = todoTitleWithBook(workspace, task.book, task.title);
  const summary = [bookName(workspace, task.book), task.stake && money(task.stake)].filter(Boolean);
  detail.append(element("strong", displayTitle), element("span", summary.join(" · "), "muted"));

  const badges = element("div", null, "badge-row");
  badges.append(badge(modeName(task.mode), task.mode === "freebet" ? "accent" : task.mode === "boost" ? "good" : "neutral"));
  if (task.mode === "boost" && task.plan.boost_pct != null) {
    badges.append(badge("+" + task.plan.boost_pct + "% boost", "good"));
  }
  if (acca) {
    const rules = task.acca;
    badges.append(badge(rules ? rules.legs + "-leg acca" : "Acca", "accent"));
    if (rules?.min_combined > 1) badges.append(badge("Combined ≥ " + rules.min_combined));
    if (rules?.max_gap != null) badges.append(badge("Gap ≤ " + rules.max_gap));
  }
  if (task.mode === "freebet" && task.plan.free_stake_returned) {
    badges.append(badge("Stake returned", "accent"));
  }
  if (task.offer_group && !inGroup) {
    badges.append(badge("Linked offer", "good"));
  }
  if (offerEv?.evaluable && !inGroup) {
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

  const editor = element("form", null, "task-stake-editor");
  editor.hidden = true;
  const stakeInput = element("input");
  stakeInput.type = "number";
  stakeInput.min = "0.01";
  stakeInput.max = "10000";
  stakeInput.step = "0.01";
  stakeInput.placeholder = "Stake (" + currencySymbol() + ")";
  stakeInput.setAttribute("aria-label", "Stake amount for " + task.title);
  stakeInput.value = task.stake != null ? String(task.stake) : "";

  const saveStake = button("Save", null, "primary small");
  saveStake.type = "submit";
  const cancelStake = button("Cancel", () => {
    editor.hidden = true;
    editStake.hidden = false;
  }, "small");

  const presets = element("div", null, "presets");
  const sym = currencySymbol();
  for (const amount of [1, 2, 5, 10, 20, 25]) {
    const chip = button(sym + amount, () => {
      stakeInput.value = String(amount);
      stakeInput.focus();
    }, "chip");
    chip.dataset.stake = String(amount);
    presets.append(chip);
  }

  const controls = element("div", null, "actions");
  controls.append(stakeInput, saveStake, cancelStake);
  editor.append(controls, presets);
  editor.addEventListener("keydown", event => {
    if (event.key === "Escape") {
      event.preventDefault();
      editor.hidden = true;
      editStake.hidden = false;
      editStake.focus();
    }
  });
  editor.addEventListener("submit", event => {
    event.preventDefault();
    run(saveStake, "task-status", async () => {
      const raw = stakeInput.value.trim();
      let stake = null;
      if (raw !== "") {
        const parsed = Number(raw);
        if (!Number.isFinite(parsed) || parsed < 0.01 || parsed > 10000) {
          throw new Error("Enter a positive stake between " + money(0.01) + " and " + money(10000) + ", or leave blank.");
        }
        stake = parsed;
      }
      const updated = await api("/api/tasks/" + encodeURIComponent(row.id) + "/stake", "PUT", { stake });
      await reload({ resetMatcher: false });
      notice(
        "task-status",
        updated.value.stake != null
          ? "Updated stake to " + money(updated.value.stake) + "."
          : "Cleared saved stake.",
        "success",
      );
    });
  });
  detail.append(editor);

  const editStake = button("Edit stake", () => {
    stakeInput.value = task.stake != null ? String(task.stake) : "";
    editor.hidden = false;
    editStake.hidden = true;
    stakeInput.focus();
    stakeInput.select();
  }, "small");
  actions.append(editStake);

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

function syncBoostPresets(inputId, groupId) {
  const input = $(inputId);
  const current = input.value;
  for (const chip of $(groupId).querySelectorAll("button[data-boost]")) {
    chip.disabled = input.disabled;
    chip.setAttribute("aria-pressed", String(!input.disabled && chip.dataset.boost === current));
  }
}

function syncBetGroups() {
  const qual = Number($("task-qual-count").value) || 0;
  const free = Number($("task-free-count").value) || 0;
  const boost = Number($("task-boost-count").value) || 0;
  $("task-qual-stake").disabled = qual === 0;
  $("task-free-stake").disabled = free === 0;
  $("task-boost-stake").disabled = boost === 0;
  $("task-boost-pct").disabled = boost === 0;
  $("task-returned-label").hidden = free === 0;
  const qualifyingAcca = syncFormat("task-qual", qual);
  const freeAcca = syncFormat("task-free", free);
  const boostAcca = syncFormat("task-boost", boost);
  $("task-acca-terms").hidden = !qualifyingAcca && !freeAcca && !boostAcca;
  syncStakePresets("task-qual-stake", "task-qual-presets");
  syncStakePresets("task-free-stake", "task-free-presets");
  syncStakePresets("task-boost-stake", "task-boost-presets");
  syncBoostPresets("task-boost-pct", "task-boost-pct-presets");

  const total = qual + free + boost;
  const parts = [];
  if (qual > 0) parts.push(qual + " qualifying");
  if (free > 0) parts.push(free + (free === 1 ? " free bet" : " free bets"));
  if (boost > 0) parts.push(boost + (boost === 1 ? " boosted bet" : " boosted bets"));
  const label = total === 0
    ? "Add to-do"
    : total === 1
      ? "Add 1 " + parts[0] + " to-do"
      : "Add " + total + " to-dos (" + parts.join(" + ") + ")";
  $("task-submit").textContent = label;
}

function taskBatchInput(offerGroup = null) {
  const qualifying_count = Number($("task-qual-count").value) || 0;
  const free_count = Number($("task-free-count").value) || 0;
  const boost_count = Number($("task-boost-count").value) || 0;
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
    boost_count,
    boost_stake: boost_count > 0 ? number("task-boost-stake") : null,
    boost_pct: boost_count > 0 ? number("task-boost-pct") : null,
    boost_acca: $("task-boost-acca-filters").disabled ? null : accaRules("task-boost-"),
    offer_group: offerGroup,
    plan: {
      league: $("task-league").value || null,
      due: $("task-due").value || null,
      free_stake_returned: free_count > 0 && $("task-returned").checked,
      boost_pct: boost_count > 0 ? number("task-boost-pct") : null,
      filters: {
        min_back: number("min-back"),
        max_back: number("max-back"),
        max_liability: number("max-liability"),
        min_liquidity: number("min-liquidity"),
      },
    },
  };
}
