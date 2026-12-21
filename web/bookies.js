import {
  $, api, badge, bookName, bookOptions, button, dateTime, element, money, notice, number, options,
  providerName, run, setCountBadge, submit,
} from "./ui.js";

const categoryMeta = {
  good: ["Good", "good"],
  gubbed: ["Gubbed", "bad"],
  prospective: ["Prospective", "warn"],
};

export function setupBookies({ reload, switchExchange, openMatcher, openWelcomeOffer }) {
  let workspace;
  let coverage;
  let directory = [];
  let depositsReport = null;
  let category = "good";
  let selected = "";
  let coverageRequest = 0;
  let matchRequest = 0;

  function league() {
    return $("bookies-league").value;
  }

  function book() {
    return directory.find(row => row.id === selected);
  }

  function configure(data) {
    workspace = data;
    const current = league() || "soccer_epl";
    options("bookies-league", data.settings.leagues, "Choose a league", current);
    $("bookies-exchange").value = data.settings.value.exchange;
  }

  async function load() {
    const started = ++coverageRequest;
    const competition = league();
    coverage = null;
    matchRequest += 1;
    $("bookie-detail").hidden = true;
    $("bookies-list").replaceChildren();
    setCountBadge("bookies-count", 0);
    $("bookies-provider").textContent = providerName(workspace.settings.provider);
    notice("bookies-status", "Checking saved odds…", "info");
    try {
      const [result, books, depReport] = await Promise.all([
        api("/api/books/availability?league=" + encodeURIComponent(competition)),
        api("/api/books/directory"),
        api("/api/deposits").catch(() => null),
      ]);
      if (coverageRequest !== started) return;
      coverage = result;
      directory = books;
      depositsReport = depReport;
      renderExchangeDeposits();
      options("settings-book", bookOptions(directory), "New bookie", $("settings-book").value);
      showEditor();
      updateTabCounts();
      $("bookies-provider").textContent = providerName(result.provider) + " · saved odds only";
      draw();
    } catch (error) {
      if (coverageRequest === started) notice("bookies-status", error.message, true);
    }
  }

  function updateTabCounts() {
    for (const tab of $("bookie-tabs").querySelectorAll("button[data-category]")) {
      const key = tab.dataset.category;
      const total = directory.filter(row => row.value.category === key).length;
      const [label] = categoryMeta[key] ?? [key];
      tab.textContent = label + " (" + total + ")";
    }
  }

  function draw() {
    if (!coverage) return;
    const query = $("bookies-search").value.trim().toLowerCase();
    const onlyAvailable = category !== "gubbed" && $("bookies-available").checked;
    $("bookies-available-label").hidden = category === "gubbed";
    const rows = directory.filter(row =>
      row.value.category === category && row.value.name.toLowerCase().includes(query)
      && (!onlyAvailable || fixtures(row.id) > 0)
    ).sort((a, b) => Number(fixtures(b.id) > 0) - Number(fixtures(a.id) > 0));
    if (!rows.some(row => row.id === selected)) {
      selected = rows.find(row => fixtures(row.id) > 0)?.id ?? rows[0]?.id ?? "";
    }
    setCountBadge("bookies-count", rows.length);
    renderList(rows);
    showBook();
  }

  function fixtures(id) {
    return coverage.books.find(item => item.book === id)?.fixtures ?? 0;
  }

  function description(id) {
    const row = directory.find(row => row.id === id);
    if (row?.value.category === "gubbed") {
      return row.value.saved_category === "gubbed" ? "Gubbed" : "Blocked through a linked bookie";
    }
    const available = coverage.books.find(item => item.book === id);
    const mapped = row?.value.related_to ? " · similar prices to " + bookName(workspace, row.value.related_to) : "";
    const bal = row?.value.balance != null ? " · " + money(row.value.balance) : "";
    if (available?.fixtures) {
      const count = available.fixtures;
      return count + (count === 1 ? " fixture" : " fixtures") + " with current back odds" + mapped + bal;
    }
    return (available?.feed ? "No current back odds" : "No feed for this provider and league") + mapped + bal;
  }

  function statusPill(row) {
    if (row.value.category === "gubbed") return badge("Gubbed", "bad");
    if (row.value.category === "prospective" && row.value.welcome_offer && !row.value.welcome_offer.completed) {
      return badge(row.value.welcome_offer.title, "good");
    }
    const count = fixtures(row.id);
    if (count > 0) return badge(count + (count === 1 ? " match" : " matches"), "good");
    return badge("No odds", "neutral");
  }

  function renderList(rows) {
    $("bookies-list").replaceChildren(...rows.map(row => {
      const item = element("li");
      const pick = button(null, () => {
        selected = row.id;
        renderList(rows);
        showBook();
        openStatusCard(row);
      }, "bookie-pick");
      pick.setAttribute("aria-pressed", String(row.id === selected));
      const meta = element("div", null, "bookie-pick-meta");
      meta.append(element("strong", row.value.name), element("span", description(row.id), "muted"));
      pick.append(meta, statusPill(row));
      item.append(pick);
      return item;
    }));
    if (!rows.length) {
      const hasProspective = directory.some(row => row.value.category === "prospective");
      const query = $("bookies-search").value.trim();
      if (category === "good" && !query && hasProspective) {
        const emptyItem = element("li", null, "empty-row");
        emptyItem.append(
          element("p", "No bookies on your Good list yet. Pick the ones you use from Prospective."),
          button("Browse Prospective", () => chooseCategory("prospective"), "primary small"),
        );
        $("bookies-list").replaceChildren(emptyItem);
        notice("bookies-status");
        return;
      }
      const empty = directory.length ? "No bookies in this category match the filters." : "Add a bookie to get started.";
      notice("bookies-status", empty);
      return;
    }
    notice("bookies-status");
  }

  function showBook() {
    const row = book();
    $("bookie-detail").hidden = !row;
    if (!row) return;
    $("bookie-name").textContent = row.value.name;
    const [label, tone] = categoryMeta[row.value.category] ?? [row.value.category, "neutral"];
    $("bookie-category-badge").replaceChildren(badge(label, tone));
    $("bookie-coverage").textContent = description(row.id);
    $("bookie-actions").hidden = row.value.category === "gubbed";
    $("bookie-open-matcher").hidden = row.value.category !== "good";
    updateQuickCategory(row);
    showWelcomeOffer(row);
    showDailyOffer(row);
    showAccountPanel(row);
    if (row.value.category === "gubbed") {
      matchRequest += 1;
      return;
    }
    const links = coverage.books
      .filter(item => item.book !== row.id && item.fixtures > 0 && directory.some(
        other => other.id === item.book && other.value.category === "good"
      ))
      .sort((a, b) => b.fixtures - a.fixtures || bookName(workspace, a.book).localeCompare(bookName(workspace, b.book)))
      .slice(0, 6)
      .map(item => [item.book, bookName(workspace, item.book)]);
    const linked = row.value.related_to;
    if (linked && !links.some(([id]) => id === linked)) links.push([linked, bookName(workspace, linked) + " (current link)"]);
    options("bookie-link", links, "No linked bookie", linked ?? "");
    const incoming = workspace.books.filter(other => other.value.related_to === row.id).map(other => other.value.name);
    notice("bookie-incoming-links", incoming.length ? "Linked from " + incoming.join(", ") : "", "info");
    notice("bookie-link-status");
    showMatches(row);
  }

  async function showMatches(row) {
    const bookId = row.id;
    const canMatch = row.value.category === "good";
    const started = ++matchRequest;
    $("bookie-matches").replaceChildren();
    notice("bookie-match-status", "Loading saved matches…", "info");
    try {
      const board = await api("/api/matches", "POST", { book: bookId, league: league() });
      if (matchRequest !== started || selected !== bookId) return;
      const rows = board.matches.slice(0, 8).map(match => matchPreview(match, canMatch, () => {
        openMatcher(bookId, league(), { eventId: match.fixture.id, selection: match.selection });
      }));
      $("bookie-matches").replaceChildren(...rows);
      notice("bookie-match-status", rows.length ? "" : "No saved matches meet the matcher requirements.");
    } catch (error) {
      if (matchRequest === started) notice("bookie-match-status", error.message, true);
    }
  }

  function showEditor() {
    const editingId = $("settings-book").value;
    const existing = directory.find(row => row.id === editingId)?.value;
    $("book-name").value = existing?.name ?? "";
    $("book-feed").value = existing?.feed ?? "";
    $("book-category").value = existing?.saved_category ?? "prospective";
    const similarChoices = directory
      .filter(row => row.id !== editingId && row.value.category !== "gubbed")
      .map(row => [row.id, row.value.name]);
    options("book-similar", similarChoices, "None (use own feed or manual)", existing?.related_to ?? "");
  }

  function openEditor(bookId = "") {
    $("settings-book").value = bookId;
    showEditor();
    $("book-editor").open = true;
    $("book-editor").scrollIntoView({ behavior: "smooth", block: "nearest" });
    $("book-name").focus();
  }

  function openStatusCard(row) {
    const dialog = $("bookie-status-dialog");
    if (!dialog || !row) return;
    $("bookie-dialog-name").textContent = row.value.name;
    const [label, tone] = categoryMeta[row.value.category] ?? [row.value.category, "neutral"];
    $("bookie-dialog-badge").replaceChildren(badge(label, tone));
    const saved = row.value.saved_category ?? row.value.category;
    const linkedNote = row.value.category === "gubbed" && saved !== "gubbed"
      ? "Blocked via linked bookie (saved as " + (categoryMeta[saved]?.[0] ?? saved) + "). "
      : "";
    $("bookie-dialog-summary").textContent = linkedNote + description(row.id);
    for (const btn of $("bookie-dialog-choices").querySelectorAll("button[data-label]")) {
      btn.setAttribute("aria-pressed", String(btn.dataset.label === saved));
      btn.disabled = false;
    }
    const hasWelcome = Boolean(row.value.welcome_offer) && row.value.category !== "gubbed";
    $("bookie-dialog-welcome").hidden = !hasWelcome;
    $("bookie-dialog-matcher").hidden = row.value.category !== "good";
    notice("bookie-dialog-status");
    if (!dialog.open) dialog.showModal();
  }

  async function launchWelcomeOffer(row, statusId, trigger) {
    if (!row?.value.welcome_offer) return;
    await run(trigger, statusId, async () => {
      if (row.value.saved_category === "prospective") {
        await api("/api/books/" + encodeURIComponent(row.id), "PUT", {
          name: row.value.name, feed: row.value.feed, category: "good",
        });
        await reload({ resetMatcher: true });
        await load();
      }
      if ($("bookie-status-dialog")?.open) $("bookie-status-dialog").close();
      openWelcomeOffer?.({
        bookId: row.id,
        bookLabel: row.value.name,
        offer: row.value.welcome_offer,
      });
    });
  }

  function changeBookCategory(row, target, statusId, controls, closeDialog = false) {
    const saved = row.value.saved_category ?? row.value.category;
    if (target === saved) {
      if (closeDialog && $("bookie-status-dialog")?.open) $("bookie-status-dialog").close();
      return;
    }
    run(null, statusId, async () => {
      for (const item of controls) item.disabled = true;
      try {
        await api("/api/books/" + encodeURIComponent(row.id), "PUT", {
          name: row.value.name, feed: row.value.feed, category: target,
        });
        if (closeDialog && $("bookie-status-dialog")?.open) $("bookie-status-dialog").close();
        await reload({ resetMatcher: true });
        await load();
        const [label] = categoryMeta[target] ?? [target];
        notice("bookies-status", "Marked " + row.value.name + " as " + label + ".", "success");
      } finally {
        for (const item of controls) item.disabled = false;
      }
    });
  }

  function updateQuickCategory(row) {
    const saved = row.value.saved_category ?? row.value.category;
    for (const btn of $("bookie-label-switch").querySelectorAll("button[data-label]")) {
      btn.setAttribute("aria-pressed", String(btn.dataset.label === saved));
      btn.disabled = false;
    }
    $("bookie-label-note").textContent = row.value.category === "gubbed" && saved !== "gubbed"
      ? "Currently blocked via linked bookie (saved as " + (categoryMeta[saved]?.[0] ?? saved) + ")"
      : "";
  }

  function chooseCategory(next) {
    category = next;
    for (const tab of $("bookie-tabs").querySelectorAll("button")) {
      tab.setAttribute("aria-pressed", String(tab.dataset.category === category));
    }
    draw();
  }

  $("bookie-tabs").addEventListener("click", event => {
    const tab = event.target.closest("button[data-category]");
    if (tab) chooseCategory(tab.dataset.category);
  });
  $("bookies-league").addEventListener("change", load);
  $("bookies-exchange").addEventListener("change", () => run($("bookies-exchange"), "bookies-status", async () => {
    await switchExchange($("bookies-exchange").value);
    await load();
  }));
  $("bookies-search").addEventListener("input", draw);
  $("bookies-available").addEventListener("change", draw);
  $("bookie-open-matcher").addEventListener("click", () => openMatcher(selected, league()));
  $("bookie-label-switch").addEventListener("click", event => {
    const btn = event.target.closest("button[data-label]");
    const row = book();
    const target = btn?.dataset.label;
    if (!btn || !row || !target) return;
    const controls = [...$("bookie-label-switch").querySelectorAll("button[data-label]")];
    changeBookCategory(row, target, "bookies-status", controls, false);
  });
  $("bookie-dialog-choices").addEventListener("click", event => {
    const btn = event.target.closest("button[data-label]");
    const row = book();
    const target = btn?.dataset.label;
    if (!btn || !row || !target) return;
    const controls = [...$("bookie-dialog-choices").querySelectorAll("button[data-label]")];
    changeBookCategory(row, target, "bookie-dialog-status", controls, true);
  });
  $("bookie-dialog-close").addEventListener("click", () => $("bookie-status-dialog").close());
  $("bookie-dialog-x").addEventListener("click", () => $("bookie-status-dialog").close());
  $("bookie-dialog-welcome").addEventListener("click", () => {
    const row = book();
    if (row) launchWelcomeOffer(row, "bookie-dialog-status", $("bookie-dialog-welcome"));
  });
  $("bookie-dialog-matcher").addEventListener("click", () => {
    $("bookie-status-dialog").close();
    openMatcher(selected, league());
  });
  $("bookie-status-dialog").addEventListener("click", event => {
    if (event.target === $("bookie-status-dialog")) $("bookie-status-dialog").close();
  });
  $("bookie-add").addEventListener("click", () => openEditor(""));
  $("bookie-edit").addEventListener("click", () => openEditor(selected));
  $("settings-book").addEventListener("change", showEditor);
  submit("book-form", "book-status", async () => {
    const id = $("settings-book").value;
    const path = id ? "/api/books/" + encodeURIComponent(id) : "/api/books";
    const savedCategory = $("book-category").value;
    const related_to = $("book-similar").value || null;
    await api(path, id ? "PUT" : "POST", {
      name: $("book-name").value, feed: $("book-feed").value, category: savedCategory, related_to,
    });
    await reload({ resetMatcher: true });
    await load();
    chooseCategory(directory.find(row => row.id === id)?.value.category ?? savedCategory);
    notice("book-status", "Bookmaker saved.", "success");
  });
  function showWelcomeOffer(row) {
    const offer = row.value.welcome_offer;
    $("bookie-welcome").hidden = !offer || row.value.category === "gubbed";
    if (!offer) return;
    $("bookie-welcome-title").textContent = "Welcome offer · " + offer.title;
    $("bookie-welcome-badge").replaceChildren(
      offer.completed ? badge("Started", "neutral") : badge("Available", "good"),
    );
    const details = [];
    if (offer.qualifying_count > 0 && offer.qualifying_stake != null) {
      details.push("Qualify: " + (offer.qualifying_count > 1 ? offer.qualifying_count + " × " : "") + money(offer.qualifying_stake) + (offer.qualifying_min_odds ? " (min " + offer.qualifying_min_odds.toFixed(2) + ")" : ""));
    }
    if (offer.free_count > 0 && offer.free_stake != null) {
      details.push("Reward: " + (offer.free_count > 1 ? offer.free_count + " × " : "") + money(offer.free_stake) + " free bet");
    }
    $("bookie-welcome-terms").textContent = [details.join(" · "), offer.terms].filter(Boolean).join(" — ");
    $("bookie-welcome-start").hidden = false;
    $("bookie-welcome-start").textContent = offer.completed
      ? "Load welcome offer again"
      : "Load into Add a to-do";
    notice("bookie-welcome-status");
  }

  $("bookie-welcome-start").addEventListener("click", () => {
    const row = book();
    if (row) launchWelcomeOffer(row, "bookie-welcome-status", $("bookie-welcome-start"));
  });

  function showDailyOffer(row) {
    const offer = row.value.daily_offer;
    $("bookie-daily-panel").hidden = row.value.category === "gubbed";
    $("bookie-daily-summary").textContent = offer
      ? "· " + offer.title + (offer.enabled ? "" : " (paused)")
      : "";
    $("book-daily-enabled").checked = offer ? Boolean(offer.enabled) : true;
    $("book-daily-title").value = offer?.title ?? "";
    $("book-daily-kind").value = offer?.kind ?? "spinner";
    $("book-daily-url").value = offer?.url ?? "";
    $("book-daily-notes").value = offer?.notes ?? "";
    $("book-daily-remove").hidden = !offer;
    notice("book-daily-status");
  }

  submit("book-daily-form", "book-daily-status", async () => {
    const row = book();
    if (!row) return;
    await api("/api/books/" + encodeURIComponent(row.id) + "/daily-offer", "PUT", {
      enabled: $("book-daily-enabled").checked,
      title: $("book-daily-title").value,
      kind: $("book-daily-kind").value,
      url: $("book-daily-url").value,
      notes: $("book-daily-notes").value,
    });
    await Promise.all([reload({ resetMatcher: false }), load()]);
    if (selected === row.id) notice("book-daily-status", "Daily spinner / offer saved.", "success");
  });

  $("book-daily-remove").addEventListener("click", () => run($("book-daily-remove"), "book-daily-status", async () => {
    const row = book();
    if (!row || !window.confirm("Remove this bookmaker's daily offer?")) return;
    await api("/api/books/" + encodeURIComponent(row.id) + "/daily-offer", "DELETE");
    await Promise.all([reload({ resetMatcher: false }), load()]);
    if (selected === row.id) notice("book-daily-status", "Daily offer removed.", "success");
  }));

  function showAccountPanel(row) {
    const summaryParts = [];
    if (row.value.balance != null) summaryParts.push(money(row.value.balance));
    if (row.value.free_bet_balance != null) summaryParts.push(money(row.value.free_bet_balance) + " FB");
    $("bookie-account-summary").textContent = summaryParts.length ? "· " + summaryParts.join(" · ") : "";
    $("book-balance").value = row.value.balance != null ? row.value.balance : "";
    $("book-free-balance").value = row.value.free_bet_balance != null ? row.value.free_bet_balance : "";
    $("book-balance-note").value = "";
    notice("book-balance-status", row.value.balance_updated_at ? "Last updated " + dateTime(row.value.balance_updated_at) : "", "info");

    const depMeta = depositsReport?.bookmakers?.find(b => b.id === row.id);
    const linkEl = $("book-deposit-link");
    if (linkEl) {
      linkEl.hidden = !depMeta?.deposit_url;
      if (depMeta?.deposit_url) linkEl.href = depMeta.deposit_url;
    }
    const defDep = workspace?.settings?.value?.default_deposit_amount;
    if (defDep && !$("book-deposit-amount").value) {
      $("book-deposit-amount").value = String(defDep);
    }
    notice("book-deposit-status");
  }

  function renderExchangeDeposits() {
    const data = depositsReport;
    if (!data) return;
    const totalBal = (data.total_balance_pence ?? 0) / 100;
    const netDep = (data.net_deposited_pence ?? 0) / 100;
    $("exchange-deposits-summary").textContent = "· Total balance " + money(totalBal) + " · Net deposited " + money(netDep);

    const defDep = workspace?.settings?.value?.default_deposit_amount;
    if (defDep && !$("exchange-deposit-amount").value) {
      $("exchange-deposit-amount").value = String(defDep);
    }

    const selectedEx = $("exchange-deposit-venue").value;
    const exMeta = (data.exchanges ?? []).find(e => e.id === selectedEx);
    const exLink = $("exchange-deposit-link");
    if (exLink && exMeta?.deposit_url) {
      exLink.href = exMeta.deposit_url;
      exLink.textContent = "Open " + exMeta.name + " deposit ↗";
    }

    const exList = $("exchange-balances-list");
    exList.replaceChildren(...(data.exchanges ?? []).map(ex => {
      const li = element("li", null, "row");
      const left = element("div");
      const balText = ex.balance != null ? money(ex.balance) : "Not set";
      const netText = "Net deposited: " + money((ex.net_deposited_pence ?? 0) / 100);
      left.append(element("strong", ex.name), element("span", netText, "muted"));
      const right = element("div", null, "row-side");
      right.append(element("span", balText, "amount"));
      li.append(left, right);
      return li;
    }));

    const recList = $("recent-deposits-list");
    const recent = (data.recent ?? []).slice(0, 10);
    if (!recent.length) {
      recList.replaceChildren(element("li", "No deposits or withdrawals recorded yet.", "empty-row"));
      return;
    }
    recList.replaceChildren(...recent.map(row => {
      const li = element("li", null, "row");
      const left = element("div");
      const sign = row.direction === "withdrawal" ? "−" : "+";
      const label = row.venue_name + " (" + (row.direction === "withdrawal" ? "Withdrawal" : "Deposit") + ")";
      const sub = [dateTime(row.recorded_at), row.note].filter(Boolean).join(" · ");
      left.append(element("strong", label), element("span", sub, "muted"));
      const right = element("div", null, "row-side");
      right.append(element("span", sign + money((row.amount_pence ?? 0) / 100), "amount"));
      const delBtn = button("Undo", () => run(delBtn, "exchange-deposit-status", async () => {
        await api("/api/deposits/" + encodeURIComponent(row.id), "DELETE");
        await load();
        notice("exchange-deposit-status", "Removed entry and reversed balance.", "success");
      }), "small danger-ghost");
      right.append(delBtn);
      li.append(left, right);
      return li;
    }));
  }

  $("exchange-deposit-venue")?.addEventListener("change", renderExchangeDeposits);

  submit("book-deposit-form", "book-deposit-status", async () => {
    const row = book();
    if (!row) return;
    const amount = number("book-deposit-amount");
    const direction = $("book-deposit-direction").value;
    const res = await api("/api/deposits", "POST", {
      venue_kind: "bookmaker",
      venue_id: row.id,
      direction,
      amount,
      update_balance: true,
      note: $("book-deposit-note").value,
    });
    $("book-deposit-amount").value = "";
    $("book-deposit-note").value = "";
    await load();
    if (selected === row.id) {
      const bal = res?.balance_after != null ? " (new balance " + money(res.balance_after) + ")" : "";
      notice("book-deposit-status", "Recorded " + direction + " of " + money(amount) + bal + ".", "success");
    }
  });

  submit("exchange-deposit-form", "exchange-deposit-status", async () => {
    const venueId = $("exchange-deposit-venue").value;
    const action = $("exchange-deposit-direction").value;
    const amount = number("exchange-deposit-amount");
    const note = $("exchange-deposit-note").value;
    if (action === "set_balance") {
      await api("/api/exchanges/" + encodeURIComponent(venueId) + "/balance", "PUT", {
        balance: amount ?? 0,
        note,
      });
      $("exchange-deposit-amount").value = "";
      $("exchange-deposit-note").value = "";
      await load();
      notice("exchange-deposit-status", "Updated exchange balance to " + money(amount ?? 0) + ".", "success");
      return;
    }
    const res = await api("/api/deposits", "POST", {
      venue_kind: "exchange",
      venue_id: venueId,
      direction: action,
      amount,
      update_balance: true,
      note,
    });
    $("exchange-deposit-amount").value = "";
    $("exchange-deposit-note").value = "";
    await load();
    const bal = res?.balance_after != null ? " (new balance " + money(res.balance_after) + ")" : "";
    notice("exchange-deposit-status", "Recorded " + action + " of " + money(amount) + bal + ".", "success");
  });

  submit("book-balance-form", "book-balance-status", async () => {
    const row = book();
    if (!row) return;
    await api("/api/books/" + encodeURIComponent(row.id) + "/balance", "PUT", {
      balance: number("book-balance") ?? 0,
      free_bet_balance: number("book-free-balance"),
      note: $("book-balance-note").value,
    });
    await load();
    if (selected === row.id) notice("book-balance-status", "Account balance saved.", "success");
  });

  submit("book-link-form", "bookie-link-status", async () => {
    const row = book();
    const related_to = $("bookie-link").value || null;
    if (!row || related_to === row.value.related_to) return;
    await api("/api/books/" + encodeURIComponent(row.id) + "/link", "PUT", {
      related_to, league: league(), provider: coverage.provider,
    });
    await reload({ resetMatcher: true });
    await load();
    if (selected === row.id) notice("bookie-link-status", related_to ? "Bookies linked." : "Link removed.", "success");
  });
  return { configure, load };
}

function matchPreview(match, canMatch, onUse) {
  const item = element("li", null, "row");
  const detail = element("div");
  detail.append(
    element("strong", match.event),
    element("span", match.selection + " · " + dateTime(match.fixture.starts_at), "muted"),
  );
  const side = element("div", null, "row-side");
  if (match.prices) {
    side.append(element("span", match.prices.back + " / " + match.prices.lay, "amount"));
  } else {
    side.append(badge("Check prices", "warn"));
  }
  if (canMatch) {
    const use = button("Use", onUse, "small");
    use.setAttribute("aria-label", "Use " + match.selection + " in " + match.event);
    side.append(use);
  }
  item.append(detail, side);
  return item;
}
