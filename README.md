<div align="center">
  <img src="web/dockodds.png" width="96" height="96" alt="DockOdds logo">
  <h1>DockOdds</h1>
  <p><strong>Straightforward odds maths and personal bet logging, locally hostable in Rust &amp; Docker.</strong></p>
  <p>Nothing fancy and nothing outwith a mathematical application to odds gained through an API (or entered manually) — running locally on your own machine, without a £35/month subscription.</p>
  <p>
    <a href="https://dockodds.co.uk"><strong>Website</strong></a> ·
    <a href="https://dockodds.co.uk/#guides"><strong>Setup Guides</strong></a> ·
    <a href="https://github.com/sponsors/DockOdds"><strong>Sponsor on GitHub</strong></a> ·
    <a href="LICENSE"><strong>Licence</strong></a>
  </p>
</div>

---

> **18+ only (UK) · Please gamble responsibly.**
> DockOdds is self-hosted odds-comparison, calculation, and personal record-keeping software. It is not a bookmaker or licensed gambling operator, does not accept or place bets, and does not guarantee profit. Only bet what you can afford to lose.
> Free, confidential UK support is available 24/7 from [GambleAware](https://www.gambleaware.org) and [GamCare](https://www.gamcare.org.uk) (National Gambling Helpline: **0808 8020 133**). To self-exclude from all GB-licensed online gambling operators, visit [GAMSTOP](https://www.gamstop.co.uk).

## What DockOdds does

DockOdds does nothing fancy—just straightforward lay-bet maths applied to odds pulled from an API (or entered manually), paired with a **Mini-Oddsmatcher**, offer to-dos, and a **local bet log** inside one hardened Docker container backed by SQLite:

- **Full app free for personal use (no repo paywalling):** every feature in the repository—odds matching, the live lay calculator with clickable bookie/exchange links, offer to-dos, atomic bet logging, settlements, withdrawals, and monthly P&amp;L summaries—is free for personal non-commercial use.
- **Bring your own API key (BYOK):** provider API keys are limited, so DockOdds never polls blindly. When focusing on **football alone**, pre-match odds usually stay close enough to get by with **one saved fetch per day**—well within free-tier provider limits (or run with **no API key at all** in Manual entry mode).
- **Cost &amp; quota guardrails:** every paid refresh estimates credit cost, checks your remaining balance, enforces monthly limits (`ODDS_MONTHLY_LIMIT`, `ODDSPAPI_MONTHLY_LIMIT`), and waits for confirmation.
- **Compact local storage:** bets, settings, and cached odds live in `/data/matchedbetter.sqlite`, with a configurable bet-history retention period (`Keep bet history for N days`) and optional auto-log profit strategy (`lesser`, `greater`, or `50-50`).
- **Optional External Free-Bet REST API:** disabled by default in **Settings → APIs & Quota**; enable with a SHA-256-hashed Bearer token to submit free bets from external scripts, webhooks, or automations (`POST /api/v1/free-bets`). See [docs/rest-api.md](docs/rest-api.md) for full documentation.
- **Voluntary GitHub Sponsors:** no locked features or paywalled repos—if DockOdds saves you money, optional [GitHub Sponsorship](https://github.com/sponsors/DockOdds) helps fund ongoing development and maintenance.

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

1. **Settings &amp; Bookies:** Pick your odds provider and lay exchange in **Settings** (or switch exchanges directly in **Bookies** and **Matches**), and configure your active **Sports** list (defaults to Football and Horse Racing). The 10 biggest UK bookmakers start in **Bookies → Prospective** with an empty **Good** list—click **Move to Good** on the accounts you use, and link sister firms to track gubbed restrictions.
2. **Close-enough matching:** Open a **To-do** or choose a sport, bookmaker, and league (or **Next 3 days**) in **Matches**. Comparing and selecting saved matches reads local SQLite for 0 credits. If a bookmaker or exchange has no direct feed on the selected provider, map it to a similar bookmaker or matched exchange inline. Selecting a match fills the live calculator with direct bookie and exchange links.
3. **One daily fetch &amp; spend caps:** **Get fresh matches** shows the scope, estimated cost and last known balance before asking for confirmation. The app caps spending with `ODDS_MONTHLY_LIMIT` and `ODDSPAPI_MONTHLY_LIMIT`.
4. **Live calculator &amp; atomic bet logging:** Verify live odds on the bookmaker and exchange, copy the lay stake, place both bets, then click **Log bet** to record the bet (with optional auto-log profit strategy) and complete any linked to-do in one transaction.
5. **Settle, withdraw &amp; retain history:** In **Bet log**, settle finished bets (or use **Back won / Lay won** quick-fill), mark withdrawals once collected, review monthly P&amp;L in **Summaries**, and choose how many days of bet history to retain in **Settings**.

The rebuild focuses on football singles. Existing records for accumulator and racing workflows, offers, imported tasks and historical reports stay in SQLite. The Bet log shows all open bets and pending withdrawals, plus up to 100 recent settlements and completed withdrawals, and total settled P&amp;L includes older entries already rolled up in SQLite.

## Code map

- [src/odds](src/odds) reads snapshots, ranks eligible selections and handles confirmed refreshes.
- [src/settings.rs](src/settings.rs) stores the exchange, sports catalog, odds limits, and odds provider settings.
- [src/external_api.rs](src/external_api.rs) implements the optional Bearer-authenticated Free-Bet REST API documented in [docs/rest-api.md](docs/rest-api.md).
- [src/tasks](src/tasks) holds to-do details and offer requirements. [src/ledger.rs](src/ledger.rs) records completed bets and auto-logged profit.
- [src/maintenance.rs](src/maintenance.rs) manages bet-history retention and rolls up older settled bets.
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

DockOdds is licensed under the **PolyForm Noncommercial License 1.0.0** ([LICENSE](LICENSE)) with **no feature locking or repository paywalling**.

- **Personal non-commercial use:** the full DockOdds repository and all features are free for personal non-commercial use under [LICENSE](LICENSE) (using your own provider API key or manual entry).
- **Optional GitHub Sponsors:** sponsorship via [GitHub Sponsors](https://github.com/sponsors/DockOdds) is completely voluntary—nothing is locked behind a sponsor paywall, and every contribution helps fund ongoing development and maintenance.
- **Business or commercial use:** not covered by this license and requires a separate commercial license from DockOdds.
