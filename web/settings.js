import { $, api, bookOptions, notice, number, options, run, submit } from "./ui.js";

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
    notice("settings-status", "Settings saved.");
  });

  function keyPath() {
    return "/api/settings/keys/" + $("key-provider").value;
  }
  function showKey() {
    const configured = workspace.settings.keys[$("key-provider").value];
    $("remove-key").hidden = !configured;
    $("api-key").value = "";
    notice("key-status", configured ? "Key configured." : "No key saved.");
  }
  $("key-provider").addEventListener("change", showKey);
  submit("key-form", "key-status", async () => {
    await api(keyPath(), "PUT", { key: $("api-key").value });
    $("api-key").value = "";
    await reload({ resetMatcher: true });
    notice("key-status", "Key saved.");
  });
  $("remove-key").addEventListener("click", () => run($("remove-key"), "key-status", async () => {
    if (!window.confirm("Remove the selected provider key?")) return;
    await api(keyPath(), "DELETE");
    await reload({ resetMatcher: true });
    notice("key-status", "Key removed.");
  }));

  function showBook() {
    const book = workspace.books.find(row => row.id === $("settings-book").value)?.value;
    $("book-name").value = book?.name ?? "";
    $("book-feed").value = book?.feed ?? "";
  }
  $("settings-book").addEventListener("change", showBook);
  submit("book-form", "book-status", async () => {
    const id = $("settings-book").value;
    const path = id ? "/api/books/" + encodeURIComponent(id) : "/api/books";
    await api(path, id ? "PUT" : "POST", { name: $("book-name").value, feed: $("book-feed").value });
    await reload({ resetMatcher: true });
    notice("book-status", "Bookmaker saved.");
  });

  return data => {
    workspace = data;
    const { provider, value } = data.settings;
    $("provider").value = provider;
    $("exchange").value = value.exchange;
    $("commission").value = value.commission;
    $("default-stake").value = value.stake;
    $("linked-blocks").checked = value.share_linked_blocks;
    options("settings-book", bookOptions(data.books), "New bookmaker", $("settings-book").value);
    showBook();
    showKey();
  };
}
