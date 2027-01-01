<div align="center">
  <img src="web/dockodds.png" width="88" height="88" alt="DockOdds logo">
  <h1>DockOdds</h1>
  <p><strong>Self-hosted matched-betting oddsmatcher, 10-calculator suite, and private SQLite P&amp;L tracker — built in Rust &amp; Docker with zero monthly fees.</strong></p>
  <p>Straightforward qualifying &amp; free-bet odds maths for <strong>Smarkets</strong>, <strong>Betfair Exchange</strong>, and <strong>Matchbook</strong> — using your own free-tier API key or manual entry, hosted cheaply in the cloud or run free on your own machine.</p>
  <p>
    <img src="https://img.shields.io/badge/Rust-zero%20unsafe-dea584?style=flat-square&logo=rust&logoColor=black" alt="Safe Rust">
    <img src="https://img.shields.io/badge/SQLite-private%20local%20ledger-003b57?style=flat-square&logo=sqlite&logoColor=white" alt="SQLite">
    <img src="https://img.shields.io/badge/Docker-self--hosted-2496ed?style=flat-square&logo=docker&logoColor=white" alt="Docker Self-Hosted">
    <a href="https://github.com/DockOdds/DockOdds/discussions"><img src="https://img.shields.io/badge/GitHub-Discussions-169c72?style=flat-square&logo=github" alt="GitHub Discussions"></a>
    <a href="https://github.com/DockOdds/DockOdds/labels/good%20first%20issue"><img src="https://img.shields.io/github/issues/DockOdds/DockOdds/good%20first%20issue?style=flat-square&color=7057ff&label=good%20first%20issues" alt="Good First Issues"></a>
    <a href="LICENSE"><img src="https://img.shields.io/badge/Licence-PolyForm%20Noncommercial-475569?style=flat-square" alt="PolyForm Noncommercial License 1.0.0"></a>
  </p>
  <p>
    <a href="https://dockodds.co.uk/#demo"><strong>Try Interactive Demo</strong></a> ·
    <a href="https://railway.com/deploy/kMG_79"><strong>Deploy on Railway (1-Click)</strong></a> ·
    <a href="#setting-up-your-free-odds-api-key-2-minutes"><strong>Free Odds API Setup</strong></a> ·
    <a href="#public-roadmap--contributing"><strong>Public Roadmap</strong></a> ·
    <a href="https://github.com/DockOdds/DockOdds/discussions"><strong>Discussions</strong></a> ·
    <a href="docs/agents.md"><strong>AI Agents Guide</strong></a> ·
    <a href="docs/rest-api.md"><strong>REST API</strong></a> ·
    <a href="https://github.com/sponsors/DockOdds"><strong>Sponsor</strong></a>
  </p>
  <br>
  <img src="docs/screenshots/dockodds-demo.gif" width="100%" alt="DockOdds 10-second screen recording: dark-mode OddsMatcher, live Smarkets lay calculator, free-bet mode, and P&L dashboard">
  <p><sub><em>10-second walkthrough: 0-credit cached OddsMatcher → live Smarkets lay calculator (Qualifying &amp; Free Bet SNR) → one-click lay-stake copy → private SQLite P&amp;L dashboard.</em></sub></p>
</div>

| OddsMatcher &amp; Live Lay Calculator (Dark Preview) | P&amp;L Dashboard &amp; Empirical True EV (Dark Preview) |
| :---: | :---: |
| [![DockOdds OddsMatcher and Live Lay Calculator](docs/screenshots/odds-search-dark.png)](docs/screenshots/odds-search-dark.png) | [![DockOdds P&L Dashboard and Monthly Profit Summary](docs/screenshots/summaries-dark.png)](docs/screenshots/summaries-dark.png) |

---

> **18+ only (UK) · Please gamble responsibly.**
> DockOdds is personal odds-comparison, calculation, and record-keeping software. It is not a bookmaker or licensed gambling operator, does not accept or place bets, and does not guarantee profit. Only bet what you can afford to lose.
> Free, confidential UK support is available 24/7 from [GambleAware](https://www.gambleaware.org) and [GamCare](https://www.gamcare.org.uk) (National Gambling Helpline: **0808 8020 133**). To self-exclude from all GB-licensed online gambling operators, visit [GAMSTOP](https://www.gamstop.co.uk).

---

## Getting started (choose what suits you)

### Option 1: 1-Click Cloud Deploy on Railway

Don't want to install anything or touch a terminal? Launch your own isolated DockOdds workspace in one click:

[![Deploy on Railway](https://railway.com/button.svg)](https://railway.com/deploy/kMG_79)

- **1-Click Template URL:** [https://railway.com/deploy/kMG_79](https://railway.com/deploy/kMG_79)
- **What it does:** Spins up your own private DockOdds container with a persistent `/data` volume and HTTPS URL inside your own Railway account.
- **1-minute welcome setup:** Open your new URL to choose your username, workspace password, currency (`GBP`/`EUR`/`USD`/`AUD`/`CAD`), lay exchange, and optional odds API key.
- **Private to you:** Your password, API key, and bet history stay in your own private instance.

### Option 2: Run it yourself for free (on your own computer)

If you're happy copying and pasting a few commands once, you can run DockOdds completely free on your own PC, Mac, Linux machine, or home server:

1. Install **[Docker Desktop](https://www.docker.com/products/docker-desktop/)** (free for personal use) and **[Git](https://git-scm.com/downloads)**.
2. Open Terminal (Mac/Linux) or PowerShell (Windows) and paste these 5 lines:

~~~sh
git clone https://github.com/DockOdds/DockOdds.git
cd DockOdds
docker compose build
docker compose run --rm matchedbetter secret set app-password
docker compose up -d
~~~

*(When prompted by step 4, choose any 16+ character password you'll use to unlock your workspace.)*

3. Open **`http://localhost:8080`** in your web browser and sign in with the password you just set.

---

## Setting up your free odds API key (2 minutes)

An **API key** is simply a personal free pass from an odds data website that lets your DockOdds workspace pull bookmaker and exchange prices for you. You can skip this completely and use **Manual entry** mode, or connect a free-tier key:

### Recommended: PropLine (free tier — 1,000 requests/day, email only)
Covers major UK bookmakers **plus native Smarkets, Betfair Exchange, and Matchbook lay odds &amp; liquidity depth** — and **only requires an email address** (no credit card). Quota resets daily at `00:00 UTC`.

1. Go to **[prop-line.com](https://prop-line.com/?ref=2hejaxow)** and register with your email address to get your free API key.
2. In DockOdds, open **Settings → APIs &amp; Quota → Provider keys**.
3. Select **PropLine**, paste your key, and click **Save key** *(stored privately in `/data/private/secrets.sqlite` and never shown again)*.
4. Open **Settings → Matching**, set **Odds provider** to **PropLine**, and choose your **Lay exchange** and commission %.

### Alternatives: The Odds API (500/month free) &amp; OddsPapi (250/month free)
- **The Odds API:** Go to **[the-odds-api.com](https://the-odds-api.com)**, click **Get API Key** (free plan — no card needed), confirm your email, and save it under **Settings → APIs &amp; Quota → Provider keys → The Odds API**.
- **OddsPapi:** Sign up at **[oddspapi.io](https://oddspapi.io)** and save your key under **Provider keys → OddsPapi**.
- Watch your daily/monthly usage ring in the top bar and set hard caps (`PROPLINE_DAILY_LIMIT`, `ODDS_MONTHLY_LIMIT`, `ODDSPAPI_MONTHLY_LIMIT`) in **Settings → APIs &amp; Quota**.

---

## How searches work & how to filter efficiently

DockOdds separates **searching saved odds** from **fetching fresh odds** so you never waste free API credits:

- **`Search matches` (0 credits — instant & unlimited):** Searches odds already saved in DockOdds. Use it freely when changing stakes, switching bookmakers, swapping between **Qualifying** and **Free bet**, or adjusting your odds limits.
- **`Get fresh matches` (uses API credits — always asks first):** Pulls live prices from your provider for the selected league(s). DockOdds always shows the credit estimate and remaining balance and waits for you to confirm.
- **How matches are sorted:**
  - **Qualifying bets** sort by **best net result** across both outcomes after commission and lay-stake rounding (ties favour verified liquidity, then the smallest `Diff`), showing the exact bet to place and odds right on each row.
  - **Free bets** sort by **highest guaranteed return** first, then closest odds.

### Find accas from saved odds

In **Odds Search → Accas**, choose a bookmaker, sport and 2–6 legs. Leave the league open to combine fixtures across the sport within your match window. **Find accas** uses saved odds and costs zero credits.

Both minimum back odds start at **1.0**. You can raise the minimum per leg or for the whole acca independently of the singles settings. The **combined gap** is the absolute difference between the product of the back odds and the product of the individual lay odds. For example, back odds of 1.50 and 2.00 give 3.00. Lay odds of 1.52 and 2.05 give 3.116, so a maximum gap of 0.116 includes the double. Leave either gap blank for no limit or enter zero for an exact match.

Results start with the smallest combined gap. Set a maximum gap per leg to exclude wider individual spreads. Each combination uses one bookmaker feed and one selection per fixture. The lay product is a comparison figure only. Check the individual markets for available prices and liquidity. The stake checks each leg as a single. Use **Only legs with confirmed liquidity** to exclude missing depth.

Large searches show a partial-results notice if they reach 1,024 eligible selections or five million search steps. Narrow the league or per-leg filters to search fewer combinations.

### Acca to-dos

Under **To-dos → Add a to-do**, choose **Single** or **Acca** separately for qualifying bets and free bets. The count is the number of bets to place. For one treble, choose one bet and three legs. Set the odds and gap limits for each acca type. Shared offer requirements apply to each leg.

**Open acca** restores the bookmaker, stake, leg count and filters. You can tighten the search within the saved limits. After placing a combination, choose **Log acca and complete to-do** on that result. DockOdds rechecks the saved prices and records all the legs as one open bet. Use **Bet log → Settle** to enter the actual net result, even when automatic profit logging is enabled for singles.

### Tips for cleaner matches & lower API usage

1. **Fetch one league at a time when refreshing:** Picking a specific league (e.g. *Premier League*) uses **1 credit**, whereas *All Football* uses 1 credit per enabled league. Disable leagues you don't bet on in **Settings → Sports**.
2. **Set Qualifying & Free bet Min/Max odds once:** In **Settings → Matching**, set separate minimum and maximum odds for Qualifying bets (e.g. `1.50`–`5.00`) and Free bets (e.g. `4.00`–`10.00`) so unsuitable matches are filtered out automatically.
3. **Keep your Match window tight:** Set **Match window (days ahead)** in **Settings → Matching** to `2–3` days so results focus on upcoming fixtures with stronger exchange liquidity.
4. **Reuse saved odds with "Similar odds to":** If a bookmaker isn't directly covered by your API provider, pick another bookmaker with saved odds right inside **Odds Search** to find close fixtures for 0 extra credits, then verify the live odds before placing.
5. **One pull per day is usually enough:** Pre-match football prices rarely swing dramatically overnight, so one daily refresh typically covers all your offers for the day—just do a quick live price check on the bookmaker and exchange before placing.

---

## Support DockOdds

DockOdds is independently built and maintained so personal users can run straightforward odds maths and bet tracking without a monthly software fee or locked features. Keeping the project healthy—maintaining bookmaker and exchange integrations, staying on top of security updates, testing odds APIs, and funding development time and hosting work—carries real ongoing costs.

If DockOdds is useful to you, please consider supporting the project through **[GitHub Sponsors](https://github.com/sponsors/DockOdds)**. **Even a small monthly contribution** goes a long way towards covering ongoing development costs and ensuring DockOdds remains reliable, up to date, and free for personal use.

[![Sponsor DockOdds on GitHub](https://img.shields.io/badge/Sponsor_DockOdds-GitHub_Sponsors-b45309?style=for-the-badge&logo=githubsponsors&logoColor=white)](https://github.com/sponsors/DockOdds)

---

## What DockOdds helps you do

DockOdds keeps matched betting simple and transparent—just straightforward qualifying and free-bet maths, an **Odds Search**, a **10-calculator suite**, a **To-do list**, and a **personal SQLite P&amp;L log**:

| Offer To-dos | Monthly Summaries &amp; P&amp;L | Categorised Settings |
| :---: | :---: | :---: |
| ![To-dos](docs/screenshots/todos.png) | ![Summaries](docs/screenshots/summaries.png) | ![Settings](docs/screenshots/settings.png) |

- **Find close matches without wasting API credits:** Pick your bookmaker, sport, and league (or **Next 7 days by default**) in **Odds Search**. Qualifying bets are sorted by **lowest qualifying loss first**, showing the exact bet to place, back/lay prices, and spread on every row.
- **Built-in Accumulator (Acca) Finder (0 extra credits):** Combines your saved matches into tight multi-leg accumulators with no duplicate fixtures, filtered by leg count, min/max leg odds, and combined odds gap—and works directly with qualifying and free-bet **Accumulator** to-dos.
- **One daily pull is usually enough:** Pre-match football odds rarely move drastically overnight, so saving odds once a day usually keeps you comfortably inside free API tiers. Every refresh shows the estimated credit cost and asks you to confirm before spending anything.
- **Built-in live lay calculator:** Click **Use match** (or type odds manually) to see your exact lay stake, lay liability, and outcome on both sides, with a one-click **Copy** button and direct links to open your bookmaker and Smarkets match.
- **Track offers, bets & profit in one place:** Add single or multi-bet offers in **To-dos** (e.g. 1 qualifying bet + 4 × £5 free bets), log bets in one click (with optional auto-log profit), settle results after full time, track withdrawals, and check monthly profit/loss in **Summaries**.
- **Weekly bet clubs (automatic Monday 01:00 UK queueing):** Set up recurring weekly bet clubs (such as *Bet £25 get £5 free* or *5 × £5 qualifying + 1 × £5 free bet*) in the **Bet clubs** tab using the exact same bet form as **To-dos**. Every **Monday at 01:00 UK time**, DockOdds automatically adds each active club's weekly bets to your **To-dos** list with Sunday's deadline and tracks your Mon–Sun progress as you log each bet.
- **Configurable odds rules & look:** Set your own minimum/maximum odds for qualifying bets and free bets, choose your match window (1–14 days), pick your active sports (Football & Horse Racing by default), and even customise the colour theme in **Settings**.
- **Full app free for personal use:** No locked features and no paywalls. If DockOdds saves you time or money, please consider a small monthly contribution via [GitHub Sponsors](https://github.com/sponsors/DockOdds) to help cover ongoing development costs.

---

## Everyday workflow (5 quick steps)

1. **Add your bookies:** Open **Bookies** and add the bookmaker accounts you actually use (organising them into **Good**, **Prospective**, or **Gubbed** as you go).
2. **Choose your exchange & settings:** In **Settings**, pick your lay exchange (Smarkets, Betfair Exchange, or Matchbook), commission %, optional min/max odds for qualifying and free bets, and your odds provider (or **Manual entry**).
3. **Add your offers to To-dos (or Weekly bet clubs):** Add a one-off qualifying bet, free bet, or multi-bet bundle in **To-dos**, or configure recurring weekly clubs in **Bet clubs** so DockOdds adds them to **To-dos** automatically every Monday at 01:00 UK and tracks your weekly progress. Then click **Open** to jump straight into **Odds Search**.
4. **Match, check live odds & log:** Click **Get fresh matches** once a day (or **Search matches** to reuse saved odds for 0 credits), click **Use match**, verify live prices on the bookie and exchange, copy the lay stake, place both bets, and hit **Log bet**.
5. **Settle & review:** After full time, settle open bets in **Bet log** (two clicks with **Back won / Lay won**), mark withdrawals once received, and view monthly P&amp;L in **Summaries**.

---

## Public roadmap &amp; contributing

DockOdds is developed in the open. Vote on features, propose bookmakers or exchange adapters, or claim a starter task:

- **Public Roadmap &amp; Status:** [Roadmap Issue #73](https://github.com/DockOdds/DockOdds/issues/73) · [GitHub Discussions](https://github.com/DockOdds/DockOdds/discussions)
- **Starter Issues for Contributors:** Browse open [`good first issue`](https://github.com/DockOdds/DockOdds/labels/good%20first%20issue) and [`help wanted`](https://github.com/DockOdds/DockOdds/labels/help%20wanted) tickets

### Shipped
- [x] **1-Click cloud deployment (Railway):** Launch your own private DockOdds workspace in one click on [Railway](https://railway.com/deploy/kMG_79) with persistent storage and guided setup.
- [x] **10-calculator suite &amp; True EV engine:** Standard (Underlay/Overlay), Money Back, Acca Catcher, Early Payout (2UP), Each Way / Extra Place, Dutching, Partial Lay, Rule 4, Odds Boost, and Bonus Rollover calculators plus personal True EV validation.
- [x] **AI-Agent REST API (`/api/v1/*`) &amp; External Agents Guide:** Bearer-authenticated endpoints for to-dos, free bets, multi-bet offers, atomic bet logging, daily offers, balances, deposits, EV pruning, and calculators — see [docs/agents.md](docs/agents.md) and [docs/rest-api.md](docs/rest-api.md).

### Up Next (Help Wanted!)
- [ ] **UI &amp; Dark Mode polish:** Native dark-mode theme preset &amp; dark surface tokens ([#68](https://github.com/DockOdds/DockOdds/issues/68)) and keyboard shortcuts for Odds Search / Copy Lay Stake ([#72](https://github.com/DockOdds/DockOdds/issues/72)) — `good first issue`.
- [ ] **Extra exchange adapters &amp; deep links:** Direct event/market deep-links for Betfair Exchange &amp; Matchbook ([#69](https://github.com/DockOdds/DockOdds/issues/69)) and extra exchange adapters for Betdaq &amp; Betfair AU ([#70](https://github.com/DockOdds/DockOdds/issues/70)).
- [ ] **Additional currency formats &amp; locales:** Support for NZD, CHF, SEK, NOK, ZAR and locale-aware number formatting ([#71](https://github.com/DockOdds/DockOdds/issues/71)) — `good first issue`.
- [ ] **Improved bookmaker deep links:** Make direct bookmaker event and market links work reliably across supported sites so verified selections open cleanly with minimal friction.
- [ ] **Optional email offer filter:** Expand automated email offer parsing to add incoming promotional offers straight to your **To-dos** list *(advisable only when using a dedicated email account for matched betting)*.

> Want to contribute? Check [`CODING_STANDARDS.md`](CODING_STANDARDS.md) (`#![forbid(unsafe_code)]`, zero `.unwrap()` in production paths, integer-pence ledger maths) and comment on any [`good first issue`](https://github.com/DockOdds/DockOdds/labels/good%20first%20issue), join [GitHub Discussions](https://github.com/DockOdds/DockOdds/discussions), or support ongoing maintenance via [GitHub Sponsors](https://github.com/sponsors/DockOdds).

---

## Advanced & developer notes

- **Password-free local desktop access:** Add `-f compose.yaml -f docker/compose.local.yaml` to your `docker compose up -d` command to also expose a loopback-only password-free port at `http://127.0.0.1:18081`.
- **External AI Agents Guide:** Want an AI assistant (Claude, ChatGPT, Codex, OpenClaw, n8n, or a custom bot) to spin up a Railway instance, configure the email-only PropLine API, and automate bet logging and to-do list tracking? Start with **[EXTERNAL_AGENTS.md](EXTERNAL_AGENTS.md)** and the full playbook in **[docs/agents.md](docs/agents.md)** (`https://dockodds.co.uk/agents.md`).
- **Environment & secret CLI:** Copy [.env.example](.env.example) to `.env` for optional overrides (`PROPLINE_DAILY_LIMIT`, `ODDS_MONTHLY_LIMIT`, `ODDSPAPI_MONTHLY_LIMIT`, `BET_RETENTION_DAYS`). Keys can also be set via CLI (`docker compose run --rm matchedbetter secret set propline-api-key`) and live privately in `/data/private/secrets.sqlite` (`0600`).
- **Export & import data (JSON & CSV):** Back up or restore your full workspace as JSON (`dockodds.export.v1`, excluding passwords and API keys) or export/import your bet log as CSV under **Settings → Bet Log & Data**. See [docs/data-import-export.md](docs/data-import-export.md) for conversion tables and a Python script for OddsMonkey, Outplayed, Profit Squad, and spreadsheet exports.
- **Optional Agent & External REST API (`/api/v1/*`):** Disabled by default in **Settings → APIs & Quota**. Enable with a SHA-256-hashed Bearer token for to-dos, free bets, offers, True EV validation, atomic bet logging, daily offers, balances, deposits, and all 10 calculators. See [docs/rest-api.md](docs/rest-api.md).

### Code map

- [src/odds](src/odds) — cached snapshots, closest-odds ranking, and confirmed provider refreshes.
- [src/settings.rs](src/settings.rs) — exchange, sports catalog, qualifying/free-bet odds bounds, theme CSS, and provider settings.
- [src/external_api.rs](src/external_api.rs) — optional Bearer-authenticated Free-Bet REST API ([docs/rest-api.md](docs/rest-api.md)).
- [src/tasks](src/tasks), [src/clubs.rs](src/clubs.rs) & [src/ledger.rs](src/ledger.rs) — offer to-dos, weekly bet clubs & Monday 01:00 UK scheduler, atomic bet logging, settlements, and auto-logged profit.
- [src/maintenance.rs](src/maintenance.rs) & [src/transfer.rs](src/transfer.rs) — configurable bet-history retention, rollup, and portable JSON/CSV workspace export & import ([docs/data-import-export.md](docs/data-import-export.md)).
- [web](web) — browser UI modules.
- [docs](docs) — [dockodds.co.uk](https://dockodds.co.uk) website and REST API documentation.
- [docker](docker) — hardened distroless Dockerfile, healthcheck, and local Compose override.

### Verify locally

~~~sh
cargo test --locked
node --check web/app.js
docker build -f docker/Dockerfile -t dockodds-test .
bash tests/container-smoke.sh dockodds-test
~~~

---

## Sponsorship &amp; Licence

DockOdds is licensed under the **PolyForm Noncommercial License 1.0.0** ([LICENSE](LICENSE)) with **no feature locking or repository paywalling**.

- **Personal non-commercial use:** Free for personal use under [LICENSE](LICENSE).
- **Support development via GitHub Sponsors:** DockOdds is funded entirely by its community. Even a small monthly sponsorship on [GitHub Sponsors](https://github.com/sponsors/DockOdds) directly helps cover development time, API testing, security maintenance, and hosting costs—keeping the software sustainable without introducing paywalls.
- **Business or commercial use:** Requires a separate commercial licence from DockOdds.
