import {
  $, api, badge, button, dateTime, element, goodBookOptions, money,
  notice, run, setCountBadge, signedMoney, submit,
} from "./ui.js";

export function setupGmail({ reload, openEmailSettings }) {
  let state = null;
  let books = [];
  let activeFormat = "all";

  $("gmail-open-settings").addEventListener("click", () => {
    openEmailSettings?.();
  });

  $("gmail-format-filter").addEventListener("click", event => {
    const btn = event.target.closest("button[data-offer-filter]");
    if (!btn) return;
    activeFormat = btn.dataset.offerFilter || "all";
    for (const tab of $("gmail-format-filter").querySelectorAll("button[data-offer-filter]")) {
      const selected = tab.dataset.offerFilter === activeFormat;
      tab.setAttribute("aria-pressed", String(selected));
      tab.setAttribute("aria-selected", String(selected));
    }
    render();
  });

  $("gmail-scan").addEventListener("click", () => run($("gmail-scan"), "gmail-status", async () => {
    const res = await api("/api/gmail/scan", "POST");
    await Promise.all([load(), reload({ resetMatcher: false })]);
    const parts = [
      "Scanned " + res.scanned + " email(s)",
      res.matched + " reload offer(s) (" + res.new_offers + " new)",
    ];
    if (res.auto_added_tasks > 0) {
      parts.push("auto-added " + res.auto_added_tasks + " bet(s) from " + res.auto_added_offers + " offer(s) to To-dos");
    }
    if (res.deleted_emails > 0) {
      parts.push("moved " + res.deleted_emails + " email(s) to Trash/Bin");
    }
    const skipped = [];
    if (res.skipped_bet_builder > 0) skipped.push(res.skipped_bet_builder + " bet builder(s)");
    if (res.skipped_non_sports > 0) skipped.push(res.skipped_non_sports + " casino/other");
    if (res.skipped_format > 0) skipped.push(res.skipped_format + " filtered format");
    if (res.skipped_negative_ev > 0) skipped.push(res.skipped_negative_ev + " negative EV");
    if (skipped.length) {
      parts.push("skipped " + skipped.join(", "));
    }
    notice("gmail-status", parts.join(" · ") + ".", "success");
  }));

  submit("gmail-config-form", "gmail-config-status", async () => {
    const keywords = $("gmail-keywords").value
      .split(/[\n,]/)
      .map(item => item.trim())
      .filter(Boolean);
    await api("/api/gmail/config", "PUT", {
      keywords,
      lookback_days: Number($("gmail-lookback-days").value),
      max_messages: Number($("gmail-max-messages").value),
      filters: {
        allow_singles: $("gmail-allow-singles").checked,
        allow_accas: $("gmail-allow-accas").checked,
        exclude_bet_builders: $("gmail-exclude-bet-builders").checked,
        exclude_non_sports: $("gmail-exclude-non-sports").checked,
      },
      auto_add_todos: $("gmail-auto-add").checked,
      delete_after_add: $("gmail-delete-after-add").checked,
    });
    await load();
    notice("gmail-config-status", "Reload filter rules saved.", "success");
  });

  function render() {
    if (!state) return;
    $("gmail-connection-badge").replaceChildren(
      state.configured
        ? badge("Ready", "good")
        : badge("Not configured", "warn"),
    );

    $("gmail-account").textContent = state.configured
      ? "Connected to " + state.email + " via " + state.host + " (" + state.mailbox + ", TLS)."
      : "Enter your email address and IMAP App Password in Settings → Email (IMAP) to start scanning.";

    $("gmail-scan").disabled = !state.configured;
    $("gmail-last-scan").textContent = state.config.last_scan_at
      ? "Last scanned " + dateTime(state.config.last_scan_at)
      : "";

    const filters = state.config.filters ?? {};
    $("gmail-allow-singles").checked = filters.allow_singles !== false;
    $("gmail-allow-accas").checked = filters.allow_accas !== false;
    $("gmail-exclude-bet-builders").checked = filters.exclude_bet_builders !== false;
    $("gmail-exclude-non-sports").checked = filters.exclude_non_sports !== false;
    $("gmail-auto-add").checked = Boolean(state.config.auto_add_todos);
    $("gmail-delete-after-add").checked = Boolean(state.config.delete_after_add);

    $("gmail-keywords").value = (state.config.keywords ?? []).join("\n");
    $("gmail-lookback-days").value = state.config.lookback_days ?? 7;
    $("gmail-max-messages").value = state.config.max_messages ?? 50;

    const allOffers = state.offers ?? [];
    const offers = activeFormat === "all"
      ? allOffers
      : allOffers.filter(o => (o.qualifying_format || "single") === activeFormat);
    setCountBadge("gmail-offer-count", allOffers.length);

    const goodBooks = goodBookOptions(books);
    const rows = offers.map(offer => offerRow(offer, goodBooks, {
      reloadGmail: load,
      reloadWorkspace: reload,
      shouldDeleteAfterAdd: () => $("gmail-delete-after-add").checked,
      imapConfigured: Boolean(state.configured),
    }));
    $("gmail-offer-list").replaceChildren(
      ...(rows.length
        ? rows
        : [element("li", allOffers.length
          ? "No detected offers match that format filter."
          : "No reload offer emails detected yet. Click Scan inbox for offers to check recent emails.", "empty-row")]),
    );
  }

  async function load() {
    state = await api("/api/gmail");
    render();
  }

  return {
    configure(workspace) {
      books = workspace.books ?? [];
      if (state) render();
    },
    load,
  };
}

function formatQualifyingSummary(offer) {
  const count = offer.qualifying_count ?? (offer.qualifying_stake != null ? 1 : 0);
  if (count === 0 && offer.qualifying_stake == null) return null;
  const parts = [];
  if (offer.qualifying_format === "accumulator" && offer.qualifying_acca) {
    parts.push(offer.qualifying_acca.legs + "-fold Acca");
  } else {
    parts.push("Single");
  }
  if (offer.qualifying_stake != null) {
    parts.push((count > 1 ? count + " × " : "") + money(offer.qualifying_stake));
  } else if (count > 1) {
    parts.push(count + " bets");
  }
  if (offer.qualifying_format === "accumulator" && offer.qualifying_acca) {
    if (offer.qualifying_acca.min_leg > 1.0) {
      parts.push("leg ≥ " + offer.qualifying_acca.min_leg.toFixed(2));
    }
    if (offer.qualifying_acca.min_combined > 1.0) {
      parts.push("combined ≥ " + offer.qualifying_acca.min_combined.toFixed(2));
    }
  } else if (offer.min_odds != null) {
    parts.push("min " + offer.min_odds.toFixed(2));
  }
  return "Qualify: " + parts.join(" · ");
}

function formatRewardSummary(offer) {
  const count = offer.free_count ?? 1;
  const parts = [];
  if (offer.free_stake != null) {
    parts.push((count > 1 ? count + " × " : "") + money(offer.free_stake) + " Free bet");
  } else {
    parts.push((count > 1 ? count + " × " : "") + "Free bet");
  }
  if (offer.reward_format === "accumulator" && offer.reward_acca) {
    parts.push(offer.reward_acca.legs + "-fold Acca");
  }
  if (offer.free_stake_returned) {
    parts.push("SR");
  }
  return "Reward: " + parts.join(" · ");
}

function offerRow(offer, goodBooks, { reloadGmail, reloadWorkspace, shouldDeleteAfterAdd, imapConfigured }) {
  const detail = element("div", null, "club-detail");
  const meta = [offer.from, dateTime(offer.received_at)].filter(Boolean).join(" · ");
  detail.append(
    element("strong", offer.subject),
    element("span", meta, "muted small"),
  );

  const tags = element("div", null, "chips");
  if (offer.email_offer_count > 1 && offer.offer_index) {
    tags.append(badge("Offer " + offer.offer_index + " of " + offer.email_offer_count + " in email", "accent"));
  }
  if (offer.detected_book_name) {
    tags.append(badge(offer.detected_book_name, "good"));
  }
  if (offer.qualifying_format === "accumulator") {
    tags.append(badge((offer.qualifying_acca?.legs || 3) + "-fold Acca", "warn"));
  } else {
    tags.append(badge("Single", "neutral"));
  }
  const qualText = formatQualifyingSummary(offer);
  if (qualText) {
    tags.append(badge(qualText, "neutral"));
  }
  tags.append(badge(formatRewardSummary(offer), "good"));
  if (offer.ev?.evaluable) {
    tags.append(badge("True EV " + signedMoney(offer.ev.true_ev), offer.ev.profitable ? "good" : "bad"));
  }
  if (offer.score > 0) {
    tags.append(badge("Match " + offer.score + "%", "neutral"));
  }
  if (offer.added_task_id) {
    tags.append(badge("Added to To-dos", "good"));
  }
  detail.append(tags);
  if (offer.snippet) {
    detail.append(element("span", offer.snippet, "muted small"));
  }

  const actions = element("div", null, "gmail-offer-actions");
  const select = element("select", null, "gmail-book-select");
  select.setAttribute("aria-label", "Bookmaker for " + offer.subject);
  const matchingGood = offer.detected_book && goodBooks.some(b => b.id === offer.detected_book);
  if (!goodBooks.length) {
    select.append(new Option("Add a good bookie first", ""));
    select.disabled = true;
  } else {
    if (!matchingGood) {
      select.append(new Option("Choose bookie…", ""));
    }
    for (const b of goodBooks) {
      select.append(new Option(b.value.name, b.id));
    }
    if (matchingGood) {
      select.value = offer.detected_book;
    }
  }

  const addBtn = button(
    offer.added_task_id ? "Add again" : "Add to To-dos",
    () => run(addBtn, "gmail-status", async () => {
      const book = select.value;
      if (!book) throw new Error("Choose a bookmaker before adding to To-dos.");
      const deleteEmail = shouldDeleteAfterAdd();
      const res = await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/add-todo", "POST", {
        book,
        delete_email: deleteEmail,
      });
      await Promise.all([reloadWorkspace({ resetMatcher: false }), reloadGmail()]);
      if (res.email_deleted) {
        const dest = res.deleted_destination ? "moved email to " + res.deleted_destination : "deleted email from mailbox";
        notice("gmail-status", "Added " + res.added + " bet(s) to To-dos and " + dest + ".", "success");
      } else if (deleteEmail && res.remaining_in_email > 0) {
        notice(
          "gmail-status",
          "Added " + res.added + " bet(s) to To-dos (kept email in inbox — " + res.remaining_in_email + " other offer(s) from this email still waiting).",
          "success",
        );
      } else if (res.delete_error) {
        notice("gmail-status", "Added " + res.added + " bet(s) to To-dos, but could not delete the email: " + res.delete_error, true);
      } else {
        notice("gmail-status", "Added " + res.added + " bet(s) to To-dos.", "success");
      }
    }),
    "primary small",
  );
  addBtn.disabled = !goodBooks.length;

  const deleteBtn = button("Delete email", () => run(deleteBtn, "gmail-status", async () => {
    const prompt = offer.email_offer_count > 1
      ? "Move this email (containing " + offer.email_offer_count + " offers) to Trash/Bin in your email inbox?"
      : "Move \"" + offer.subject + "\" to Trash/Bin in your email inbox?";
    if (!window.confirm(prompt)) return;
    const res = await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/delete-email", "POST");
    await reloadGmail();
    const dest = res?.destination ? "Moved email to " + res.destination + "." : "Deleted email from mailbox.";
    notice("gmail-status", dest, "success");
  }), "small danger-ghost");
  deleteBtn.disabled = !imapConfigured;

  const dismissBtn = button("Dismiss", () => run(dismissBtn, "gmail-status", async () => {
    await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/dismiss", "POST");
    await reloadGmail();
  }), "small");

  actions.append(select, addBtn, deleteBtn, dismissBtn);
  const li = element("li", null, "row");
  li.append(detail, actions);
  return li;
}
