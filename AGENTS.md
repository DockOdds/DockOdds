# Instructions for agents

- Keep private files in ignored local-settings, deployment environment files or the app volume. Put provider keys in the private SQLite store. Keep credentials, databases, certificates, hostnames and local paths out of Git, logs and images.
- Read saved odds when opening a to-do, comparing matches or calculating. Only an explicit paid refresh can contact an odds provider. Keep the cost estimate, confirmation and quota accounting.
- Match the to-do's bookmaker, bet type and offer requirements. Check quote age and lay liquidity before filling prices. Log the bet and complete the to-do in one transaction.
- Follow [CODING_STANDARDS.md](CODING_STANDARDS.md) (MISRA-inspired C-like Rust: `#![forbid(unsafe_code)]`, zero panics/unwraps in production paths, bounded inputs, module banners, and functional comments).
- Run cargo check --release --locked, cargo clippy --locked -- -D warnings, cargo test --locked and node --check web/app.js. For Docker changes, build the image and run bash tests/container-smoke.sh <image> with synthetic data and no paid requests.
- Use the existing Compose project, environment file and data volume when recreating the deployed app. Keep the published port on loopback for the gateway.
- Use a conventional commit for each small, working change.
