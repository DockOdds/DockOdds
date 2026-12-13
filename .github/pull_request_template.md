## Linked Ticket

<!-- Required for PRs into main. Examples: Fixes #12, Closes #12, Refs #12 -->
Fixes #

## Release Bump

<!-- Default auto-release bumps patch (0.1.x). Add the `breaking` PR label (or `BREAKING CHANGE:` / `feat!:`) to bump minor (0.x.0). -->

## Summary

-

## Verification

- [ ] `cargo clippy --locked -- -D warnings`
- [ ] `cargo check --release --locked`
- [ ] `cargo test --locked`
- [ ] `node --check web/*.js`
- [ ] `bash tests/container-smoke.sh <image>` (if Docker/app changed)

## Security & Compliance

- [ ] No secrets, API keys, passwords, databases, or local paths included
- [ ] Follows [CODING_STANDARDS.md](CODING_STANDARDS.md) (no `unsafe`, no production `.unwrap()`/`.expect()`)
- [ ] No unpaid/unconfirmed external odds API calls introduced
