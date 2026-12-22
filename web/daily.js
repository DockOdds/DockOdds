import {
  $, api, badge, button, dateTime, element, notice, number, run, setCountBadge, submit,
} from "./ui.js";

const kindMeta = {
  spinner: ["Daily spinner", "accent"],
  free_game: ["Free game", "good"],
  daily_offer: ["Daily offer", "warn"],
  price_boost: ["Price boost", "neutral"],
};

const outcomeLabels = {
  done: "Done today",
  won_free_bet: "Won free bet",
  added_offer: "Offer added",
  skipped: "Skipped",
};

export function setupDailyOffers({ reload, openAddTodo }) {
  let board = null;
  let statusFilter = "pending";
  let kindFilter = "all";
  let activeItem = null;
  let revision = 0;

  function closeMenus(except = null) {
    for (const menu of $("daily-grid").querySelectorAll("details.daily-card-menu[open]")) {
      if (menu !== except) menu.open = false;
    }
  }

  document.addEventListener("click", event => {
    const inside = event.target.closest?.("details.daily-card-menu");
    closeMenus(inside || null);
  });
  document.addEventListener("keydown", event => {
    if (event.key === "Escape") closeMenus();
  });

  $("daily-status-filter").addEventListener("click", event => {
    const btn = event.target.closest("button[data-daily-status]");
    if (!btn) return;
    statusFilter = btn.dataset.dailyStatus || "pending";
    for (const tab of $("daily-status-filter").querySelectorAll("button[data-daily-status]")) {
      const active = tab.dataset.dailyStatus === statusFilter;
      tab.setAttribute("aria-pressed", String(active));
    }
    render();
  });

  $("daily-kind-filter").addEventListener("click", event => {
    const btn = event.target.closest("button[data-daily-kind]");
    if (!btn) return;
    kindFilter = btn.dataset.dailyKind || "all";
    for (const tab of $("daily-kind-filter").querySelectorAll("button[data-daily-kind]")) {
      const active = tab.dataset.dailyKind === kindFilter;
      tab.setAttribute("aria-pressed", String(active));
    }
    render();
  });

  function syncDialogFields() {
    const qualCount = Number($("daily-bet-qual-count").value) || 0;
    const freeCount = Number($("daily-bet-free-count").value) || 0;
    $("daily-bet-qual-stake").disabled = qualCount === 0;
    $("daily-bet-free-stake").disabled = freeCount === 0;
    $("daily-bet-returned-label").hidden = freeCount === 0;
  }

  $("daily-bet-qual-count").addEventListener("change", syncDialogFields);
  $("daily-bet-free-count").addEventListener("change", syncDialogFields);
  $("daily-bet-free-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-stake]");
    if (!chip) return;
    if ((Number($("daily-bet-free-count").value) || 0) === 0) {
      $("daily-bet-free-count").value = "1";
    }
    $("daily-bet-free-stake").value = chip.dataset.stake;
    syncDialogFields();
  });

  $("daily-bet-cancel").addEventListener("click", () => $("daily-bet-dialog").close());
  $("daily-bet-x").addEventListener("click", () => $("daily-bet-dialog").close());
  $("daily-bet-dialog").addEventListener("click", event => {
    if (event.target === $("daily-bet-dialog")) $("daily-bet-dialog").close();
  });

  $("daily-bet-open-full").addEventListener("click", () => {
    if (!activeItem) return;
    const item = activeItem;
    const qualCount = Number($("daily-bet-qual-count").value) || 0;
    const freeCount = Number($("daily-bet-free-count").value) || 0;
    $("daily-bet-dialog").close();
    openAddTodo?.({
      bookId: item.book,
      bookLabel: item.book_name,
      offer: {
        title: $("daily-bet-title").value.trim() || item.offer.title,
        qualifying_count: qualCount,
        qualifying_stake: qualCount > 0 ? number("daily-bet-qual-stake") : null,
        qualifying_min_odds: number("daily-bet-min-odds"),
        free_count: freeCount,
        free_stake: freeCount > 0 ? number("daily-bet-free-stake") : null,
        stake_returned: freeCount > 0 && $("daily-bet-returned").checked,
        terms: $("daily-bet-note").value.trim() || item.offer.notes || "",
      },
    });
  });

  submit("daily-bet-form", "daily-bet-status", async () => {
    if (!activeItem) return;
    const qualCount = Number($("daily-bet-qual-count").value) || 0;
    const freeCount = Number($("daily-bet-free-count").value) || 0;
    if (qualCount + freeCount === 0) {
      throw new Error("Choose at least 1 qualifying bet or free bet.");
    }
    const res = await api("/api/daily-offers/" + encodeURIComponent(activeItem.book) + "/bets", "POST", {
      title: $("daily-bet-title").value.trim() || null,
      qualifying_count: qualCount,
      qualifying_stake: qualCount > 0 ? number("daily-bet-qual-stake") : null,
      free_count: freeCount,
      free_stake: freeCount > 0 ? number("daily-bet-free-stake") : null,
      stake_returned: freeCount > 0 && $("daily-bet-returned").checked,
      min_odds: number("daily-bet-min-odds"),
      note: $("daily-bet-note").value.trim(),
      mark_done: $("daily-bet-mark-done").checked,
    });
    if (res?.skipped_negative_ev) {
      const evText = res.ev?.true_ev != null ? " (True EV £" + Number(res.ev.true_ev).toFixed(2) + ")" : "";
      throw new Error("Skipped: negative True EV based on your historical rates" + evText + ".");
    }
    const name = activeItem.book_name;
    $("daily-bet-dialog").close();
    await Promise.all([load(), reload({ resetMatcher: false })]);
    notice(
      "daily-status",
      "Added " + res.added + " bet(s) for " + name + " to To-dos" + (res.completion ? " and marked done for today." : "."),
      "success",
    );
  });

  function openBetDialog(item) {
    activeItem = item;
    $("daily-bet-form").reset();
    $("daily-bet-heading").textContent = item.book_name + " — " + item.offer.title;
    $("daily-bet-title").value = item.book_name + " — " + item.offer.title;
    $("daily-bet-qual-count").value = "0";
    $("daily-bet-qual-stake").value = "";
    $("daily-bet-free-count").value = "1";
    $("daily-bet-free-stake").value = "";
    $("daily-bet-returned").checked = false;
    $("daily-bet-min-odds").value = "";
    $("daily-bet-note").value = "";
    $("daily-bet-mark-done").checked = true;
    syncDialogFields();
    notice("daily-bet-status");
    $("daily-bet-dialog").showModal();
    $("daily-bet-free-stake").focus();
  }

  function renderCard(item) {
    const card = element("article", null, item.done_today ? "daily-card daily-card-done" : "daily-card");

    const head = element("div", null, "daily-card-head");
    const titleWrap = element("div");
    titleWrap.append(
      element("h3", item.book_name),
      element("p", item.offer.title, "daily-card-title"),
    );
    const badges = element("div", null, "badge-row");
    const [kindLabel, kindTone] = kindMeta[item.offer.kind] ?? [item.offer.kind, "neutral"];
    badges.append(badge(kindLabel, kindTone));
    if (item.done_today) {
      const doneText = outcomeLabels[item.completion?.outcome] ?? "Done today";
      badges.append(badge(doneText, "good"));
    } else {
      badges.append(badge("To do", "neutral"));
    }
    const headSide = element("div", null, "daily-card-head-side");
    headSide.append(badges);

    const menu = element("details", null, "daily-card-menu");
    const trigger = element("summary", "⋯", "daily-menu-trigger");
    trigger.setAttribute("aria-label", "More actions for " + item.book_name);
    trigger.title = "More actions";
    const menuPanel = element("div", null, "daily-menu-panel");
    menuPanel.setAttribute("role", "menu");
    const removeBtn = button("Remove daily check", () => {
      menu.open = false;
      run(removeBtn, "daily-status", async () => {
        if (!window.confirm("Remove daily check for " + item.book_name + " (" + item.offer.title + ")? You can add it again anytime in Bookies.")) {
          return;
        }
        await api("/api/books/" + encodeURIComponent(item.book) + "/daily-offer", "DELETE");
        await Promise.all([load(), reload({ resetMatcher: false })]);
        notice("daily-status", "Removed daily check for " + item.book_name + ".", "success");
      });
    }, "daily-menu-item daily-menu-danger");
    removeBtn.setAttribute("role", "menuitem");
    menuPanel.append(removeBtn);
    menu.append(trigger, menuPanel);
    headSide.append(menu);

    head.append(titleWrap, headSide);
    card.append(head);

    if (item.offer.notes) {
      card.append(element("p", item.offer.notes, "muted small daily-card-notes"));
    }
    if (item.done_today && item.completion?.completed_at) {
      const noteText = item.completion.note ? " · " + item.completion.note : "";
      card.append(element("p", "Completed " + dateTime(item.completion.completed_at) + noteText, "muted small"));
    }

    const actions = element("div", null, "daily-card-actions");
    if (item.offer.url) {
      const link = element("a", "Open offer ↗", "calc-link");
      link.href = item.offer.url;
      link.target = "_blank";
      link.rel = "noopener noreferrer";
      actions.append(link);
    }

    const addBtn = button("Add free / quali bet", () => openBetDialog(item), "primary small");
    actions.append(addBtn);

    if (item.done_today) {
      const undoBtn = button("Undo", () => run(undoBtn, "daily-status", async () => {
        await api("/api/daily-offers/" + encodeURIComponent(item.book) + "/done", "DELETE");
        await Promise.all([load(), reload({ resetMatcher: false })]);
        notice("daily-status", "Reopened " + item.book_name + " for today.", "info");
      }), "small");
      actions.append(undoBtn);
    } else {
      const doneBtn = button("Mark as done", () => run(doneBtn, "daily-status", async () => {
        await api("/api/daily-offers/" + encodeURIComponent(item.book) + "/done", "POST", { outcome: "done" });
        await Promise.all([load(), reload({ resetMatcher: false })]);
        notice("daily-status", "Marked " + item.book_name + " (" + item.offer.title + ") done for today.", "success");
      }), "small");
      actions.append(doneBtn);
    }

    card.append(actions);
    return card;
  }

  function render() {
    if (!board) return;
    $("daily-summary").textContent = board.date + " · " + board.remaining_today + " remaining · " + board.done_today + " of " + board.total + " done today";
    setCountBadge("daily-remaining-count", board.remaining_today);
    setCountBadge("nav-daily-count", board.remaining_today);

    const visible = (board.items ?? []).filter(item => {
      if (statusFilter === "pending" && item.done_today) return false;
      if (statusFilter === "done" && !item.done_today) return false;
      if (kindFilter !== "all" && item.offer.kind !== kindFilter) return false;
      return true;
    });

    if (!visible.length) {
      const msg = board.total === 0
        ? "No bookmakers have daily spinners or offers configured yet. Add them from Bookies."
        : statusFilter === "pending" && board.remaining_today === 0
          ? "All " + board.total + " daily offers are done for today!"
          : "No daily offers match the current filter.";
      $("daily-grid").replaceChildren(element("p", msg, "empty-row"));
      return;
    }

    $("daily-grid").replaceChildren(...visible.map(renderCard));
  }

  async function load() {
    const started = ++revision;
    try {
      const next = await api("/api/daily-offers");
      if (started !== revision) return;
      board = next;
      render();
    } catch (error) {
      if (started === revision) notice("daily-status", error.message, true);
    }
  }

  return { load };
}
