import {
  $, api, badge, button, dateTime, element, goodBookOptions, money,
  notice, run, setCountBadge, submit,
} from "./ui.js";

const deleteAfterAddKey = "dockodds.emailDeleteAfterAdd";

export function setupGmail({ reload, openEmailSettings }) {
  let state = null;
  let books = [];

  const deleteAfterAddBox = $("gmail-delete-after-add");
  try {
    deleteAfterAddBox.checked = window.localStorage.getItem(deleteAfterAddKey) === "1";
  } catch {}
  deleteAfterAddBox.addEventListener("change", () => {
    try {
      window.localStorage.setItem(deleteAfterAddKey, deleteAfterAddBox.checked ? "1" : "0");
    } catch {}
  });

  $("gmail-open-settings").addEventListener("click", () => {
    openEmailSettings?.();
  });

  $("gmail-scan").addEventListener("click", () => run($("gmail-scan"), "gmail-status", async () => {
    const res = await api("/api/gmail/scan", "POST");
    await load();
    notice(
      "gmail-status",
      "Scanned " + res.scanned + " email(s) · " + res.matched + " matching offer(s) (" + res.new_offers + " new).",
      "success",
    );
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
    });
    await load();
    notice("gmail-config-status", "Scan rules saved.", "success");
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

    $("gmail-keywords").value = (state.config.keywords ?? []).join("\n");
    $("gmail-lookback-days").value = state.config.lookback_days ?? 7;
    $("gmail-max-messages").value = state.config.max_messages ?? 50;

    const offers = state.offers ?? [];
    setCountBadge("gmail-offer-count", offers.length);
    const goodBooks = goodBookOptions(books);
    const rows = offers.map(offer => offerRow(offer, goodBooks, {
      reloadGmail: load,
      reloadWorkspace: reload,
      shouldDeleteAfterAdd: () => deleteAfterAddBox.checked,
      imapConfigured: Boolean(state.configured),
    }));
    $("gmail-offer-list").replaceChildren(
      ...(rows.length
        ? rows
        : [element("li", "No reload offer emails detected yet. Click Scan inbox for offers to check recent emails.", "empty-row")]),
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

function offerRow(offer, goodBooks, { reloadGmail, reloadWorkspace, shouldDeleteAfterAdd, imapConfigured }) {
  const detail = element("div", null, "club-detail");
  const meta = [offer.from, dateTime(offer.received_at)].filter(Boolean).join(" · ");
  detail.append(
    element("strong", offer.subject),
    element("span", meta, "muted small"),
  );

  const tags = element("div", null, "chips");
  if (offer.detected_book_name) {
    tags.append(badge(offer.detected_book_name, "good"));
  }
  if (offer.qualifying_stake != null) {
    tags.append(badge("Qualify " + money(offer.qualifying_stake), "neutral"));
  }
  if (offer.free_stake != null) {
    tags.append(badge("Free bet " + money(offer.free_stake), "good"));
  }
  if (offer.min_odds != null) {
    tags.append(badge("Min odds " + offer.min_odds.toFixed(2), "neutral"));
  }
  for (const kw of (offer.matched_keywords ?? []).slice(0, 3)) {
    tags.append(badge(kw, "warn"));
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
    "primary small",
    () => run(addBtn, "gmail-status", async () => {
      const book = select.value;
      if (!book) throw new Error("Choose a bookmaker before adding to To-dos.");
      const deleteEmail = shouldDeleteAfterAdd();
      const res = await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/add-todo", "POST", {
        book,
        qualifying_count: offer.qualifying_stake != null ? 1 : 0,
        qualifying_stake: offer.qualifying_stake ?? null,
        free_count: 1,
        free_stake: offer.free_stake ?? null,
        min_back: offer.min_odds ?? null,
        delete_email: deleteEmail,
      });
      await Promise.all([reloadWorkspace({ resetMatcher: false }), reloadGmail()]);
      if (res.email_deleted) {
        const dest = res.deleted_destination ? "moved email to " + res.deleted_destination : "deleted email from mailbox";
        notice("gmail-status", "Added " + res.added + " bet(s) to To-dos and " + dest + ".", "success");
      } else if (res.delete_error) {
        notice("gmail-status", "Added " + res.added + " bet(s) to To-dos, but could not delete the email: " + res.delete_error, true);
      } else {
        notice("gmail-status", "Added " + res.added + " bet(s) to To-dos.", "success");
      }
    }),
  );
  addBtn.disabled = !goodBooks.length;

  const deleteBtn = button("Delete email", "small danger-ghost", () => run(deleteBtn, "gmail-status", async () => {
    if (!window.confirm("Move \"" + offer.subject + "\" to Trash/Bin in your email inbox?")) return;
    const res = await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/delete-email", "POST");
    await reloadGmail();
    const dest = res?.destination ? "Moved email to " + res.destination + "." : "Deleted email from mailbox.";
    notice("gmail-status", dest, "success");
  }));
  deleteBtn.disabled = !imapConfigured;

  const dismissBtn = button("Dismiss", "small", () => run(dismissBtn, "gmail-status", async () => {
    await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/dismiss", "POST");
    await reloadGmail();
  }));

  actions.append(select, addBtn, deleteBtn, dismissBtn);
  const li = element("li", null, "row");
  li.append(detail, actions);
  return li;
}
