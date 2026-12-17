import {
  $, api, badge, button, copyText, dateTime, element, goodBookOptions, money,
  notice, run, setCountBadge, submit,
} from "./ui.js";

const callbackMessages = {
  connected: ["Connected to Gmail. Click Scan Gmail for offers to check recent emails.", "success"],
  cancelled: ["Google sign-in was cancelled.", "info"],
  expired: ["Google sign-in session expired. Please try again.", true],
  exchange_failed: ["Google rejected the sign-in code. Check your Client ID, Secret, and Redirect URI.", true],
  profile_failed: ["Signed in, but could not read your Gmail profile. Check that the Gmail API is enabled.", true],
  storage_error: ["Could not save Google tokens to the local vault.", true],
  error: ["Google sign-in could not be completed.", true],
};

export function setupGmail({ reload }) {
  let state = null;
  let books = [];

  const redirectUri = window.location.origin + "/api/gmail/callback";
  $("gmail-redirect-uri").textContent = redirectUri;
  $("gmail-copy-redirect").addEventListener("click", () => {
    copyText(redirectUri, $("gmail-copy-redirect"), "Copy URI");
  });

  $("gmail-signin").addEventListener("click", () => run($("gmail-signin"), "gmail-status", async () => {
    const res = await api("/api/gmail/auth/start", "POST");
    if (!res?.url) throw new Error("Could not start Google sign-in.");
    window.location.assign(res.url);
  }));

  $("gmail-scan").addEventListener("click", () => run($("gmail-scan"), "gmail-status", async () => {
    const res = await api("/api/gmail/scan", "POST");
    await load();
    notice(
      "gmail-status",
      "Scanned " + res.scanned + " email(s) · " + res.matched + " matching offer(s) (" + res.new_offers + " new).",
      "success",
    );
  }));

  $("gmail-disconnect").addEventListener("click", () => run($("gmail-disconnect"), "gmail-status", async () => {
    if (!window.confirm("Disconnect your Gmail account from DockOdds?")) return;
    await api("/api/gmail/disconnect", "POST");
    await load();
    notice("gmail-status", "Gmail disconnected.", "success");
  }));

  submit("gmail-creds-form", "gmail-creds-status", async () => {
    await api("/api/gmail/credentials", "PUT", {
      client_id: $("gmail-client-id").value,
      client_secret: $("gmail-client-secret").value,
    });
    $("gmail-client-secret").value = "";
    await load();
    notice("gmail-creds-status", "Google OAuth credentials saved.", "success");
  });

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
    const badgeEl = $("gmail-connection-badge");
    badgeEl.replaceChildren(
      state.connected
        ? badge("Connected", "good")
        : state.oauth_configured
          ? badge("Ready to sign in", "neutral")
          : badge("Setup required", "warn"),
    );

    $("gmail-account").textContent = state.connected
      ? "Connected as " + (state.email || "Google account") + " (read-only access)."
      : state.oauth_configured
        ? "Client ID saved (" + state.client_id_hint + "). Sign in with Google to scan Gmail."
        : "Save your Google OAuth Client ID below, then sign in with Google.";

    $("gmail-signin").hidden = state.connected;
    $("gmail-signin").disabled = !state.oauth_configured;
    $("gmail-scan").hidden = !state.connected;
    $("gmail-disconnect").hidden = !state.connected;
    $("gmail-oauth-setup").open = !state.oauth_configured;
    $("gmail-last-scan").textContent = state.config.last_scan_at
      ? "Last scanned " + dateTime(state.config.last_scan_at)
      : "";

    $("gmail-keywords").value = (state.config.keywords ?? []).join("\n");
    $("gmail-lookback-days").value = state.config.lookback_days ?? 7;
    $("gmail-max-messages").value = state.config.max_messages ?? 50;

    const offers = state.offers ?? [];
    setCountBadge("gmail-offer-count", offers.length);
    const goodBooks = goodBookOptions(books);
    const rows = offers.map(offer => offerRow(offer, goodBooks, load, reload));
    $("gmail-offer-list").replaceChildren(
      ...(rows.length
        ? rows
        : [element("li", "No reload offer emails detected yet. Connect Gmail and click Scan Gmail for offers.", "empty-row")]),
    );
  }

  async function load() {
    const queryIndex = location.hash.indexOf("?");
    if (queryIndex !== -1) {
      const params = new URLSearchParams(location.hash.slice(queryIndex + 1));
      const status = params.get("status");
      if (status && callbackMessages[status]) {
        const [msg, tone] = callbackMessages[status];
        notice("gmail-status", msg, tone);
      }
      history.replaceState(null, "", "#gmail");
    }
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

function offerRow(offer, goodBooks, reloadGmail, reloadWorkspace) {
  const detail = element("div", null, "club-detail");
  const meta = [offer.from, dateTime(offer.received_at)].filter(Boolean).join(" · ");
  detail.append(element("strong", offer.subject), element("span", meta, "muted small"));

  const badges = element("div", null, "badge-row");
  if (offer.detected_book_name) badges.append(badge(offer.detected_book_name, "good"));
  if (offer.qualifying_stake != null) badges.append(badge("Qual " + money(offer.qualifying_stake), "neutral"));
  if (offer.free_stake != null) badges.append(badge("Free " + money(offer.free_stake), "accent"));
  if (offer.min_odds != null) badges.append(badge("Min odds " + offer.min_odds, "neutral"));
  for (const kw of (offer.matched_keywords ?? []).slice(0, 4)) {
    badges.append(badge(kw, "neutral"));
  }
  if (offer.added_task_id) badges.append(badge("Added to To-dos", "good"));
  detail.append(badges);

  if (offer.snippet) {
    detail.append(element("span", offer.snippet, "muted"));
  }

  const actions = element("div", null, "gmail-offer-actions");
  if (!offer.added_task_id && goodBooks.length) {
    const select = document.createElement("select");
    select.className = "gmail-book-select";
    select.setAttribute("aria-label", "Bookmaker for " + offer.subject);
    for (const [id, name] of goodBooks) {
      const opt = new Option(name, id);
      if (id === offer.detected_book) opt.selected = true;
      select.append(opt);
    }
    const addBtn = button("Add to To-dos", () => run(addBtn, "gmail-status", async () => {
      const qualCount = offer.qualifying_stake != null ? 1 : 0;
      const freeCount = 1;
      await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/add-todo", "POST", {
        book: select.value,
        qualifying_count: qualCount,
        qualifying_stake: offer.qualifying_stake ?? null,
        free_count: freeCount,
        free_stake: offer.free_stake ?? null,
        min_back: offer.min_odds ?? null,
      });
      await Promise.all([reloadGmail(), reloadWorkspace()]);
      notice("gmail-status", "Offer added to To-dos.", "success");
    }), "primary small");
    actions.append(select, addBtn);
  }
  const dismissBtn = button("Dismiss", () => run(dismissBtn, "gmail-status", async () => {
    await api("/api/gmail/offers/" + encodeURIComponent(offer.message_id) + "/dismiss", "POST");
    await reloadGmail();
    notice("gmail-status", "Offer dismissed.", "info");
  }), "danger-ghost small");
  actions.append(dismissBtn);

  const item = element("li", null, "row");
  item.append(detail, actions);
  return item;
}
