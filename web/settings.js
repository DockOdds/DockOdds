import { $, api, badge, notice, number, run, submit } from "./ui.js";

export function setupSettings(reload) {
  let workspace;

  $("exchange").addEventListener("change", () => {
    $("commission").value = workspace.settings.commission_rates[$("exchange").value];
  });
  submit("settings-form", "settings-status", async () => {
    await api("/api/settings", "PUT", {
      provider: $("provider").value,
      value: {
        exchange: $("exchange").value, commission: number("commission"), stake: number("default-stake"),
        share_linked_blocks: $("linked-blocks").checked,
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

  return data => {
    workspace = data;
    const { provider, value } = data.settings;
    $("provider").value = provider;
    $("exchange").value = value.exchange;
    $("commission").value = value.commission;
    $("default-stake").value = value.stake;
    $("linked-blocks").checked = value.share_linked_blocks;
    showKey();
    showMaintenance(data.maintenance);
  };
}
