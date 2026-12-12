<div align="center">
  <img src="web/dockodds.png" width="96" height="96" alt="DockOdds logo">
  <h1>DockOdds</h1>
  <p><strong>Low-cost, self-hosted matched betting in Rust &amp; Docker.</strong></p>
  <p>Close-enough football matching and reliable bet logging — private on your own machine, without the £35/month subscription.</p>
  <p>
    <a href="https://dockodds.co.uk"><strong>Website</strong></a> ·
    <a href="https://dockodds.co.uk/#guides"><strong>Setup Guides</strong></a> ·
    <a href="https://github.com/sponsors/DockOdds"><strong>Sponsor on GitHub</strong></a> ·
    <a href="LICENSE"><strong>Licence</strong></a>
  </p>
</div>

---

## What DockOdds does

DockOdds focuses on the two essentials of everyday matched betting on football—**close-enough odds matching** and **clean bet logging**—running locally inside one hardened Docker container backed by SQLite:

- **Basic matching &amp; logging are free for personal use:** compare saved football odds, calculate qualifying and free-bet lay stakes, manage offer to-dos, log bets atomically, track settlements &amp; withdrawals, and export calculations to CSV.
- **Bring your own API key (BYOK):** provider API keys are limited, so DockOdds never polls blindly. When focusing on **football alone**, pre-match odds usually stay close enough to get by with **one saved fetch per day**—well within free-tier provider limits (or run with **no API key at all** in Manual entry mode).
- **Cost &amp; quota guardrails:** every paid refresh estimates credit cost, checks your remaining balance, enforces monthly limits (`ODDS_MONTHLY_LIMIT`, `ODDSPAPI_MONTHLY_LIMIT`), and waits for confirmation.
- **Compact local storage:** calculations and bets live in `/data/matchedbetter.sqlite`, with a configurable cleanup timer that condenses old calculations into daily summaries and rolls up old settled bets.
- **More features via GitHub Sponsors:** basic matching and logging stay free for personal use; [GitHub Sponsorship](https://github.com/sponsors/DockOdds) funds development and extra features.

## Start with Docker

~~~sh
git clone https://github.com/DockOdds/DockOdds.git
cd DockOdds
docker compose build
docker compose run --rm matchedbetter secret set app-password
docker compose up -d
~~~

Open `http://localhost:8080`. For an existing installation, use the same Compose project and environment file. The service name, data volume and SQLite filenames match the previous deployment. The port binds to loopback; use an HTTPS gateway for access from another device.

Set optional deployment values in your private environment file using [.env.example](.env.example) as a reference. Set provider keys in **Settings → Provider keys** or with the hidden secret prompt (keys live under `/data/private` on the app volume, never in Git or the image):

~~~sh
docker compose run --rm matchedbetter secret set odds-api-key
docker compose run --rm matchedbetter secret set oddspapi-api-key
~~~

## Use the workspace

To enable password-free access from the Docker host, add `-f compose.yaml -f docker/compose.local.yaml` to your existing Compose command and open `http://127.0.0.1:18081` on that host. The regular port still accepts a workspace password or the configured gateway token.

1. **Settings &amp; Bookies:** Pick your odds provider and lay exchange in **Settings** (or switch exchanges directly in **Bookies** and **Matches**). The 10 biggest UK bookmakers start in **Bookies → Prospective** with an empty **Good** list—click **Move to Good** on the accounts you use, and link sister firms to track gubbed restrictions.
2. **Close-enough matching:** Open a **To-do** or choose a bookmaker and league in **Matches**. Comparing and selecting saved matches reads local SQLite for 0 credits. **Use match** fills the calculator when both quotes are current and lay liquidity is available.
3. **One daily fetch &amp; spend caps:** **Get fresh matches** shows the scope, estimated cost and last known balance before asking for confirmation. The app caps spending with `ODDS_MONTHLY_LIMIT` and `ODDSPAPI_MONTHLY_LIMIT`.
4. **Atomic bet logging:** Verify live odds on the bookmaker and exchange, copy the lay stake, place both bets, then click **Log bet** to record the bet and complete the linked to-do in one transaction.
5. **Settle, withdraw &amp; summarise:** In **Bet log**, settle finished bets (or use **Back won / Lay won** quick-fill), mark withdrawals once collected, export calculations from **Summaries → Export CSV**, and adjust the cleanup timer in **Settings**.

The rebuild focuses on football singles. Existing records for accumulator and racing workflows, offers, imported tasks and historical reports stay in SQLite. The Bet log shows all open bets and pending withdrawals, plus up to 100 recent settlements and completed withdrawals, and total settled P&amp;L includes older entries already rolled up in SQLite.

## Code map

- [src/odds](src/odds) reads snapshots, ranks eligible selections and handles confirmed refreshes.
- [src/settings.rs](src/settings.rs) stores the exchange, stake and odds provider.
- [src/tasks](src/tasks) holds to-do details and offer requirements. [src/ledger.rs](src/ledger.rs) records completed bets.
- [src/calculations.rs](src/calculations.rs) &amp; [src/maintenance.rs](src/maintenance.rs) store calculations, export CSV, and run the configurable cleanup &amp; summarise timer.
- [web](web) connects the forms to the Rust API.
- [docs](docs) hosts the [dockodds.co.uk](https://dockodds.co.uk) landing page and user guides on GitHub Pages.
- [docker](docker) contains the image and runtime health check.

## Verify

Run the Rust tests, JS syntax check, and synthetic Docker smoke test (no paid requests):

~~~sh
cargo test --locked
node --check web/app.js
docker build -f docker/Dockerfile -t dockodds-test .
bash tests/container-smoke.sh dockodds-test
~~~

## Sponsorship &amp; Licence

DockOdds is licensed under the **PolyForm Noncommercial License 1.0.0** ([LICENSE](LICENSE)).

- **Personal basics:** basic close-enough football matching (using your own provider API key or manual entry) and bet logging are free for personal non-commercial use under [LICENSE](LICENSE).
- **More features (GitHub Sponsors):** support DockOdds and unlock/fund additional features via [GitHub Sponsors](https://github.com/sponsors/DockOdds).
- **Business or commercial use:** not covered by this license and requires a separate commercial license from DockOdds.
