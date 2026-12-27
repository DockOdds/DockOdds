import { $, api, badge, button, copyText, dateTime, element, notice, number, providerName, run, submit } from "./ui.js";

const apiProviders = ["the_odds_api", "oddspapi", "propline"];
const resetDateFmt = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });
const themePresets = {
  forest: {
    banner_start: "#16392e", banner_end: "#112d24", banner_angle: 180,
    accent: "#126149", background: "#f2f5f3",
    usage_high: "#0f6b4a", usage_mid: "#d97706", usage_low: "#b4232c",
    usage_warn_pct: 80, usage_smooth: true,
  },
  ocean: {
    banner_start: "#0f2e4d", banner_end: "#0a1f36", banner_angle: 165,
    accent: "#1565c0", background: "#f1f5f9",
    usage_high: "#0ea5e9", usage_mid: "#f59e0b", usage_low: "#ef4444",
    usage_warn_pct: 80, usage_smooth: true,
  },
  slate: {
    banner_start: "#1f2937", banner_end: "#111827", banner_angle: 180,
    accent: "#374151", background: "#f3f4f6",
    usage_high: "#10b981", usage_mid: "#f59e0b", usage_low: "#ef4444",
    usage_warn_pct: 80, usage_smooth: true,
  },
  plum: {
    banner_start: "#3b1647", banner_end: "#240d2e", banner_angle: 150,
    accent: "#7c3aed", background: "#f6f3fa",
    usage_high: "#10b981", usage_mid: "#f59e0b", usage_low: "#e11d48",
    usage_warn_pct: 80, usage_smooth: true,
  },
  sunset: {
    banner_start: "#4a1d1f", banner_end: "#2b1114", banner_angle: 140,
    accent: "#b45309", background: "#faf5f2",
    usage_high: "#16a34a", usage_mid: "#ea580c", usage_low: "#dc2626",
    usage_warn_pct: 80, usage_smooth: true,
  },
};

function formatResetDate(isoDate) {
  if (!isoDate) return "1st of next month";
  return resetDateFmt.format(new Date(isoDate + "T00:00:00Z"));
}

export function setupSettings(reload, { onThemePreview, onThemeSaved } = {}) {
  let workspace;
  let activeTab = "matching";

  function showTab(tab) {
    activeTab = tab;
    for (const btn of $("settings-tabs").querySelectorAll("button[data-settings-tab]")) {
      const active = btn.dataset.settingsTab === tab;
      btn.setAttribute("aria-pressed", String(active));
      btn.setAttribute("aria-selected", String(active));
    }
    for (const panel of $("settings").querySelectorAll("[data-settings-panel]")) {
      panel.hidden = panel.dataset.settingsPanel !== tab;
    }
  }

  $("settings-tabs").addEventListener("click", event => {
    const btn = event.target.closest("button[data-settings-tab]");
    if (btn) {
      showTab(btn.dataset.settingsTab);
      if (btn.dataset.settingsTab === "email") loadImap();
    }
  });

  function showImap(info) {
    const enabled = Boolean(info?.enabled);
    const configured = Boolean(info?.configured);
    $("imap-enabled").checked = enabled;
    $("imap-config-body").hidden = !enabled;
    $("imap-email").value = info?.email ?? "";
    $("imap-host").value = info?.host || "imap.gmail.com";
    $("imap-port").value = info?.port || 993;
    $("imap-mailbox").value = info?.mailbox || "INBOX";
    $("imap-password").placeholder = info?.has_password
      ? "Saved — leave blank to keep existing App Password"
      : "16-character Google App Password";
    $("imap-remove").hidden = !configured && !info?.has_password;
    $("imap-test").disabled = !configured;
    const cfg = info?.config ?? {};
    const filters = cfg.filters ?? {};
    $("imap-lookback-days").value = cfg.lookback_days ?? 7;
    $("imap-max-messages").value = cfg.max_messages ?? 50;
    $("imap-keywords").value = Array.isArray(cfg.keywords) ? cfg.keywords.join(", ") : "";
    $("imap-allow-singles").checked = filters.allow_singles ?? true;
    $("imap-allow-accas").checked = filters.allow_accas ?? true;
    $("imap-exclude-bet-builders").checked = filters.exclude_bet_builders ?? true;
    $("imap-exclude-non-sports").checked = filters.exclude_non_sports ?? true;
    $("imap-auto-add").checked = Boolean(cfg.auto_add_todos);
    $("imap-delete-after-add").checked = Boolean(cfg.delete_after_add);
    $("imap-badge").replaceChildren(
      !enabled
        ? badge("Off", "neutral")
        : configured
          ? badge("Configured", "good")
          : badge("Enabled · Not configured", "warn"),
    );
  }

  $("imap-enabled").addEventListener("change", () => run($("imap-enabled"), "imap-status", async () => {
    const enabled = $("imap-enabled").checked;
    try {
      await api("/api/gmail/enabled", "PUT", { enabled });
      await reload({ resetMatcher: false });
      await loadImap();
      notice(
        "imap-status",
        enabled
          ? "Email offer scanner enabled — the Email tab is now visible in the top navigation."
          : "Email offer scanner disabled — the Email page is hidden.",
        "success",
      );
    } catch (error) {
      $("imap-enabled").checked = !enabled;
      throw error;
    }
  }));

  async function loadImap() {
    try {
      const info = await api("/api/gmail");
      showImap(info);
    } catch {
      // Surface errors only when the user explicitly interacts with the IMAP form.
    }
  }

  submit("imap-form", "imap-status", async () => {
    await api("/api/gmail/imap", "PUT", {
      email: $("imap-email").value,
      password: $("imap-password").value,
      host: $("imap-host").value,
      port: Math.trunc(number("imap-port") ?? 993),
      mailbox: $("imap-mailbox").value,
    });
    $("imap-password").value = "";
    await reload({ resetMatcher: false });
    await loadImap();
    notice("imap-status", "Email IMAP settings saved. Click Test connection to verify.", "success");
  });

  submit("imap-rules-form", "imap-status", async () => {
    const keywords = $("imap-keywords").value
      .split(",")
      .map(part => part.trim())
      .filter(Boolean);
    await api("/api/gmail/config", "PUT", {
      keywords,
      lookback_days: Math.trunc(number("imap-lookback-days") ?? 7),
      max_messages: Math.trunc(number("imap-max-messages") ?? 50),
      filters: {
        allow_singles: $("imap-allow-singles").checked,
        allow_accas: $("imap-allow-accas").checked,
        exclude_bet_builders: $("imap-exclude-bet-builders").checked,
        exclude_non_sports: $("imap-exclude-non-sports").checked,
      },
      auto_add_todos: $("imap-auto-add").checked,
      delete_after_add: $("imap-delete-after-add").checked,
    });
    await loadImap();
    notice("imap-status", "Email scanner rules saved.", "success");
  });

  $("imap-test").addEventListener("click", () => run($("imap-test"), "imap-status", async () => {
    const res = await api("/api/gmail/test", "POST");
    notice("imap-status", res?.message || "IMAP connection succeeded.", "success");
  }));

  $("imap-remove").addEventListener("click", () => run($("imap-remove"), "imap-status", async () => {
    if (!window.confirm("Remove your saved email address and IMAP App Password from DockOdds?")) return;
    await api("/api/gmail/imap", "DELETE");
    $("imap-password").value = "";
    await reload({ resetMatcher: false });
    await loadImap();
    notice("imap-status", "Email credentials removed and Email page hidden.", "success");
  }));

  $("exchange").addEventListener("change", () => {
    $("commission").value = workspace.settings.commission_rates[$("exchange").value];
  });
  submit("settings-form", "settings-status", async () => {
    const exchange = $("exchange").value;
    const prev = workspace.settings.value;
    await api("/api/settings", "PUT", {
      provider: $("provider").value,
      value: {
        currency: $("currency").value,
        exchange,
        commission: number("commission"),
        stake: number("calculator-default-stake") ?? prev.stake,
        share_linked_blocks: $("linked-blocks").checked,
        matched_exchange: prev.matched_exchange === exchange ? null : (prev.matched_exchange ?? null),
        match_days: Math.trunc(number("match-days") ?? 7),
        max_matches: Math.trunc(number("max-matches") ?? 40),
        odds_monthly_limit: prev.odds_monthly_limit ?? null,
        oddspapi_monthly_limit: prev.oddspapi_monthly_limit ?? null,
        propline_daily_limit: prev.propline_daily_limit ?? null,
        qualifying_min_odds: number("qualifying-min-odds"),
        qualifying_max_odds: number("qualifying-max-odds"),
        freebet_min_odds: number("freebet-min-odds"),
        freebet_max_odds: number("freebet-max-odds"),
        ev_qualifying_loss_pct: number("ev-qualifying-loss-pct") ?? 5.0,
        ev_freebet_snr_pct: number("ev-freebet-snr-pct") ?? 75.0,
        ev_min_threshold: number("ev-min-threshold") ?? 0.0,
        ev_auto_prune: $("ev-auto-prune").checked,
        daily_offers_enabled: $("daily-offers-enabled").checked,
        default_deposit_amount: number("default-deposit-amount") ?? 25,
        confirm_refresh_popup: $("confirm-refresh-popup").checked,
        auto_refresh_enabled: $("auto-refresh-enabled").checked,
      },
    });
    await reload({ resetMatcher: true });
    notice("settings-status", "Settings saved.", "success");
  });

  submit("api-limits-form", "api-limits-status", async () => {
    await api("/api/settings/api-limits", "PUT", {
      the_odds_api: Math.trunc(number("limit-odds-api") ?? 500),
      oddspapi: Math.trunc(number("limit-oddspapi") ?? 250),
      propline: Math.trunc(number("limit-propline") ?? 1000),
    });
    await reload({ resetMatcher: false });
    notice("api-limits-status", "API usage caps saved.", "success");
  });

  function showExternalApi(info) {
    const enabled = Boolean(info?.enabled);
    const hasToken = Boolean(info?.token_configured);
    $("external-api-enabled").checked = enabled;
    $("revoke-external-token").hidden = !hasToken;
    $("generate-external-token").textContent = hasToken ? "Rotate token" : "Generate token";
    const [label, tone] = !enabled
      ? ["Disabled", "neutral"]
      : hasToken
        ? ["Enabled · Token active", "good"]
        : ["Enabled · No token", "warn"];
    $("external-api-badge").replaceChildren(badge(label, tone));
  }

  submit("external-api-form", "external-api-status", async () => {
    const enabled = $("external-api-enabled").checked;
    await api("/api/settings/external-api", "PUT", { enabled });
    await reload({ resetMatcher: false });
    notice(
      "external-api-status",
      enabled ? "Agent REST API enabled." : "Agent REST API disabled.",
      "success",
    );
  });

  $("generate-external-token").addEventListener("click", () => run($("generate-external-token"), "external-api-status", async () => {
    const hasToken = Boolean(workspace?.settings.external_api?.token_configured);
    if (hasToken && !window.confirm("Rotate the External API token? Any existing scripts using the old token will stop working immediately.")) {
      return;
    }
    const created = await api("/api/settings/external-api/token", "POST");
    $("external-token-value").textContent = created.token;
    $("external-token-box").hidden = false;
    await reload({ resetMatcher: false });
    notice("external-api-status", "New Bearer token generated — copy it now.", "success");
  }));

  $("copy-external-token").addEventListener("click", () => {
    const token = $("external-token-value").textContent;
    if (token) copyText(token, $("copy-external-token"), "Copy token");
  });

  $("revoke-external-token").addEventListener("click", () => run($("revoke-external-token"), "external-api-status", async () => {
    if (!window.confirm("Revoke the External API token? External submissions will be rejected until a new token is generated.")) {
      return;
    }
    await api("/api/settings/external-api/token", "DELETE");
    $("external-token-value").textContent = "";
    $("external-token-box").hidden = true;
    await reload({ resetMatcher: false });
    notice("external-api-status", "External API token revoked.", "success");
  }));

  function keyPath() {
    return "/api/settings/keys/" + $("key-provider").value;
  }
  function showKey() {
    const configured = workspace.settings.keys[$("key-provider").value];
    $("remove-key").hidden = !configured;
    $("api-key").value = "";
    $("key-badge").replaceChildren(badge(configured ? "Configured" : "Not set", configured ? "good" : "neutral"));
    notice("key-status", configured ? "Key saved in private store." : "No key saved for this provider.");
  }
  $("key-provider").addEventListener("change", showKey);
  submit("key-form", "key-status", async () => {
    await api(keyPath(), "PUT", { key: $("api-key").value });
    $("api-key").value = "";
    await reload({ resetMatcher: true });
    notice("key-status", "Key saved.", "success");
  });
  $("remove-key").addEventListener("click", () => run($("remove-key"), "key-status", async () => {
    if (!window.confirm("Remove the selected provider key?")) return;
    await api(keyPath(), "DELETE");
    await reload({ resetMatcher: true });
    notice("key-status", "Key removed.", "success");
  }));

  function syncStrategyState() {
    $("profit-strategy").disabled = !$("auto-log-profit").checked;
  }

  function showMaintenance(status) {
    if (!status?.config) return;
    $("bet-retention").value = status.config.bet_retention_days;
    $("auto-log-profit").checked = Boolean(status.config.auto_log_profit);
    $("profit-strategy").value = status.config.profit_strategy ?? "lesser";
    syncStrategyState();
  }

  $("auto-log-profit").addEventListener("change", syncStrategyState);

  submit("maintenance-form", "maintenance-status", async () => {
    await api("/api/maintenance", "PUT", {
      bet_retention_days: Math.trunc(number("bet-retention") ?? 180),
      auto_log_profit: $("auto-log-profit").checked,
      profit_strategy: $("profit-strategy").value,
    });
    await reload();
    notice("maintenance-status", "Bet history and auto-log settings saved.", "success");
  });

  async function saveSports(nextSports, message) {
    await api("/api/settings/sports", "PUT", { sports: nextSports });
    await reload({ resetMatcher: false });
    notice("sports-status", message, "success");
  }

  function cloneSports() {
    return (workspace?.settings.sports ?? []).map(sport => ({
      ...sport,
      leagues: (sport.leagues ?? []).map(league => ({ ...league })),
    }));
  }

  function showSports(sports) {
    const list = sports ?? [];
    $("sport-names").replaceChildren(...list.map(sport => new Option(sport.name, sport.name)));
    $("sports-list").replaceChildren(...list.map(sport => {
      const row = element("li", null, "row sport-row");
      const main = element("div", null, "sport-row-main");

      const checkLabel = element("label", null, "check");
      const toggle = document.createElement("input");
      toggle.type = "checkbox";
      toggle.checked = Boolean(sport.enabled);
      toggle.addEventListener("change", () => run(toggle, "sports-status", async () => {
        const next = cloneSports();
        const item = next.find(entry => entry.id === sport.id);
        if (item) item.enabled = toggle.checked;
        try {
          await saveSports(next, sport.name + (toggle.checked ? " enabled." : " disabled."));
        } catch (error) {
          toggle.checked = !toggle.checked;
          throw error;
        }
      }));
      checkLabel.append(toggle, element("strong", sport.name));
      main.append(checkLabel);

      const chips = element("div", null, "sport-leagues");
      for (const league of sport.leagues ?? []) {
        const chip = element("span", null, "league-chip");
        chip.append(document.createTextNode(league.name + " "), element("code", league.key));
        if (sport.leagues.length > 1) {
          const rm = button("×", () => run(rm, "sports-status", async () => {
            const next = cloneSports();
            const item = next.find(entry => entry.id === sport.id);
            if (!item) return;
            item.leagues = item.leagues.filter(entry => entry.key !== league.key);
            await saveSports(next, "Removed " + league.name + ".");
          }));
          rm.setAttribute("aria-label", "Remove " + league.name);
          chip.append(rm);
        }
        chips.append(chip);
      }
      main.append(chips);
      row.append(main);

      if (list.length > 1) {
        const del = button("Remove", () => run(del, "sports-status", async () => {
          const next = cloneSports().filter(entry => entry.id !== sport.id);
          await saveSports(next, "Removed " + sport.name + ".");
        }), "small danger-ghost");
        row.append(del);
      }
      return row;
    }));
  }

  submit("sport-add-form", "sports-status", async () => {
    const sportName = $("sport-name").value.trim();
    const leagueName = $("sport-league-name").value.trim();
    const leagueKey = $("sport-league-key").value.trim().toLowerCase();
    if (!sportName || !leagueName || !leagueKey) return;
    const next = cloneSports();
    const existing = next.find(item => item.name.toLowerCase() === sportName.toLowerCase());
    if (existing) {
      existing.enabled = true;
      existing.leagues.push({ key: leagueKey, name: leagueName });
    } else {
      next.push({ id: "", name: sportName, enabled: true, leagues: [{ key: leagueKey, name: leagueName }] });
    }
    await saveSports(next, "Added " + leagueName + " under " + (existing?.name ?? sportName) + ".");
    $("sport-league-name").value = "";
    $("sport-league-key").value = "";
  });

  $("reset-sports").addEventListener("click", () => run($("reset-sports"), "sports-status", async () => {
    if (!window.confirm("Reset the sports list back to defaults?")) return;
    await api("/api/settings/sports/reset", "POST");
    await reload({ resetMatcher: false });
    notice("sports-status", "Sports list reset to defaults.", "success");
  }));

  function readThemeForm() {
    return {
      banner_start: $("theme-banner-start").value,
      banner_end: $("theme-banner-end").value,
      banner_angle: Math.trunc(number("theme-banner-angle") ?? 180),
      accent: $("theme-accent").value,
      background: $("theme-background").value,
      usage_high: $("theme-usage-high").value,
      usage_mid: $("theme-usage-mid").value,
      usage_low: $("theme-usage-low").value,
      usage_warn_pct: Math.trunc(number("theme-usage-warn-pct") ?? 80),
      usage_smooth: $("theme-usage-smooth").checked,
    };
  }

  function showTheme(raw) {
    const theme = { ...themePresets.forest, ...(raw ?? {}) };
    $("theme-banner-start").value = theme.banner_start;
    $("theme-banner-end").value = theme.banner_end;
    $("theme-banner-angle").value = theme.banner_angle;
    $("theme-accent").value = theme.accent;
    $("theme-background").value = theme.background;
    $("theme-usage-high").value = theme.usage_high;
    $("theme-usage-mid").value = theme.usage_mid;
    $("theme-usage-low").value = theme.usage_low;
    $("theme-usage-warn-pct").value = theme.usage_warn_pct;
    $("theme-usage-smooth").checked = Boolean(theme.usage_smooth);
  }

  $("theme-form").addEventListener("input", () => {
    if (onThemePreview) onThemePreview(readThemeForm());
  });
  $("theme-presets").addEventListener("click", event => {
    const chip = event.target.closest("button[data-preset]");
    const preset = chip && themePresets[chip.dataset.preset];
    if (!preset) return;
    showTheme(preset);
    if (onThemePreview) onThemePreview(preset);
    notice("theme-status", "Previewing " + chip.textContent + " preset — click Save colours to keep it.", "info");
  });
  submit("theme-form", "theme-status", async () => {
    const saved = await api("/api/settings/theme", "PUT", readThemeForm());
    if (onThemeSaved) onThemeSaved(saved);
    await reload({ resetMatcher: false });
    notice("theme-status", "Colours saved.", "success");
  });
  $("reset-theme").addEventListener("click", () => run($("reset-theme"), "theme-status", async () => {
    const saved = await api("/api/settings/theme/reset", "POST");
    if (onThemeSaved) onThemeSaved(saved);
    await reload({ resetMatcher: false });
    notice("theme-status", "Colours reset to defaults.", "success");
  }));

  function showApiUsage(settings) {
    const list = $("settings-api-usage");
    if (!list || !settings) return;
    const byProvider = new Map((settings.api_usage ?? []).map(item => [item.provider, item]));
    const defaultReset = settings.quota_resets_on ?? "";
    const defaultDailyReset = settings.daily_quota_resets_on ?? "";
    const limits = settings.api_limits ?? {};

    list.replaceChildren(...apiProviders.map(id => {
      const usage = byProvider.get(id);
      const isDaily = (usage?.period ?? (id === "propline" ? "daily" : "monthly")) === "daily";
      const configured = Boolean(settings.keys?.[id]);
      const active = settings.provider === id;
      const spent = usage?.spent ?? 0;
      const defaultCap = id === "oddspapi" ? 250 : id === "propline" ? 1000 : 500;
      const limit = usage?.limit ?? limits[id] ?? defaultCap;
      const pct = limit > 0 ? Math.min(100, Math.round((spent / limit) * 100)) : (spent > 0 ? 100 : 0);
      const resetsOn = usage?.resets_on ?? (isDaily ? defaultDailyReset : defaultReset);

      const card = element("li", null, "api-usage-card");

      const head = element("div", null, "api-usage-head");
      head.append(element("strong", providerName(id) ?? id));
      if (active && configured) head.append(badge("Active", "good"));
      else if (configured) head.append(badge("Configured", "accent"));
      else if (active) head.append(badge("Active · No key", "warn"));
      else head.append(badge("Not set", "neutral"));
      card.append(head);

      const warnRatio = (settings.theme?.usage_warn_pct ?? 80) / 100;
      const meter = document.createElement("meter");
      meter.className = "api-usage-meter";
      meter.min = 0;
      meter.max = Math.max(limit, 1);
      meter.low = Math.max(1, Math.floor(limit * warnRatio));
      meter.high = Math.max(1, limit);
      meter.optimum = 0;
      meter.value = Math.min(spent, Math.max(limit, 1));
      card.append(meter);

      const stats = element("dl", null, "api-stats");
      const addStat = (label, value) => {
        const box = element("div");
        box.append(element("dt", label), element("dd", value));
        stats.append(box);
      };
      addStat(isDaily ? "Daily usage" : "Monthly usage", spent + " / " + limit + " (" + pct + "%)");
      addStat(
        "Provider balance",
        !configured
          ? "Add key to track"
          : usage?.remaining != null
            ? usage.remaining + (isDaily ? " remaining today" : " remaining")
            : "Not checked yet"
      );
      addStat(
        "Quota refresh date",
        isDaily ? "Daily 00:00 UTC (" + formatResetDate(resetsOn) + ")" : formatResetDate(resetsOn)
      );
      addStat(
        "Last refreshed",
        usage?.last_refreshed_at ? dateTime(usage.last_refreshed_at) : "Never"
      );
      card.append(stats);
      return card;
    }));
  }

  async function downloadExport(url, fallbackName, statusId, trigger) {
    await run(trigger, statusId, async () => {
      const response = await fetch(url, { credentials: "same-origin" });
      if (response.status === 401) {
        window.dispatchEvent(new CustomEvent("session-expired"));
        throw new Error("Sign in to export workspace data.");
      }
      if (!response.ok) {
        const text = await response.text();
        let message = "Export failed.";
        try {
          message = JSON.parse(text).error || message;
        } catch {}
        throw new Error(message);
      }
      const blob = await response.blob();
      const disposition = response.headers.get("content-disposition") || "";
      const match = /filename="([^"]+)"/i.exec(disposition);
      const filename = match ? match[1] : fallbackName;
      const objectUrl = URL.createObjectURL(blob);
      try {
        const link = document.createElement("a");
        link.href = objectUrl;
        link.download = filename;
        document.body.append(link);
        link.click();
        link.remove();
      } finally {
        URL.revokeObjectURL(objectUrl);
      }
      notice(statusId, "Downloaded " + filename + ".", "success");
    });
  }

  $("export-json")?.addEventListener("click", () => {
    downloadExport("/api/data/export", "dockodds-export.json", "export-status", $("export-json"));
  });

  $("export-csv")?.addEventListener("click", () => {
    downloadExport("/api/data/export/bets.csv", "dockodds-bets.csv", "export-status", $("export-csv"));
  });

  $("import-file")?.addEventListener("change", () => {
    const file = $("import-file").files?.[0];
    const isCsv = Boolean(file && file.name.toLowerCase().endsWith(".csv"));
    if ($("import-mode-label")) $("import-mode-label").hidden = isCsv;
  });

  submit("import-form", "import-status", async () => {
    const file = $("import-file")?.files?.[0];
    if (!file) throw new Error("Choose a DockOdds .json or .csv file first.");
    if (file.size > 4 * 1024 * 1024) {
      throw new Error("Import files must be 4 MiB or smaller.");
    }
    const text = await file.text();
    const trimmed = text.replace(/^\uFEFF/, "").trim();
    if (!trimmed) throw new Error("The selected file is empty.");
    const isJson = file.name.toLowerCase().endsWith(".json") || trimmed.startsWith("{");

    if (isJson) {
      const mode = $("import-mode")?.value === "replace" ? "replace" : "merge";
      if (
        mode === "replace"
        && !window.confirm("Replace all current bookmakers, to-dos, bet clubs, deposits, bets, and settings with this backup? Passwords and API keys will not be changed.")
      ) {
        return;
      }
      const response = await fetch("/api/data/import?mode=" + encodeURIComponent(mode), {
        method: "POST",
        credentials: "same-origin",
        headers: {
          "content-type": "application/json; charset=utf-8",
          "x-matched-better": "web",
        },
        body: trimmed,
      });
      if (response.status === 401) {
        window.dispatchEvent(new CustomEvent("session-expired"));
        throw new Error("Sign in to import workspace data.");
      }
      const raw = await response.text();
      let result = null;
      try {
        result = JSON.parse(raw);
      } catch {}
      if (!response.ok) throw new Error(result?.error || "Could not import JSON file.");
      $("import-form").reset();
      if ($("import-mode-label")) $("import-mode-label").hidden = false;
      await reload({ resetMatcher: true });
      const parts = [
        result.books ? result.books + " bookies" : null,
        result.bets ? result.bets + " bets" : null,
        result.tasks ? result.tasks + " to-dos" : null,
        result.deposits ? result.deposits + " deposits" : null,
        result.clubs ? result.clubs + " clubs" : null,
        result.settings_imported ? "settings" : null,
      ].filter(Boolean);
      notice(
        "import-status",
        "Imported (" + result.mode + "): " + (parts.length ? parts.join(", ") : result.total_records + " records") + ".",
        "success",
      );
      return;
    }

    const response = await fetch("/api/data/import/bets-csv", {
      method: "POST",
      credentials: "same-origin",
      headers: {
        "content-type": "text/csv; charset=utf-8",
        "x-matched-better": "web",
      },
      body: text,
    });
    if (response.status === 401) {
      window.dispatchEvent(new CustomEvent("session-expired"));
      throw new Error("Sign in to import bets.");
    }
    const raw = await response.text();
    let result = null;
    try {
      result = JSON.parse(raw);
    } catch {}
    if (!response.ok) throw new Error(result?.error || "Could not import CSV file.");
    $("import-form").reset();
    if ($("import-mode-label")) $("import-mode-label").hidden = false;
    await reload({ resetMatcher: true });
    const summary = [
      result.imported + " new bet" + (result.imported === 1 ? "" : "s"),
      result.updated ? result.updated + " updated" : null,
      result.created_books ? result.created_books + " bookie" + (result.created_books === 1 ? "" : "s") + " added" : null,
    ].filter(Boolean).join(", ");
    notice("import-status", "CSV import complete: " + summary + ".", "success");
  });

  return {
    render(data) {
      workspace = data;
      const { provider, value, api_limits } = data.settings;
      $("provider").value = provider;
      $("currency").value = value.currency ?? "GBP";
      $("exchange").value = value.exchange;
      $("commission").value = value.commission;
      $("calculator-default-stake").value = value.stake ?? 10;
      $("default-deposit-amount").value = value.default_deposit_amount ?? 25;
      $("match-days").value = value.match_days ?? 7;
      $("max-matches").value = value.max_matches ?? 40;
      $("qualifying-min-odds").value = value.qualifying_min_odds ?? "";
      $("qualifying-max-odds").value = value.qualifying_max_odds ?? "";
      $("freebet-min-odds").value = value.freebet_min_odds ?? "";
      $("freebet-max-odds").value = value.freebet_max_odds ?? "";
      $("ev-qualifying-loss-pct").value = value.ev_qualifying_loss_pct ?? 5.0;
      $("ev-freebet-snr-pct").value = value.ev_freebet_snr_pct ?? 75.0;
      $("ev-min-threshold").value = value.ev_min_threshold ?? 0.0;
      $("ev-auto-prune").checked = value.ev_auto_prune ?? true;
      $("daily-offers-enabled").checked = value.daily_offers_enabled ?? true;
      $("confirm-refresh-popup").checked = Boolean(value.confirm_refresh_popup);
      $("auto-refresh-enabled").checked = Boolean(value.auto_refresh_enabled);
      $("linked-blocks").checked = value.share_linked_blocks;
      $("limit-odds-api").value = api_limits?.the_odds_api ?? 500;
      $("limit-oddspapi").value = api_limits?.oddspapi ?? 250;
      $("limit-propline").value = api_limits?.propline ?? 1000;
      showTab(activeTab);
      showKey();
      showExternalApi(data.settings.external_api);
      showTheme(data.settings.theme);
      showApiUsage(data.settings);
      showMaintenance(data.maintenance);
      showSports(data.settings.sports);
      loadImap();
    },
    renderUsage: showApiUsage,
    openTab(tab) {
      showTab(tab);
      if (tab === "email") loadImap();
    },
  };
}
