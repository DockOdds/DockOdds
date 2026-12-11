import { $, api, badge, dateTime, notice, number, run, submit } from "./ui.js";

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

  function showMaintenance(status) {
    if (!status) return;
    $("cleanup-interval").value = status.config.interval_minutes;
    $("calc-retention").value = status.config.calc_retention_days;
    $("bet-retention").value = status.config.bet_retention_days;
    const last = status.last_run;
    notice(
      "maintenance-last-run",
      last ? formatRun(last) : "No cleanup run yet.",
      last ? "info" : false,
    );
  }

  submit("maintenance-form", "maintenance-status", async () => {
    await api("/api/maintenance", "PUT", {
      interval_minutes: Math.trunc(number("cleanup-interval") ?? 0),
      calc_retention_days: Math.trunc(number("calc-retention") ?? 0),
      bet_retention_days: Math.trunc(number("bet-retention") ?? 1),
    });
    await reload();
    notice("maintenance-status", "Cleanup schedule saved.", "success");
  });

  $("run-cleanup").addEventListener("click", () => run($("run-cleanup"), "maintenance-status", async () => {
    const report = await api("/api/maintenance/run", "POST");
    await reload();
    notice("maintenance-last-run", formatRun(report), "info");
    notice("maintenance-status", "Cleanup and summarise complete.", "success");
  }));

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

function formatRun(report) {
  return "Last run " + dateTime(report.ran_at)
    + " · Condensed " + report.condensed_calculations + " calc, "
    + report.condensed_bets + " bets · Pruned " + report.pruned_odds + " stale odds";
}
