import {
  $, api, badge, bookName, button, element, goodBookOptions, money,
  notice, number, options, run, setCountBadge, submit,
} from "./ui.js";

const weekDateFmt = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", timeZone: "UTC" });

export function setupClubs({ reload, openTasks }) {
  $("club-qual-count").addEventListener("change", syncBetGroups);
  $("club-free-count").addEventListener("change", syncBetGroups);
  $("club-qual-stake").addEventListener("input", () => syncStakePresets("club-qual-stake", "club-qual-presets"));
  $("club-free-stake").addEventListener("input", () => syncStakePresets("club-free-stake", "club-free-presets"));
  $("club-qual-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("club-qual-stake").disabled) return;
    $("club-qual-stake").value = chip.dataset.stake;
    syncStakePresets("club-qual-stake", "club-qual-presets");
  });
  $("club-free-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip || $("club-free-stake").disabled) return;
    $("club-free-stake").value = chip.dataset.stake;
    syncStakePresets("club-free-stake", "club-free-presets");
  });

  submit("club-form", "club-status", async () => {
    const payload = clubInput();
    const total = payload.qualifying + payload.free;
    if (total === 0) {
      throw new Error("Choose at least 1 qualifying bet or free bet.");
    }
    await api("/api/clubs", "POST", payload);
    $("club-form").reset();
    syncBetGroups();
    await reload();
    notice("club-status", "Weekly bet club added.", "success");
  });

  syncBetGroups();

  return workspace => {
    const report = workspace.clubs;
    const book = $("club-book").value;
    const league = $("club-league").value;
    const bookies = goodBookOptions(workspace.books);
    options("club-book", bookies, bookies.length ? "Choose bookmaker" : "No Good bookies", book);
    options("club-league", workspace.settings.leagues, "Any league", league);

    if (report?.week_start && report?.week_end) {
      const range = formatUkDate(report.week_start) + " – " + formatUkDate(report.week_end);
      $("club-week-meta").textContent = "Week of " + range + " · Auto-adds to To-dos every Monday at 01:00 UK.";
    }

    const clubs = report?.clubs ?? [];
    setCountBadge("club-count", clubs.length);
    const rows = clubs.map(row => clubRow(row, workspace, reload, openTasks));
    $("club-list").replaceChildren(
      ...(rows.length ? rows : [element("li", "No weekly bet clubs yet. Add one on the right to start.", "empty-row")]),
    );
  };
}

function clubRow(row, workspace, reload, openTasks) {
  const club = row.value;
  const detail = element("div", null, "club-detail");

  const summary = [bookName(workspace, club.book)];
  if (club.qualifying > 0) {
    summary.push(club.qualifying + "× " + (club.qualifying_stake ? money(club.qualifying_stake) + " " : "") + "qualifying");
  }
  if (club.free > 0) {
    summary.push(club.free + "× " + (club.free_stake ? money(club.free_stake) + " " : "") + (club.free === 1 ? "free bet" : "free bets"));
  }
  detail.append(element("strong", club.title), element("span", summary.join(" · "), "muted"));

  const totalTarget = club.qualifying + club.free;
  const doneQual = Math.min(row.done_qualifying, club.qualifying);
  const doneFree = Math.min(row.done_free, club.free);
  const doneTotal = doneQual + doneFree;
  const openTotal = row.open_qualifying + row.open_free;
  const complete = totalTarget > 0 && doneTotal >= totalTarget;

  const badges = element("div", null, "badge-row");
  if (complete) {
    badges.append(badge("Complete", "good"));
  } else if (doneTotal > 0) {
    badges.append(badge("In progress (" + doneTotal + "/" + totalTarget + ")", "accent"));
  } else if (row.queued_this_week && openTotal > 0) {
    badges.append(badge("In to-dos (" + openTotal + " open)", "neutral"));
  } else if (row.queued_this_week) {
    badges.append(badge("Queued this week", "neutral"));
  } else {
    badges.append(badge("Next Mon 01:00 UK", "neutral"));
  }
  if (club.free > 0 && club.plan?.free_stake_returned) {
    badges.append(badge("Stake returned", "accent"));
  }
  for (const label of requirementLabels(club.plan?.filters)) {
    badges.append(badge(label, "neutral"));
  }
  detail.append(badges);

  const progress = element("div", null, "club-progress");
  const meter = document.createElement("meter");
  meter.className = "club-meter";
  meter.min = 0;
  meter.max = Math.max(1, totalTarget);
  meter.value = Math.min(doneTotal, Math.max(1, totalTarget));
  meter.setAttribute("aria-label", club.title + " weekly progress");

  const stats = [];
  if (club.qualifying > 0) stats.push("Qualifying " + row.done_qualifying + "/" + club.qualifying);
  if (club.free > 0) stats.push("Free bets " + row.done_free + "/" + club.free);
  if (openTotal > 0) stats.push(openTotal + " open in To-dos");
  progress.append(meter, element("span", stats.join(" · "), "muted small"));
  detail.append(progress);

  const note = club.note?.trim();
  if (note) {
    const preview = note.length > 110 ? note.slice(0, 107) + "…" : note;
    detail.append(element("span", preview, "muted"));
  }

  const actions = element("div", null, "actions row-actions");
  if (!row.queued_this_week) {
    const queue = button("Add to to-dos", () => run(queue, "club-list-status", async () => {
      const result = await api("/api/clubs/" + encodeURIComponent(row.id) + "/run", "POST");
      await reload();
      const msg = result.already_queued
        ? "This week's to-dos were already added."
        : "Added " + result.added + " to-dos for this week.";
      notice("club-list-status", msg, "success");
    }), "primary small");
    actions.append(queue);
  } else if (openTotal > 0) {
    actions.append(button("View to-dos", openTasks, "primary small"));
  }
  const remove = button("Remove", () => run(remove, "club-list-status", async () => {
    if (!window.confirm("Remove this weekly bet club?")) return;
    await api("/api/clubs/" + encodeURIComponent(row.id), "DELETE");
    await reload();
    notice("club-list-status", "Weekly bet club removed.", "success");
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

function formatUkDate(isoDate) {
  return weekDateFmt.format(new Date(isoDate + "T00:00:00Z"));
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
  const qual = Number($("club-qual-count").value) || 0;
  const free = Number($("club-free-count").value) || 0;
  $("club-qual-stake").disabled = qual === 0;
  $("club-free-stake").disabled = free === 0;
  $("club-returned-label").hidden = free === 0;
  syncStakePresets("club-qual-stake", "club-qual-presets");
  syncStakePresets("club-free-stake", "club-free-presets");

  const total = qual + free;
  const parts = [];
  if (qual > 0) parts.push(qual + " qualifying");
  if (free > 0) parts.push(free + (free === 1 ? " free bet" : " free bets"));
  const label = total === 0
    ? "Add bet club"
    : "Add bet club (" + parts.join(" + ") + ")";
  $("club-submit").textContent = label;
}

function clubInput() {
  const qualifying = Number($("club-qual-count").value) || 0;
  const free = Number($("club-free-count").value) || 0;
  return {
    book: $("club-book").value,
    title: $("club-title").value,
    note: $("club-note").value,
    qualifying,
    qualifying_stake: qualifying > 0 ? number("club-qual-stake") : null,
    free,
    free_stake: free > 0 ? number("club-free-stake") : null,
    plan: {
      league: $("club-league").value || null,
      due: null,
      free_stake_returned: free > 0 && $("club-returned").checked,
      filters: {
        min_back: number("club-min-back"),
        max_back: number("club-max-back"),
        max_liability: number("club-max-liability"),
        min_liquidity: number("club-min-liquidity"),
      },
    },
  };
}
