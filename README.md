# DockOdds

A Rust workspace for comparing saved football odds, calculating a back and lay bet, and keeping track of to-dos and logged bets.

## Start with Docker

~~~sh
docker compose build
docker compose run --rm matchedbetter secret set app-password
docker compose up -d
~~~

Open http://localhost:8080. For an existing installation, use the same Compose project and environment file. The service name, data volume and SQLite filenames match the previous deployment. The port binds to loopback. Use the existing HTTPS gateway for access from another device.

Set optional deployment values in your private environment file using [.env.example](.env.example) as a reference. Set provider keys in the app or with the hidden secret prompt. Keys live under /data/private on the app volume.

~~~sh
docker compose run --rm matchedbetter secret set odds-api-key
docker compose run --rm matchedbetter secret set oddspapi-api-key
~~~

## Use the workspace

To enable password-free access from the Docker host, add `-f compose.yaml -f docker/compose.local.yaml` to your existing Compose command. Open http://127.0.0.1:18081 on that host. The regular port still accepts a workspace password or the configured gateway token.

1. In **Settings**, pick the odds provider and exchange. In **Bookies**, add or edit bookmakers, filter by current saved back odds, and preview matches for one bookmaker at a time. The Odds API uses the bookmaker's feed key. OddsPapi covers the Premier League with supported bookmakers. Manual entry works without a key.
2. Open a **To-do** or choose a bookmaker and league in **Matches**. Comparing and selecting saved matches reads SQLite. **Use match** fills prices when both quotes are current and the exchange reports enough liquidity. For other selectable fixtures, check the prices and size yourself and enter the prices manually.
3. **Refresh odds** shows the scope, estimated cost and last known balance before asking for confirmation. The app limits spending with ODDS_MONTHLY_LIMIT and ODDSPAPI_MONTHLY_LIMIT.
4. After both bets are placed, **Log bet** writes the bet and completes the linked to-do in one transaction.
5. In **Bet log**, settle the bet with the actual combined profit or loss. Enter any amounts to withdraw from the bookmaker or exchange. Settlement removes the bet from the open list. Mark each withdrawal after collecting it.

The rebuild focuses on football singles. Existing records for accumulator and racing workflows, offers, imported tasks and historical reports stay in SQLite. The Bet log shows all open bets and pending withdrawals, plus up to 100 recent settlements and completed withdrawals. Total settled profit and loss includes older entries already rolled up in SQLite. Refreshes are initiated from the matcher.

The bookmaker list comes from the workspace's SQLite database. Coverage and match previews read saved odds from the provider selected in Settings. A confirmed refresh fetches odds for the selected bookmaker, exchange and league. Bookie links group saved records while preserving each bookmaker's prices and to-do requirements.

## Code map

- [src/odds](src/odds) reads snapshots, ranks eligible selections and handles confirmed refreshes.
- [src/settings.rs](src/settings.rs) stores the exchange, stake and odds provider.
- [src/tasks](src/tasks) holds to-do details and offer requirements. [src/ledger.rs](src/ledger.rs) records completed bets.
- [web](web) connects the forms to the Rust API.
- [docker](docker) contains the image and runtime health check.

## Verify

Run the Docker smoke test on a Linux Docker host with curl and jq installed. It seeds synthetic data and runs on an internal network.

~~~sh
cargo test --locked
node --check web/app.js
docker build -f docker/Dockerfile -t dockodds-test .
bash tests/container-smoke.sh dockodds-test
~~~

## License & Sponsorship

DockOdds is licensed under the **PolyForm Noncommercial License 1.0.0** ([LICENSE](LICENSE)).

- **Personal basics:** basic close-enough football matching (using your own provider API key or manual entry) and bet logging are free for personal non-commercial use under [LICENSE](LICENSE).
- **More features (GitHub Sponsors):** support DockOdds and fund additional features via [GitHub Sponsors](https://github.com/sponsors/DockOdds).
- **Business or commercial use:** not covered by this license and requires a separate commercial license from DockOdds.
