/**
 * Host-page controller for the embedded DockOdds Container UI demo iframe.
 * Syncs quick-jump tabs, the simulated localhost URL pill, and Reset Demo.
 */
(() => {
  "use strict";

  function initDemoHost() {
    const frame = document.getElementById("demo-frame");
    const urlPill = document.getElementById("demo-url-pill");
    const openFull = document.getElementById("demo-open-full");
    const resetBtn = document.getElementById("demo-host-reset");
    const navBar = document.getElementById("demo-quick-nav");
    if (!frame || !navBar) return;

    function syncActive(rawHash) {
      const hash = typeof rawHash === "string" && rawHash.startsWith("#") ? rawHash : "#matches";
      if (urlPill) urlPill.textContent = "http://localhost:8080/" + hash;
      if (openFull) openFull.href = "./demo/" + hash;
      for (const btn of navBar.querySelectorAll("button[data-frame-hash]")) {
        const active = btn.dataset.frameHash === hash;
        btn.classList.toggle("is-active", active);
        btn.setAttribute("aria-pressed", String(active));
      }
    }

    navBar.addEventListener("click", event => {
      const btn = event.target.closest("button[data-frame-hash]");
      if (!btn) return;
      const hash = btn.dataset.frameHash;
      syncActive(hash);
      try {
        frame.contentWindow.postMessage({ type: "dockodds-demo-nav", hash }, window.location.origin);
      } catch {
        frame.src = "./demo/" + hash;
      }
    });

    resetBtn?.addEventListener("click", () => {
      try {
        frame.contentWindow.postMessage({ type: "dockodds-demo-reset" }, window.location.origin);
      } catch {
        frame.src = "./demo/#matches";
      }
    });

    window.addEventListener("message", event => {
      if (event.origin !== window.location.origin) return;
      if (event.data?.type === "dockodds-demo-hash") {
        syncActive(event.data.hash);
      }
    });

    syncActive("#matches");
  }

  if (document.readyState === "loading") {
    document.addEventListener("DOMContentLoaded", initDemoHost);
  } else {
    initDemoHost();
  }
})();
