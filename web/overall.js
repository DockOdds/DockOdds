import {
  $, amountClass, api, badge, button, dateTime, element, modeName, money, notice, options, run,
  setCountBadge, signedMoney,
} from "./ui.js";

const monthFormat = new Intl.DateTimeFormat("en-GB", { month: "short", year: "numeric", timeZone: "UTC" });
const pounds = pence => money(pence / 100);
const signedPounds = pence => signedMoney(pence / 100);

export function setupOverall({ onSwitchProfile }) {
  let revision = 0;
  let report = null;

  async function load() {
    const started = ++revision;
    notice("overall-status", "Loading overall multi-user view…", "info");
    try {
      const data = await api("/api/overall");
      if (revision !== started) return;
      render(data);
      notice("overall-status");
    } catch (error) {
      if (revision === started) notice("overall-status", error.message, true);
    }
  }

  function render(data) {
    report = data;
    const vis = data.visibility;
    const totals = data.totals;

    $("overall-subtitle").textContent =
      "Showing " + totals.included_users + " of " + totals.total_users
      + (totals.total_users === 1 ? " user" : " users")
      + " on the shared database"
      + (totals.hidden_bet_count ? " · " + totals.hidden_bet_count + " hidden " + (totals.hidden_bet_count === 1 ? "bet" : "bets") : "");

    renderVisibilityControls(data);
    renderTotals(totals, vis);
    renderUsers(data.users);
    renderMonths(data.months, vis);
    renderBets(data);
    renderTodos(data.todos, vis);
    renderBalances(data.balances, vis);
    renderWithdrawals(data.withdrawals, vis);
  }

  function renderVisibilityControls(data) {
    const vis = data.visibility;
    const userHost = $("overall-vis-users");
    const hiddenSet = new Set(vis.hidden_profiles ?? []);
    userHost.replaceChildren(...data.users.map(user => {
      const label = element("label", null, "check");
      const input = document.createElement("input");
      input.type = "checkbox";
      input.dataset.profileId = user.id;
      input.checked = !hiddenSet.has(user.id);
      label.append(input, document.createTextNode(user.name));
      return label;
    }));
    $("overall-vis-profit").checked = Boolean(vis.show_profit);
    $("overall-vis-bets").checked = Boolean(vis.show_bets);
    $("overall-vis-todos").checked = Boolean(vis.show_todos);
    $("overall-vis-balances").checked = Boolean(vis.show_balances);
    $("overall-vis-withdrawals").checked = Boolean(vis.show_withdrawals);
    $("overall-vis-hidden-bets").checked = Boolean(vis.include_hidden_bets);
  }

  function readVisibilityForm() {
    const hidden_profiles = [];
    for (const box of $("overall-vis-users").querySelectorAll("input[type='checkbox']")) {
      if (!box.checked && box.dataset.profileId) hidden_profiles.push(box.dataset.profileId);
    }
    return {
      hidden_profiles,
      show_profit: $("overall-vis-profit").checked,
      show_bets: $("overall-vis-bets").checked,
      show_todos: $("overall-vis-todos").checked,
      show_balances: $("overall-vis-balances").checked,
      show_withdrawals: $("overall-vis-withdrawals").checked,
      include_hidden_bets: $("overall-vis-hidden-bets").checked,
    };
  }

  function renderTotals(totals, vis) {
    const cards = [];
    if (vis.show_profit) {
      cards.push(
        ["Overall profit & loss", totals.total_pence, totals.settled_count + " settled · " + totals.open_count + " open", true],
        ["Settled P&L", totals.realised_pence, totals.settled_count + (totals.settled_count === 1 ? " bet" : " bets"), true],
        ["Open expected", totals.open_expected_pence, totals.open_count + (totals.open_count === 1 ? " open bet" : " open bets"), true],
      );
    }
    if (vis.show_balances) {
      const fb = totals.free_bet_pence > 0 ? " + " + pounds(totals.free_bet_pence) + " free bets" : "";
      cards.push(["Funded cash", totals.cash_pence, "Bookies & exchanges" + fb, false]);
    }
    if (vis.show_withdrawals) {
      cards.push(["To withdraw", totals.pending_withdrawal_pence, "Across included users", false]);
    }
    if (vis.show_todos) {
      cards.push(["Pending to-dos", null, totals.pending_todos_count + " across " + totals.included_users + (totals.included_users === 1 ? " user" : " users"), false, String(totals.pending_todos_count)]);
    }

    $("overall-totals").replaceChildren(...cards.map(([label, pence, meta, signed, rawText]) => {
      const cell = element("div");
      const value = pence != null ? pence / 100 : 0;
      const text = rawText ?? (signed ? signedMoney(value) : money(value));
      const cls = rawText ? "amount" : (signed ? amountClass(value) : "amount");
      cell.append(
        element("dt", label),
        element("dd", text, cls),
        element("span", meta, "muted"),
      );
      return cell;
    }));
  }

  function renderUsers(users) {
    const list = $("overall-users-list");
    if (!users.length) {
      list.replaceChildren(element("li", "No user profiles found.", "empty-row"));
      return;
    }
    list.replaceChildren(...users.map(user => {
      const row = element("li", null, "row");
      const detail = element("div", null, "grow");
      const head = element("div", null, "badge-row");
      head.append(element("strong", user.name));
      if (user.active) head.append(badge("Active", "good"));
      head.append(badge(user.included ? "Included" : "Hidden", user.included ? "neutral" : "warn"));

      const stats = [
        user.good_count + "/" + user.book_count + " good bookies",
        user.settled_count + " settled · " + user.open_count + " open",
        user.pending_todos_count + (user.pending_todos_count === 1 ? " to-do" : " to-dos"),
        pounds(user.cash_pence) + " cash",
      ];
      if (user.hidden_bet_count > 0) {
        stats.push(user.hidden_bet_count + " hidden " + (user.hidden_bet_count === 1 ? "bet" : "bets"));
      }
      detail.append(head, element("span", stats.join(" · "), "muted"));

      const actions = element("div", null, "actions row-actions");
      actions.append(element("strong", signedPounds(user.total_pence), amountClass(user.total_pence / 100)));
      if (!user.active) {
        const sw = button("Switch", () => run(sw, "overall-status", async () => {
          await onSwitchProfile(user.id, user.name);
        }), "small");
        actions.append(sw);
      }
      if (user.hidden_bet_count > 0) {
        const unhide = button("Show all bets", () => run(unhide, "overall-status", async () => {
          const updated = await api("/api/overall/bets/bulk-visibility", "PUT", { profile_id: user.id, hidden: false });
          render(updated);
          notice("overall-status", "All bets for " + user.name + " are now visible in Overall.", "success");
        }), "small");
        actions.append(unhide);
      }
      row.append(detail, actions);
      return row;
    }));
  }

  function renderMonths(months, vis) {
    const panel = $("overall-months-panel");
    panel.hidden = !vis.show_profit;
    if (!vis.show_profit) return;
    const list = $("overall-months-list");
    if (!months.length) {
      list.replaceChildren(element("li", "No visible bets logged yet.", "empty-row"));
      return;
    }
    const maxAbs = Math.max(1, ...months.map(m => Math.abs(m.total_pence)));
    list.replaceChildren(...months.map(m => {
      const li = element("li", null, "summary-month");
      const label = monthFormat.format(new Date(m.month + "T00:00:00Z"));
      const bars = element("span", null, "summary-bars");
      bars.setAttribute("aria-hidden", "true");
      for (const amount of [Math.max(0, -m.total_pence), Math.max(0, m.total_pence)]) {
        const bar = element("meter");
        bar.max = maxAbs;
        bar.value = amount;
        bars.append(bar);
      }
      const right = element("div", null, "summary-month-val");
      right.append(
        element("strong", signedPounds(m.total_pence), amountClass(m.total_pence / 100)),
        element("small", m.bet_count + (m.bet_count === 1 ? " bet" : " bets"), "muted"),
      );
      li.append(element("span", label), bars, right);
      return li;
    }));
  }

  function renderBets(data) {
    const vis = data.visibility;
    const panel = $("overall-bets-panel");
    panel.hidden = !vis.show_bets;
    if (!vis.show_bets) return;

    const currentFilter = $("overall-bets-user").value;
    const userOpts = data.users.filter(u => u.included).map(u => [u.id, u.name]);
    options("overall-bets-user", userOpts, "All included users", currentFilter);

    const unhideAllBtn = $("overall-unhide-all");
    unhideAllBtn.hidden = data.totals.hidden_bet_count === 0;
    drawBetRows();
  }

  function drawBetRows() {
    if (!report) return;
    const userFilter = $("overall-bets-user").value;
    const stateFilter = $("overall-bets-state").value;
    const query = $("overall-bets-search").value.trim().toLowerCase();

    const rows = (report.bets ?? []).filter(bet => {
      if (userFilter && bet.profile_id !== userFilter) return false;
      if (stateFilter === "visible" && bet.hidden_from_overall) return false;
      if (stateFilter === "hidden" && !bet.hidden_from_overall) return false;
      if (query) {
        const hay = [bet.event, bet.selection, bet.book_name, bet.profile_name].join(" ").toLowerCase();
        if (!hay.includes(query)) return false;
      }
      return true;
    });

    setCountBadge("overall-bets-count", rows.length);
    const list = $("overall-bets-list");
    if (!rows.length) {
      list.replaceChildren(element("li", "No bets match the current visibility and filter settings.", "empty-row"));
      return;
    }

    list.replaceChildren(...rows.map(bet => {
      const li = element("li", null, bet.hidden_from_overall ? "row overall-bet-hidden" : "row");
      const detail = element("div", null, "grow");
      const when = bet.settled_date ? "Settled " + bet.settled_date : dateTime(bet.logged_at);
      const meta = [bet.selection, bet.book_name, when].filter(Boolean).join(" · ");
      detail.append(element("strong", bet.event), element("span", meta, "muted"));

      const badges = element("div", null, "badge-row");
      badges.append(badge(bet.profile_name, "accent"));
      badges.append(badge(modeName(bet.mode), bet.mode === "freebet" ? "good" : "neutral"));
      if (bet.stake_pounds != null && bet.back != null && bet.lay != null) {
        badges.append(badge(money(bet.stake_pounds) + " @ " + bet.back + " / " + bet.lay, "neutral"));
      }
      if (bet.hidden_from_overall) badges.append(badge("Hidden from Overall", "warn"));
      detail.append(badges);

      const actions = element("div", null, "actions row-actions");
      if (bet.pence != null) {
        actions.append(element("strong", signedPounds(bet.pence), amountClass(bet.pence / 100)));
      }
      const nextHidden = !bet.hidden_from_overall;
      const toggle = button(
        bet.hidden_from_overall ? "Show" : "Hide",
        () => run(toggle, "overall-status", async () => {
          const updated = await api(
            "/api/overall/bets/" + encodeURIComponent(bet.profile_id) + "/" + encodeURIComponent(bet.bet_id) + "/visibility",
            "PUT",
            { hidden: nextHidden },
          );
          render(updated);
          notice("overall-status", nextHidden ? "Bet hidden from Overall." : "Bet visible in Overall.", "success");
        }),
        "small",
      );
      toggle.setAttribute("aria-pressed", String(bet.hidden_from_overall));
      toggle.title = bet.hidden_from_overall ? "Include this bet in Overall totals and feed" : "Hide this bet from Overall totals and feed";
      actions.append(toggle);
      li.append(detail, actions);
      return li;
    }));
  }

  function renderTodos(todos, vis) {
    const panel = $("overall-todos-panel");
    panel.hidden = !vis.show_todos;
    if (!vis.show_todos) return;
    setCountBadge("overall-todos-count", todos.length);
    const list = $("overall-todos-list");
    if (!todos.length) {
      list.replaceChildren(element("li", "No pending to-dos across included users.", "empty-row"));
      return;
    }
    list.replaceChildren(...todos.map(todo => {
      const li = element("li", null, "row");
      const detail = element("div", null, "grow");
      const meta = [todo.book_name, todo.stake != null ? money(todo.stake) : null, todo.due ? "Due " + todo.due : null]
        .filter(Boolean)
        .join(" · ");
      detail.append(element("strong", todo.title), element("span", meta, "muted"));
      const badges = element("div", null, "badge-row");
      badges.append(badge(todo.profile_name, "accent"), badge(modeName(todo.mode), todo.mode === "freebet" ? "good" : "neutral"));
      detail.append(badges);

      const openBtn = button("Open as " + todo.profile_name, () => run(openBtn, "overall-status", async () => {
        await onSwitchProfile(todo.profile_id, todo.profile_name, "tasks");
      }), "small");
      li.append(detail, openBtn);
      return li;
    }));
  }

  function renderBalances(balances, vis) {
    const panel = $("overall-balances-panel");
    panel.hidden = !vis.show_balances;
    if (!vis.show_balances) return;
    setCountBadge("overall-balances-count", balances.length);
    const list = $("overall-balances-list");
    if (!balances.length) {
      list.replaceChildren(element("li", "No funded bookmaker or exchange balances recorded above £0.00.", "empty-row"));
      return;
    }
    list.replaceChildren(...balances.map(item => {
      const li = element("li", null, "row");
      const detail = element("div", null, "grow");
      const badges = element("div", null, "badge-row");
      badges.append(
        badge(item.profile_name, "accent"),
        badge(item.kind === "exchange" ? "Exchange" : "Bookmaker", "neutral"),
      );
      if (item.free_bet_pence > 0) badges.append(badge(pounds(item.free_bet_pence) + " free bets", "good"));
      detail.append(
        element("strong", item.account_name),
        element("span", "Updated " + dateTime(item.updated_at), "muted"),
        badges,
      );
      li.append(detail, element("strong", pounds(item.cash_pence), "amount"));
      return li;
    }));
  }

  function renderWithdrawals(withdrawals, vis) {
    const panel = $("overall-withdrawals-panel");
    panel.hidden = !vis.show_withdrawals;
    if (!vis.show_withdrawals) return;
    setCountBadge("overall-withdrawals-count", withdrawals.length);
    const list = $("overall-withdrawals-list");
    if (!withdrawals.length) {
      list.replaceChildren(element("li", "No pending withdrawals across included users.", "empty-row"));
      return;
    }
    list.replaceChildren(...withdrawals.map(w => {
      const li = element("li", null, "row");
      const detail = element("div", null, "grow");
      const badges = element("div", null, "badge-row");
      badges.append(badge(w.profile_name, "accent"), badge(w.venue === "exchange" ? "Exchange" : "Bookmaker", "neutral"));
      detail.append(
        element("strong", w.account_name + " · " + pounds(w.amount_pence)),
        element("span", w.event + " · Settled " + w.date, "muted"),
        badges,
      );
      li.append(detail);
      return li;
    }));
  }

  $("overall-visibility-form")?.addEventListener("submit", event => {
    event.preventDefault();
    const saveBtn = $("overall-vis-save");
    run(saveBtn, "overall-status", async () => {
      const updated = await api("/api/overall/visibility", "PUT", readVisibilityForm());
      render(updated);
      notice("overall-status", "Overall visibility settings saved.", "success");
    });
  });

  $("overall-unhide-all")?.addEventListener("click", () => {
    const btn = $("overall-unhide-all");
    run(btn, "overall-status", async () => {
      const updated = await api("/api/overall/bets/bulk-visibility", "PUT", { hidden: false });
      render(updated);
      notice("overall-status", "All bets are now visible in Overall.", "success");
    });
  });

  $("overall-bets-user")?.addEventListener("change", drawBetRows);
  $("overall-bets-state")?.addEventListener("change", drawBetRows);
  $("overall-bets-search")?.addEventListener("input", drawBetRows);

  return load;
}
