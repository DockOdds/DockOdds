import { $, api, badge, button, dateTime, element, notice, number, providerName, run, submit } from "./ui.js";

const apiProviders = ["the_odds_api", "oddspapi"];
const resetDateFmt = new Intl.DateTimeFormat("en-GB", { day: "numeric", month: "short", year: "numeric", timeZone: "UTC" });

function formatResetDate(isoDate) {
  if (!isoDate) return "1st of next month";
  return resetDateFmt.format(new Date(isoDate + "T00:00:00Z"));
}

export function setupSettings(reload) {
  let workspace;

  $("exchange").addEventListener("change", () => {
    $("commission").value = workspace.settings.commission_rates[$("exchange").value];
  });
  submit("settings-form", "settings-status", async () => {
    const exchange = $("exchange").value;
    const prev = workspace.settings.value;
    await api("/api/settings", "PUT", {
      provider: $("provider").value,
      value: {
        exchange,
        commission: number("commission"),
        stake: prev.stake,
        share_linked_blocks: $("linked-blocks").checked,
        matched_exchange: prev.matched_exchange === exchange ? null : (prev.matched_exchange ?? null),
      },
    });
    await reload({ resetMatcher: true });
    notice("settings-status", "Settings saved.", "success");
  });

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

  function showApiUsage(settings) {
    const list = $("settings-api-usage");
    if (!list || !settings) return;
    const byProvider = new Map((settings.api_usage ?? []).map(item => [item.provider, item]));
    const defaultReset = settings.quota_resets_on ?? "";
    const limits = settings.api_limits ?? {};

    list.replaceChildren(...apiProviders.map(id => {
      const usage = byProvider.get(id);
      const configured = Boolean(settings.keys?.[id]);
      const active = settings.provider === id;
      const spent = usage?.spent ?? 0;
      const limit = usage?.limit ?? limits[id] ?? (id === "oddspapi" ? 250 : 500);
      const pct = limit > 0 ? Math.min(100, Math.round((spent / limit) * 100)) : (spent > 0 ? 100 : 0);
      const resetsOn = usage?.resets_on ?? defaultReset;

      const card = element("li", null, "api-usage-card");

      const head = element("div", null, "api-usage-head");
      head.append(element("strong", providerName(id) ?? id));
      if (active && configured) head.append(badge("Active", "good"));
      else if (configured) head.append(badge("Configured", "accent"));
      else if (active) head.append(badge("Active · No key", "warn"));
      else head.append(badge("Not set", "neutral"));
      card.append(head);

      const meter = document.createElement("meter");
      meter.className = "api-usage-meter";
      meter.min = 0;
      meter.max = Math.max(limit, 1);
      meter.low = Math.max(1, Math.floor(limit * 0.8));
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
      addStat("Monthly usage", spent + " / " + limit + " (" + pct + "%)");
      addStat(
        "Provider balance",
        !configured
          ? "Add key to track"
          : usage?.remaining != null
            ? usage.remaining + " remaining"
            : "Not checked yet"
      );
      addStat("Quota refresh date", formatResetDate(resetsOn));
      addStat(
        "Last refreshed",
        usage?.last_refreshed_at ? dateTime(usage.last_refreshed_at) : "Never"
      );
      card.append(stats);
      return card;
    }));
  }

  return {
    render(data) {
      workspace = data;
      const { provider, value } = data.settings;
      $("provider").value = provider;
      $("exchange").value = value.exchange;
      $("commission").value = value.commission;
      $("linked-blocks").checked = value.share_linked_blocks;
      showKey();
      showApiUsage(data.settings);
      showMaintenance(data.maintenance);
      showSports(data.settings.sports);
    },
    renderUsage: showApiUsage,
  };
}
