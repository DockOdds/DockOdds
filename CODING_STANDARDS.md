# DockOdds Rust Coding Standards (MISRA-Inspired, C-Like Style)

This document defines the Rust coding standards for **DockOdds**. The rules adapt the discipline of **MISRA C:2012 / C:2023** and classic C module hygiene to safe Rust: predictable control flow, zero panics in production paths, bounded operations, explicit error handling, and structured functional header comments on every module and function.

---

## Rule Categories

- **Mandatory:** Must never be violated; enforced by the compiler where possible. No deviations permitted.
- **Required:** Must be followed across all production code. Deviations are allowed only with a documented inline `// MISRA-DEVIATION(DOCK-XX): <reason>` justification and the narrowest possible `#[allow(...)]`.
- **Advisory:** Recommended practice for readability and maintainability; follow consistently unless a clearer alternative exists.

---

## 1. Safety & Determinism

### DOCK-01 (Mandatory) — No `unsafe` Code
- Production and test code in this crate must not contain `unsafe` blocks, `unsafe fn`, or `unsafe impl`.
- Enforced at crate level via `#![forbid(unsafe_code)]` in `src/main.rs` and `[lints.rust] unsafe_code = "forbid"` in `Cargo.toml`.

### DOCK-02 (Required) — No Panics in Production Paths
- Never call `.unwrap()`, `.expect()`, `panic!()`, `todo!()`, `unimplemented!()`, or `std::process::exit()` outside `#[cfg(test)]`.
- Handle every fallible path explicitly using `?`, `match`, `if let`, `unwrap_or_else`, or static constructors (e.g. `HeaderValue::from_static`).
- Recover mutex locks cleanly without panicking (e.g. `mutex.lock().unwrap_or_else(PoisonError::into_inner)`).
- Enforced in production builds via `#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic, clippy::todo, clippy::unimplemented, clippy::dbg_macro, clippy::await_holding_lock))]`.

### DOCK-03 (Required) — Explicit Control Flow & Braces (MISRA Rule 15.6)
- Every branch (`if`, `else`, `match` arm with statements) and loop (`for`, `while`, `loop`) uses explicit `{ ... }` blocks.
- Prefer early guard clauses (`if !valid { return Err(...); }`) at the top of functions rather than deeply nested `if`/`else` pyramids.
- Use explicit `return` for early exits and clear result variables when a function computes multiple branches before returning.

### DOCK-04 (Required) — Checked & Bounded Numeric Conversions (MISRA Rule 10.x)
- Avoid unchecked narrowing `as` casts (`as u8`, `as u32`, `as i64`, `as usize`) directly in business logic.
- Use `From`, `TryFrom`, `saturating_*`, `checked_*`, or encapsulate any bounded float-to-integer rounding in a single well-tested helper with explicit finite/range checks and a `// MISRA-DEVIATION(DOCK-04): ...` comment explaining the proven bounds.

### DOCK-05 (Required) — Zero Dead Code & Zero Warnings (MISRA Rules 2.1–2.7)
- Production builds (`cargo check --release --locked`) and lint runs (`cargo clippy --locked`) must produce **zero warnings**.
- Helpers used exclusively by unit tests must be gated with `#[cfg(test)]`.
- Do not leave commented-out code blocks or unused imports, variables, or struct fields (unless kept for wire/storage deserialization compatibility with a brief comment).

### DOCK-06 (Required) — Bounded Loops, Collections & Inputs (MISRA Rule 14.x)
- Every external input (HTTP bodies, strings, stakes, counts, hex colours, URLs, retention windows) must be checked against explicit compile-time minimum/maximum constants before storage or use.
- Every outbound HTTP request must have an explicit timeout and no automatic redirects unless explicitly required.
- Bound collection growth (e.g. pending confirmation maps, returned bet lists, batch sizes).

### DOCK-07 (Required) — Exhaustive Matching on Domain Enums (MISRA Rule 16.4)
- Prefer exhaustive `match` statements over `_ => ...` catch-alls on domain enums (`Source`, `Exchange`, `Mode`, `Status`, `ProfitStrategy`) so adding a new variant forces compile-time review of every call site.

### DOCK-08 (Required) — Deterministic Transactions & Lock Discipline
- Keep SQLite write transactions atomic (`TransactionBehavior::Immediate`) and short-lived.
- Never hold a `std::sync::MutexGuard` across an `.await` point (enforced by `clippy::await_holding_lock`).

---

## 2. C-Like Structure & Readability

### DOCK-09 (Required) — Standard Module Layout (`.h` + `.c` Ordering)
Every `.rs` source file follows a consistent top-to-bottom section order:
1. **Module file header comment** (`//!` banner)
2. **Imports** (grouped: `std`, external crates, `crate::` / `super::`)
3. **Constants & static lookup tables** (`UPPER_SNAKE_CASE`)
4. **Data types** (public structs/enums, then private structs/enums)
5. **Public functions & route handlers**
6. **Private helper functions**
7. **Unit tests (`#[cfg(test)] mod tests`)**

### DOCK-10 (Advisory) — Imperative Clarity Over Dense Functional Chains
- Prefer clear `for` loops, named intermediate variables, and explicit types over deeply nested iterator pipelines (`.iter().filter().flat_map().fold()`) whenever an imperative loop reads more clearly.
- Annotate local variable types explicitly whenever the concrete width or container type is not immediately obvious from the right-hand expression.

### DOCK-11 (Advisory) — Focused Single-Responsibility Functions
- Keep functions short, focused, and single-purpose (target ≤ 60 lines for production functions).
- Decompose complex validation, parsing, ranking, or SQL queries into small, named helper functions.

### DOCK-12 (Required) — Consistent Formatting
- Format all Rust source files with `rustfmt` using the repository [rustfmt.toml](rustfmt.toml) configuration (Unix LF line endings, 100-column max width).

---

## 3. Functional Documentation Comments

### DOCK-13 (Required) — Module File Header Banner
Every `.rs` file must begin with a standardized `//!` module header banner:

```rust
//! ============================================================================
//! Module:      <crate::module::path>
//! Purpose:     <concise one-line summary>
//! Details:     <responsibilities, persistence/ownership, and key invariants>
//! ============================================================================
```

### DOCK-14 (Required) — Functional Header Comments on Functions
Every public function, HTTP handler, and non-trivial private helper must carry a functional comment block (`///` for public items, `///` or `//` for private helpers) stating:
- **Purpose:** One concise sentence describing what the function does.
- **Parameters:** Key inputs and preconditions (when non-trivial).
- **Returns:** Return value and error conditions (for fallible functions).

Example:

```rust
/// Validates and persists workspace theme colours in SQLite.
///
/// Parameters:
/// - `app`: Shared application state providing SQLite access.
/// - `input`: Candidate theme payload containing hex colours and thresholds.
///
/// Returns:
/// - `Ok(Json<Theme>)` with normalised lowercase hex values.
/// - `Err(Error)` with HTTP 400 if any colour, angle, or threshold is invalid.
pub async fn save_theme(State(app): State<Shared>, Json(input): Json<Theme>) -> Result<Json<Theme>>
```

### DOCK-15 (Required) — Explain Invariants, Not Syntax
- Inline comments must document **why** a rule exists (financial rounding direction, UK `04:00 Europe/London` daily cache boundary, security allowlists, backward-compatible SQLite keys) — never trivial restatements of Rust syntax.

---

## 4. Domain, Security & Verification Rules

### DOCK-16 (Mandatory) — Secrets & Privacy Isolation
- Never log, return to browsers, or embed in images any API keys, workspace passwords, gateway tokens, session cookies, or private file paths.
- Compare secrets and tokens in constant time (`subtle::ConstantTimeEq`).

### DOCK-17 (Mandatory) — Integer Money Arithmetic
- Store, settle, roll up, and sum monetary ledger values in signed integer pence (`i64`).
- Convert from user-entered floating-point pounds to integer pence at the validation boundary via `calculator::pence`.

### DOCK-18 (Required) — Verification Gate & Deviation Tracking
Before committing Rust changes, run and verify zero errors and zero warnings:

```sh
cargo check --release --locked
cargo clippy --locked -- -D warnings
cargo test --locked
```

Any required deviation from a `Required` rule must be annotated inline:

```rust
// MISRA-DEVIATION(DOCK-04): value is finite and clamped to [0.0, 255.0] before cast.
#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
```
