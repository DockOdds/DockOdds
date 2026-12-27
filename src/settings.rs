//! ============================================================================
//! Module:      crate::settings
//! Purpose:     Workspace preferences, provider keys, sports config, and theme CSS.
//! Details:     Stores exchange/commission defaults, matched-exchange mappings,
//!              configurable appearance gradients served via `/theme.css`, and
//!              strictly validated API keys inside the private secrets vault.
//! ============================================================================

use axum::{
    Json,
    extract::{Path, State},
    http::{StatusCode, header},
    response::IntoResponse,
};
use rusqlite::{Connection, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    secrets::valid_provider_key,
    server::{App, Error, Result, Shared},
    store,
};

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Source {
    #[default]
    TheOddsApi,
    Oddspapi,
    #[serde(rename = "propline")]
    PropLine,
    Manual,
}

impl Source {
    /// All external REST API odds providers that accept a configured API key.
    pub const API_PROVIDERS: &'static [Self] = &[Self::TheOddsApi, Self::Oddspapi, Self::PropLine];

    pub fn name(self) -> &'static str {
        match self {
            Self::TheOddsApi => "The Odds API",
            Self::Oddspapi => "OddsPapi",
            Self::PropLine => "PropLine",
            Self::Manual => "Manual entry",
        }
    }

    pub fn key_name(self) -> Option<&'static str> {
        match self {
            Self::TheOddsApi => Some("odds-api-key"),
            Self::Oddspapi => Some("oddspapi-api-key"),
            Self::PropLine => Some("propline-api-key"),
            Self::Manual => None,
        }
    }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "UPPERCASE")]
pub enum Currency {
    #[default]
    Gbp,
    Eur,
    Usd,
    Aud,
    Cad,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Exchange {
    #[default]
    Smarkets,
    BetfairExUk,
    Matchbook,
}

impl Exchange {
    pub const ALL: &'static [Self] = &[Self::Smarkets, Self::BetfairExUk, Self::Matchbook];

    pub fn key(self) -> &'static str {
        match self {
            Self::Smarkets => "smarkets",
            Self::BetfairExUk => "betfair_ex_uk",
            Self::Matchbook => "matchbook",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Smarkets => "Smarkets",
            Self::BetfairExUk => "Betfair Exchange",
            Self::Matchbook => "Matchbook",
        }
    }

    pub fn provider_key(self, source: Source) -> Option<&'static str> {
        match (source, self) {
            (Source::TheOddsApi, _) => Some(self.key()),
            (Source::Oddspapi, Self::BetfairExUk) => Some("betfair-ex"),
            (Source::Oddspapi, Self::Matchbook) => Some("matchbook"),
            (Source::Oddspapi, Self::Smarkets) => None,
            (Source::PropLine, Self::Smarkets) => Some("smarkets"),
            (Source::PropLine, Self::BetfairExUk) => Some("betfair_ex"),
            (Source::PropLine, Self::Matchbook) => Some("matchbook"),
            (Source::Manual, _) => None,
        }
    }

    /// Returns the provider's remote exchange key for `(source, league)`, accounting
    /// for sport-specific exchange coverage such as PropLine horse racing (`betfair_ex` only).
    pub fn provider_key_for_league(self, source: Source, league: &str) -> Option<&'static str> {
        if source == Source::PropLine && crate::odds::cache::is_racing_league(league) {
            return match self {
                Self::BetfairExUk => Some("betfair_ex"),
                Self::Smarkets | Self::Matchbook => None,
            };
        }
        self.provider_key(source)
    }

    pub(crate) fn default_commission(self) -> f64 {
        match self {
            Self::Smarkets => 2.0,
            Self::BetfairExUk => 5.0,
            Self::Matchbook => 2.0,
        }
    }
}

/// Default lookahead horizon in days for all-sport matcher searches.
pub const DEFAULT_MATCH_DAYS: u8 = 7;
/// Minimum lookahead horizon in days.
pub const MIN_MATCH_DAYS: u8 = 1;
/// Maximum lookahead horizon in days.
pub const MAX_MATCH_DAYS: u8 = 14;
/// Default maximum number of ranked matches returned per search.
pub const DEFAULT_MAX_MATCHES: u16 = 40;
/// Minimum ranked matches limit configurable in Settings.
pub const MIN_MAX_MATCHES: u16 = 5;
/// Maximum ranked matches limit configurable in Settings.
pub const MAX_MAX_MATCHES: u16 = 100;
/// Maximum configurable monthly API request/credit cap.
pub const MAX_MONTHLY_LIMIT: u32 = 1_000_000;
/// Minimum valid decimal back odds configurable in Settings.
pub const MIN_ODDS_BOUND: f64 = 1.01;
/// Maximum valid decimal back odds configurable in Settings.
pub const MAX_ODDS_BOUND: f64 = 10_000.0;

/// Default fallback single qualifying loss percentage before historical bets accumulate.
pub const DEFAULT_EV_QUALIFYING_LOSS_PCT: f64 = 5.0;
/// Default fallback single free-bet (SNR) extraction percentage before historical bets accumulate.
pub const DEFAULT_EV_FREEBET_SNR_PCT: f64 = 75.0;

/// Default pre-filled deposit amount in Bookies & Exchange deposit forms.
pub const DEFAULT_DEPOSIT_AMOUNT: f64 = 25.0;

fn default_match_days() -> u8 {
    DEFAULT_MATCH_DAYS
}

fn default_max_matches() -> u16 {
    DEFAULT_MAX_MATCHES
}

fn default_ev_qualifying_loss_pct() -> f64 {
    DEFAULT_EV_QUALIFYING_LOSS_PCT
}

fn default_ev_freebet_snr_pct() -> f64 {
    DEFAULT_EV_FREEBET_SNR_PCT
}

fn default_true() -> bool {
    true
}

fn default_deposit_amount() -> f64 {
    DEFAULT_DEPOSIT_AMOUNT
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
pub struct Settings {
    #[serde(default)]
    pub currency: Currency,
    pub exchange: Exchange,
    pub commission: f64,
    pub stake: f64,
    #[serde(default)]
    pub share_linked_blocks: bool,
    #[serde(default)]
    pub matched_exchange: Option<Exchange>,
    #[serde(default = "default_match_days")]
    pub match_days: u8,
    #[serde(default = "default_max_matches")]
    pub max_matches: u16,
    #[serde(default)]
    pub odds_monthly_limit: Option<u32>,
    #[serde(default)]
    pub oddspapi_monthly_limit: Option<u32>,
    #[serde(default, alias = "propline_monthly_limit")]
    pub propline_daily_limit: Option<u32>,
    #[serde(default)]
    pub qualifying_min_odds: Option<f64>,
    #[serde(default)]
    pub qualifying_max_odds: Option<f64>,
    #[serde(default)]
    pub freebet_min_odds: Option<f64>,
    #[serde(default)]
    pub freebet_max_odds: Option<f64>,
    #[serde(default)]
    pub external_api_enabled: bool,
    #[serde(default = "default_ev_qualifying_loss_pct")]
    pub ev_qualifying_loss_pct: f64,
    #[serde(default = "default_ev_freebet_snr_pct")]
    pub ev_freebet_snr_pct: f64,
    #[serde(default)]
    pub ev_min_threshold: f64,
    #[serde(default = "default_true")]
    pub ev_auto_prune: bool,
    #[serde(default = "default_true")]
    pub daily_offers_enabled: bool,
    #[serde(default = "default_deposit_amount")]
    pub default_deposit_amount: f64,
    #[serde(default)]
    pub confirm_refresh_popup: bool,
    #[serde(default)]
    pub auto_refresh_enabled: bool,
}

impl Settings {
    /// Resolves the exchange feed key for `(source, leagues)`, falling back to `matched_exchange`
    /// when the primary exchange has no coverage for any league in `leagues`.
    pub fn resolve_exchange_for_leagues(
        self,
        source: Source,
        leagues: &[String],
    ) -> Option<(Exchange, Option<&'static str>)> {
        let supports_any = |exchange: Exchange| {
            if leagues.is_empty() {
                exchange.provider_key(source).is_some()
            } else {
                leagues
                    .iter()
                    .any(|league| exchange.provider_key_for_league(source, league).is_some())
            }
        };
        if supports_any(self.exchange) {
            return Some((self.exchange, None));
        }
        let matched = self.matched_exchange.filter(|&other| other != self.exchange)?;
        supports_any(matched).then_some((matched, Some(matched.name())))
    }

    /// Returns the configured `(min, max)` decimal back-odds bounds for `mode`.
    pub fn odds_bounds(self, mode: crate::calculator::Mode) -> (Option<f64>, Option<f64>) {
        match mode {
            crate::calculator::Mode::Freebet => (self.freebet_min_odds, self.freebet_max_odds),
            crate::calculator::Mode::Qualifying | crate::calculator::Mode::Manual => {
                (self.qualifying_min_odds, self.qualifying_max_odds)
            }
        }
    }
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            currency: Currency::Gbp,
            exchange: Exchange::Smarkets,
            commission: 2.0,
            stake: 10.0,
            share_linked_blocks: false,
            matched_exchange: None,
            match_days: DEFAULT_MATCH_DAYS,
            max_matches: DEFAULT_MAX_MATCHES,
            odds_monthly_limit: None,
            oddspapi_monthly_limit: None,
            propline_daily_limit: None,
            qualifying_min_odds: None,
            qualifying_max_odds: None,
            freebet_min_odds: None,
            freebet_max_odds: None,
            external_api_enabled: false,
            ev_qualifying_loss_pct: DEFAULT_EV_QUALIFYING_LOSS_PCT,
            ev_freebet_snr_pct: DEFAULT_EV_FREEBET_SNR_PCT,
            ev_min_threshold: 0.0,
            ev_auto_prune: true,
            daily_offers_enabled: true,
            default_deposit_amount: DEFAULT_DEPOSIT_AMOUNT,
            confirm_refresh_popup: false,
            auto_refresh_enabled: false,
        }
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Eq, Serialize)]
#[serde(default)]
pub struct Theme {
    pub banner_start: String,
    pub banner_end: String,
    pub banner_angle: u16,
    pub accent: String,
    pub background: String,
    pub usage_high: String,
    pub usage_mid: String,
    pub usage_low: String,
    pub usage_warn_pct: u8,
    pub usage_smooth: bool,
}

impl Default for Theme {
    fn default() -> Self {
        Self {
            banner_start: "#16392e".into(),
            banner_end: "#112d24".into(),
            banner_angle: 180,
            accent: "#126149".into(),
            background: "#f2f5f3".into(),
            usage_high: "#0f6b4a".into(),
            usage_mid: "#d97706".into(),
            usage_low: "#b4232c".into(),
            usage_warn_pct: 80,
            usage_smooth: true,
        }
    }
}

/// Validates and normalises a `#RRGGBB` 6-digit hexadecimal colour string.
fn normalize_hex(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    if bytes.len() == 7
        && bytes[0] == b'#'
        && bytes[1..].iter().all(|byte| byte.is_ascii_hexdigit())
    {
        Ok(trimmed.to_ascii_lowercase())
    } else {
        Err(Error::bad("Enter colours as 6-digit hex codes like #126149."))
    }
}

/// Scales each RGB channel of a validated `#RRGGBB` hex colour by `factor`.
fn darken_hex(hex: &str, factor: f64) -> String {
    let parse = |range: std::ops::Range<usize>| {
        u8::from_str_radix(&hex[range], 16).unwrap_or(0)
    };
    // MISRA-DEVIATION(DOCK-04): value is finite and clamped to [0.0, 255.0] before u8 cast.
    let scale = |channel: u8| ((f64::from(channel) * factor).round().clamp(0.0, 255.0)) as u8;
    format!(
        "#{:02x}{:02x}{:02x}",
        scale(parse(1..3)),
        scale(parse(3..5)),
        scale(parse(5..7))
    )
}

impl Theme {
    /// Validates all hex colours, gradient angle (`0..=360`), and warning threshold (`1..=99`).
    pub fn validated(self) -> Result<Self> {
        if self.banner_angle > 360 {
            return Err(Error::bad("Gradient angle must be between 0 and 360 degrees."));
        }
        if !(1..=99).contains(&self.usage_warn_pct) {
            return Err(Error::bad("Warning threshold must be between 1% and 99%."));
        }
        Ok(Self {
            banner_start: normalize_hex(&self.banner_start)?,
            banner_end: normalize_hex(&self.banner_end)?,
            banner_angle: self.banner_angle,
            accent: normalize_hex(&self.accent)?,
            background: normalize_hex(&self.background)?,
            usage_high: normalize_hex(&self.usage_high)?,
            usage_mid: normalize_hex(&self.usage_mid)?,
            usage_low: normalize_hex(&self.usage_low)?,
            usage_warn_pct: self.usage_warn_pct,
            usage_smooth: self.usage_smooth,
        })
    }

    /// Serialises validated theme fields as a CSP-safe `:root { ... }` stylesheet.
    pub fn to_css(&self) -> String {
        let accent_hover = darken_hex(&self.accent, 0.8);
        format!(
            ":root{{\
             --banner-start:{};\
             --banner-end:{};\
             --banner-angle:{}deg;\
             --green:{};\
             --green-hover:{};\
             --page-bg:{};\
             --usage-high:{};\
             --usage-mid:{};\
             --usage-low:{};\
             }}\n",
            self.banner_start,
            self.banner_end,
            self.banner_angle,
            self.accent,
            accent_hover,
            self.background,
            self.usage_high,
            self.usage_mid,
            self.usage_low,
        )
    }
}

/// Reads persisted theme settings from SQLite, falling back to `Theme::default()`.
pub fn read_theme(db: &Connection) -> Result<Theme> {
    let saved = store::get::<Theme>(db, "settings", "theme")?.unwrap_or_default();
    Ok(saved.validated().unwrap_or_default())
}

/// Checks whether a stake amount is strictly positive and at most £10,000.
pub fn valid_stake(stake: f64) -> bool {
    0.0 < stake && stake <= 10_000.0
}

/// Reads core workspace settings (`exchange`, `commission`, `stake`, linked blocks) from SQLite.
pub fn read(db: &Connection) -> Result<Settings> {
    Ok(store::get(db, "settings", "default")?.unwrap_or_default())
}

/// Resolves the active odds provider from saved preferences or configured API keys.
pub fn source(app: &App, db: &Connection) -> Result<Source> {
    #[derive(Deserialize)]
    struct Preferences {
        provider: Source,
    }
    if let Some(preferences) = store::get::<Preferences>(db, "settings", "football")? {
        return Ok(preferences.provider);
    }
    if provider_key(app, Source::TheOddsApi)?.is_none() {
        if provider_key(app, Source::Oddspapi)?.is_some() {
            return Ok(Source::Oddspapi);
        }
        if provider_key(app, Source::PropLine)?.is_some() {
            return Ok(Source::PropLine);
        }
    }
    Ok(Source::TheOddsApi)
}

/// Retrieves the private API key configured for `provider`, if present.
pub fn provider_key(app: &App, provider: Source) -> Result<Option<String>> {
    match provider.key_name() {
        Some(name) => Ok(app.secrets.get(name)?),
        None => Ok(None),
    }
}

fn commission(db: &Connection, value: Settings, exchange: Exchange) -> Result<f64> {
    if exchange == value.exchange {
        return Ok(value.commission);
    }
    Ok(store::get(db, "commission", exchange.key())?.unwrap_or(exchange.default_commission()))
}

/// HTTP handler for `GET /api/settings`; returns preferences, theme, sports, keys, and API usage.
pub async fn show(State(app): State<Shared>) -> Result<Json<Value>> {
    let db = app.store.open()?;
    let value = read(&db)?;
    let provider = source(&app, &db)?;
    let sports = crate::football::list_for(&db, provider)?;
    let leagues = crate::football::enabled_leagues_for(&db, provider)?;
    let api_usage = app.refresh.usage(&app, &db, provider)?;
    let theme = read_theme(&db)?;
    Ok(Json(json!({
        "value": value,
        "theme": theme,
        "sports": sports,
        "leagues": leagues,
        "provider": provider,
        "commission_rates": {
            "smarkets": commission(&db, value, Exchange::Smarkets)?,
            "betfair_ex_uk": commission(&db, value, Exchange::BetfairExUk)?,
            "matchbook": commission(&db, value, Exchange::Matchbook)?,
        },
        "keys": {
            "the_odds_api": provider_key(&app, Source::TheOddsApi)?.is_some(),
            "oddspapi": provider_key(&app, Source::Oddspapi)?.is_some(),
            "propline": provider_key(&app, Source::PropLine)?.is_some(),
        },
        "quota_resets_on": crate::odds::refresh::next_quota_reset(),
        "daily_quota_resets_on": crate::odds::refresh::next_daily_reset(),
        "api_limits": {
            "the_odds_api": app.refresh.effective_limit(&db, Source::TheOddsApi)?,
            "oddspapi": app.refresh.effective_limit(&db, Source::Oddspapi)?,
            "propline": app.refresh.effective_limit(&db, Source::PropLine)?,
        },
        "api_usage": api_usage,
        "external_api": {
            "enabled": value.external_api_enabled,
            "token_configured": crate::external_api::has_token(&app)?,
        },
        "email_scanner": {
            "enabled": crate::gmail::is_enabled(&app, &db)?,
        },
        "daily_offers": crate::daily_offers::summary(&db)?
    })))
}

#[derive(Deserialize)]
pub struct SportsUpdate {
    sports: Vec<crate::football::Sport>,
}

/// HTTP handler for `PUT /api/settings/sports`; validates and persists the active provider's sports catalog.
pub async fn save_sports(
    State(app): State<Shared>,
    Json(input): Json<SportsUpdate>,
) -> Result<Json<Vec<crate::football::Sport>>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider = source(&app, &tx)?;
    let saved = crate::football::save_for(&tx, provider, input.sports)?;
    tx.commit()?;
    Ok(Json(saved))
}

/// HTTP handler for `POST /api/settings/sports/reset`; restores default sports and leagues for the active provider.
pub async fn reset_sports(State(app): State<Shared>) -> Result<Json<Vec<crate::football::Sport>>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let provider = source(&app, &tx)?;
    let defaults = crate::football::defaults_for(provider);
    let saved = crate::football::save_for(&tx, provider, defaults)?;
    tx.commit()?;
    Ok(Json(saved))
}

/// HTTP handler for `PUT /api/settings/theme`; validates and saves theme colours and gradients.
pub async fn save_theme(State(app): State<Shared>, Json(input): Json<Theme>) -> Result<Json<Theme>> {
    let theme = input.validated()?;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::put(&tx, "settings", "theme", &theme)?;
    tx.commit()?;
    Ok(Json(theme))
}

/// HTTP handler for `POST /api/settings/theme/reset`; restores default Forest theme colours.
pub async fn reset_theme(State(app): State<Shared>) -> Result<Json<Theme>> {
    let theme = Theme::default();
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    store::put(&tx, "settings", "theme", &theme)?;
    tx.commit()?;
    Ok(Json(theme))
}

/// HTTP handler for `GET /theme.css`; serves dynamic CSS custom properties under `style-src 'self'`.
pub async fn theme_css(State(app): State<Shared>) -> impl IntoResponse {
    let css = app
        .store
        .open()
        .ok()
        .and_then(|db| read_theme(&db).ok())
        .unwrap_or_default()
        .to_css();
    ([(header::CONTENT_TYPE, "text/css; charset=utf-8")], css)
}

#[derive(Deserialize)]
pub struct Update {
    value: Settings,
    provider: Source,
}

/// Validates an optional `(min, max)` decimal back-odds pair against global bounds.
fn validate_odds_range(min: Option<f64>, max: Option<f64>, range_err: &'static str, order_err: &'static str) -> Result<()> {
    let valid =
        |value: f64| value.is_finite() && (MIN_ODDS_BOUND..=MAX_ODDS_BOUND).contains(&value);
    if min.is_some_and(|value| !valid(value)) || max.is_some_and(|value| !valid(value)) {
        return Err(Error::bad(range_err));
    }
    if min.zip(max).is_some_and(|(low, high)| low > high) {
        return Err(Error::bad(order_err));
    }
    Ok(())
}

/// HTTP handler for `PUT /api/settings`; saves provider, exchange, commission, odds bounds, and block sharing.
pub async fn save(State(app): State<Shared>, Json(update): Json<Update>) -> Result<StatusCode> {
    let mut value = update.value;
    if value.matched_exchange == Some(value.exchange) {
        value.matched_exchange = None;
    }
    if !valid_stake(value.stake) || !(0.0..100.0).contains(&value.commission) {
        return Err(Error::bad(
            "Enter a positive stake and an exchange commission below 100%.",
        ));
    }
    if !(MIN_MATCH_DAYS..=MAX_MATCH_DAYS).contains(&value.match_days) {
        return Err(Error::bad("Match window must be between 1 and 14 days."));
    }
    if !(MIN_MAX_MATCHES..=MAX_MAX_MATCHES).contains(&value.max_matches) {
        return Err(Error::bad("Max matches shown must be between 5 and 100."));
    }
    validate_odds_range(
        value.qualifying_min_odds,
        value.qualifying_max_odds,
        "Qualifying bet odds must be between 1.01 and 10000.",
        "Qualifying bet minimum odds cannot exceed maximum odds.",
    )?;
    validate_odds_range(
        value.freebet_min_odds,
        value.freebet_max_odds,
        "Free bet odds must be between 1.01 and 10000.",
        "Free bet minimum odds cannot exceed maximum odds.",
    )?;
    if value
        .odds_monthly_limit
        .is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
        || value
            .oddspapi_monthly_limit
            .is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
        || value
            .propline_daily_limit
            .is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
    {
        return Err(Error::bad(
            "Monthly API limits must be between 0 and 1,000,000.",
        ));
    }
    if !value.ev_qualifying_loss_pct.is_finite()
        || !(0.0..=50.0).contains(&value.ev_qualifying_loss_pct)
    {
        return Err(Error::bad(
            "Fallback qualifying loss % must be between 0% and 50%.",
        ));
    }
    if !value.ev_freebet_snr_pct.is_finite()
        || !(10.0..=100.0).contains(&value.ev_freebet_snr_pct)
    {
        return Err(Error::bad(
            "Fallback free-bet SNR extraction % must be between 10% and 100%.",
        ));
    }
    if !value.ev_min_threshold.is_finite()
        || !(-100.0..=1_000.0).contains(&value.ev_min_threshold)
    {
        return Err(Error::bad(
            "Minimum True EV threshold must be between -100 and 1000.",
        ));
    }
    if !value.default_deposit_amount.is_finite()
        || !(1.0..=10_000.0).contains(&value.default_deposit_amount)
    {
        return Err(Error::bad(
            "Default deposit amount must be between 1 and 10,000.",
        ));
    }
    let _guard = app.refresh.guard.lock().await;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let previous = read(&tx)?;
    value.external_api_enabled = previous.external_api_enabled;
    store::put(
        &tx,
        "commission",
        previous.exchange.key(),
        &previous.commission,
    )?;
    store::put(&tx, "commission", value.exchange.key(), &value.commission)?;
    store::put(&tx, "settings", "default", &value)?;
    if value.share_linked_blocks {
        crate::books::prune_blocked_work(&tx)?;
    }
    let mut football = store::get::<Value>(&tx, "settings", "football")?.unwrap_or_else(
        || json!({ "book": "", "league": "soccer_epl", "mode": "qualifying", "cheap_api": true }),
    );
    football["provider"] = json!(update.provider);
    store::put(&tx, "settings", "football", &football)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct ProviderInput {
    provider: Source,
}

/// HTTP handler for `PUT /api/settings/provider`; switches the active odds API supplier.
pub async fn save_provider(
    State(app): State<Shared>,
    Json(input): Json<ProviderInput>,
) -> Result<StatusCode> {
    if input.provider != Source::Manual && provider_key(&app, input.provider)?.is_none() {
        return Err(Error::bad(
            "Add an API key for that odds supplier in Settings first.",
        ));
    }
    let _guard = app.refresh.guard.lock().await;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut football = store::get::<Value>(&tx, "settings", "football")?.unwrap_or_else(
        || json!({ "book": "", "league": "soccer_epl", "mode": "qualifying", "cheap_api": true }),
    );
    football["provider"] = json!(input.provider);
    store::put(&tx, "settings", "football", &football)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct AutoRefreshInput {
    enabled: bool,
}

/// HTTP handler for `PUT /api/settings/auto-refresh`; enables or disables active-client 1m cache refresh.
pub async fn save_auto_refresh(
    State(app): State<Shared>,
    Json(input): Json<AutoRefreshInput>,
) -> Result<Json<Value>> {
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut value = read(&tx)?;
    value.auto_refresh_enabled = input.enabled;
    store::put(&tx, "settings", "default", &value)?;
    tx.commit()?;
    Ok(Json(json!({ "auto_refresh_enabled": value.auto_refresh_enabled })))
}

#[derive(Deserialize)]
pub struct MatchedExchangeInput {
    matched_exchange: Option<Exchange>,
}

/// Input payload for `PUT /api/settings/api-limits`.
#[derive(Deserialize)]
pub struct ApiLimitsInput {
    the_odds_api: u32,
    oddspapi: u32,
    #[serde(default)]
    propline: Option<u32>,
}

/// HTTP handler for `PUT /api/settings/api-limits`; updates monthly app quota caps in SQLite.
pub async fn save_api_limits(
    State(app): State<Shared>,
    Json(input): Json<ApiLimitsInput>,
) -> Result<StatusCode> {
    if input.the_odds_api > MAX_MONTHLY_LIMIT
        || input.oddspapi > MAX_MONTHLY_LIMIT
        || input.propline.is_some_and(|cap| cap > MAX_MONTHLY_LIMIT)
    {
        return Err(Error::bad(
            "Monthly API limits must be between 0 and 1,000,000.",
        ));
    }
    let _guard = app.refresh.guard.lock().await;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut value = read(&tx)?;
    value.odds_monthly_limit = Some(input.the_odds_api);
    value.oddspapi_monthly_limit = Some(input.oddspapi);
    if let Some(cap) = input.propline {
        value.propline_daily_limit = Some(cap);
    }
    store::put(&tx, "settings", "default", &value)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `PUT /api/settings/matched-exchange`; updates the fallback lay exchange.
pub async fn save_matched_exchange(
    State(app): State<Shared>,
    Json(input): Json<MatchedExchangeInput>,
) -> Result<StatusCode> {
    let _guard = app.refresh.guard.lock().await;
    let mut db = app.store.open()?;
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let mut value = read(&tx)?;
    value.matched_exchange = input
        .matched_exchange
        .filter(|&matched| matched != value.exchange);
    store::put(&tx, "settings", "default", &value)?;
    tx.commit()?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct KeyInput {
    key: String,
}

/// HTTP handler for `PUT /api/settings/keys/{source}`; validates and stores a provider API key.
pub async fn save_key(
    State(app): State<Shared>,
    Path(source): Path<Source>,
    Json(input): Json<KeyInput>,
) -> Result<StatusCode> {
    let name = source
        .key_name()
        .ok_or_else(|| Error::bad("Choose an odds provider."))?;
    let key = input.key.trim();
    if !valid_provider_key(key) {
        return Err(Error::bad(
            "Enter a key of up to 4096 characters without spaces.",
        ));
    }
    let _guard = app.refresh.guard.lock().await;
    app.secrets.save(name, Some(key))?;
    Ok(StatusCode::NO_CONTENT)
}

/// HTTP handler for `DELETE /api/settings/keys/{source}`; removes a stored provider API key.
pub async fn remove_key(
    State(app): State<Shared>,
    Path(source): Path<Source>,
) -> Result<StatusCode> {
    let name = source
        .key_name()
        .ok_or_else(|| Error::bad("Choose an odds provider."))?;
    let _guard = app.refresh.guard.lock().await;
    app.secrets.save(name, None)?;
    Ok(StatusCode::NO_CONTENT)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::calculator::Mode;

    #[test]
    fn validates_qualifying_and_freebet_odds_ranges() {
        let check = |min, max| validate_odds_range(min, max, "range", "order");
        assert!(check(None, None).is_ok());
        assert!(check(Some(1.5), Some(5.0)).is_ok());
        assert!(check(Some(4.0), None).is_ok());
        assert!(check(None, Some(10.0)).is_ok());
        assert!(check(Some(1.0), Some(5.0)).is_err());
        assert!(check(Some(6.0), Some(4.0)).is_err());
        assert!(check(Some(f64::NAN), None).is_err());
        assert!(check(None, Some(10_001.0)).is_err());
    }

    #[test]
    fn resolves_odds_bounds_by_bet_mode() {
        let settings = Settings {
            qualifying_min_odds: Some(1.5),
            qualifying_max_odds: Some(4.0),
            freebet_min_odds: Some(4.5),
            freebet_max_odds: Some(12.0),
            ..Settings::default()
        };
        assert_eq!(settings.odds_bounds(Mode::Qualifying), (Some(1.5), Some(4.0)));
        assert_eq!(settings.odds_bounds(Mode::Freebet), (Some(4.5), Some(12.0)));
    }
}
