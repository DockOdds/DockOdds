//! ============================================================================
//! Module:      crate::gmail::client
//! Purpose:     Bounded HTTP client for Google OAuth2 and Gmail REST API.
//! Details:     Exchanges PKCE authorization codes, refreshes access tokens,
//!              revokes tokens on disconnect, and fetches read-only Gmail
//!              profile and message payloads with strict timeouts.
//! ============================================================================

use std::time::Duration;

use reqwest::Client;
use serde::Deserialize;

use crate::{
    StartupResult,
    gmail::{
        encoding::url_encode,
        parser::MimePart,
    },
    server::{Error, Result},
};

const DEFAULT_AUTH_URL: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const DEFAULT_TOKEN_URL: &str = "https://oauth2.googleapis.com/token";
const DEFAULT_REVOKE_URL: &str = "https://oauth2.googleapis.com/revoke";
const DEFAULT_GMAIL_API_BASE: &str = "https://gmail.googleapis.com/gmail/v1/users/me";
const GMAIL_READONLY_SCOPE: &str = "https://www.googleapis.com/auth/gmail.readonly email";

#[derive(Clone)]
pub struct Endpoints {
    pub auth_url: String,
    pub token_url: String,
    pub revoke_url: String,
    pub api_base: String,
}

impl Default for Endpoints {
    fn default() -> Self {
        Self {
            auth_url: DEFAULT_AUTH_URL.into(),
            token_url: DEFAULT_TOKEN_URL.into(),
            revoke_url: DEFAULT_REVOKE_URL.into(),
            api_base: DEFAULT_GMAIL_API_BASE.into(),
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct TokenResponse {
    pub access_token: String,
    #[serde(default)]
    pub refresh_token: Option<String>,
    #[serde(default)]
    pub expires_in: i64,
}

#[derive(Debug, Deserialize)]
pub struct ProfileResponse {
    #[serde(rename = "emailAddress")]
    pub email_address: String,
}

#[derive(Debug, Deserialize)]
pub struct MessageListResponse {
    #[serde(default)]
    pub messages: Vec<MessageRef>,
}

#[derive(Debug, Deserialize)]
pub struct MessageRef {
    pub id: String,
}

#[derive(Debug, Deserialize)]
pub struct MessageDetail {
    pub id: String,
    #[serde(default)]
    pub snippet: String,
    #[serde(default, rename = "internalDate")]
    pub internal_date: Option<String>,
    #[serde(default)]
    pub payload: MimePart,
}

/// Builds the hardened `reqwest::Client` used for Google OAuth and Gmail requests.
pub fn build_http_client() -> StartupResult<Client> {
    Ok(Client::builder()
        .connect_timeout(Duration::from_secs(10))
        .timeout(Duration::from_secs(20))
        .redirect(reqwest::redirect::Policy::none())
        .build()?)
}

/// Builds the Google OAuth 2.0 PKCE authorization URL.
pub fn authorization_url(
    endpoints: &Endpoints,
    client_id: &str,
    redirect_uri: &str,
    state: &str,
    code_challenge: &str,
) -> String {
    format!(
        "{}?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&state={}&code_challenge={}&code_challenge_method=S256",
        endpoints.auth_url,
        url_encode(client_id),
        url_encode(redirect_uri),
        url_encode(GMAIL_READONLY_SCOPE),
        url_encode(state),
        url_encode(code_challenge),
    )
}

/// Exchanges a Google authorization `code` + PKCE `code_verifier` for OAuth tokens.
pub async fn exchange_code(
    http: &Client,
    endpoints: &Endpoints,
    client_id: &str,
    client_secret: Option<&str>,
    redirect_uri: &str,
    code: &str,
    code_verifier: &str,
) -> Result<TokenResponse> {
    let mut form = vec![
        ("grant_type", "authorization_code"),
        ("code", code),
        ("client_id", client_id),
        ("redirect_uri", redirect_uri),
        ("code_verifier", code_verifier),
    ];
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    let response = http
        .post(&endpoints.token_url)
        .form(&form)
        .send()
        .await
        .map_err(|_| Error::bad("Could not reach Google to finish sign-in."))?;
    if !response.status().is_success() {
        return Err(Error::bad(
            "Google rejected the sign-in code. Check your Client ID, Client Secret, and Redirect URI.",
        ));
    }
    response
        .json::<TokenResponse>()
        .await
        .map_err(|_| Error::bad("Could not read Google's sign-in response."))
}

/// Refreshes a short-lived Gmail access token using the stored refresh token.
pub async fn refresh_access_token(
    http: &Client,
    endpoints: &Endpoints,
    client_id: &str,
    client_secret: Option<&str>,
    refresh_token: &str,
) -> Result<TokenResponse> {
    let mut form = vec![
        ("grant_type", "refresh_token"),
        ("client_id", client_id),
        ("refresh_token", refresh_token),
    ];
    if let Some(secret) = client_secret.filter(|s| !s.is_empty()) {
        form.push(("client_secret", secret));
    }
    let response = http
        .post(&endpoints.token_url)
        .form(&form)
        .send()
        .await
        .map_err(|_| Error::bad("Could not reach Google to refresh Gmail access."))?;
    if !response.status().is_success() {
        return Err(Error::bad(
            "Google session expired or was revoked. Please sign in with Google again.",
        ));
    }
    response
        .json::<TokenResponse>()
        .await
        .map_err(|_| Error::bad("Could not read Google's token refresh response."))
}

/// Revokes a Google refresh or access token on disconnect (best-effort).
pub async fn revoke_token(http: &Client, endpoints: &Endpoints, token: &str) {
    let _ = http
        .post(&endpoints.revoke_url)
        .form(&[("token", token)])
        .send()
        .await;
}

/// Fetches the connected Gmail account's email address.
pub async fn fetch_profile(
    http: &Client,
    endpoints: &Endpoints,
    access_token: &str,
) -> Result<ProfileResponse> {
    let url = format!("{}/profile", endpoints.api_base);
    let response = http
        .get(url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|_| Error::bad("Could not fetch your Gmail profile."))?;
    if !response.status().is_success() {
        return Err(Error::bad("Google declined the Gmail profile request."));
    }
    response
        .json::<ProfileResponse>()
        .await
        .map_err(|_| Error::bad("Could not read your Gmail profile."))
}

/// Lists recent Gmail message IDs matching `query`, bounded by `max_results`.
pub async fn list_messages(
    http: &Client,
    endpoints: &Endpoints,
    access_token: &str,
    query: &str,
    max_results: u16,
) -> Result<Vec<MessageRef>> {
    let url = format!(
        "{}/messages?q={}&maxResults={}",
        endpoints.api_base,
        url_encode(query),
        max_results.clamp(1, 100),
    );
    let response = http
        .get(url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|_| Error::bad("Could not query Gmail messages."))?;
    if !response.status().is_success() {
        return Err(Error::bad(
            "Gmail declined the message list request. Try signing in with Google again.",
        ));
    }
    let parsed = response
        .json::<MessageListResponse>()
        .await
        .map_err(|_| Error::bad("Could not read Gmail message list."))?;
    Ok(parsed.messages)
}

/// Fetches full headers and MIME payload for a single Gmail message ID.
pub async fn fetch_message(
    http: &Client,
    endpoints: &Endpoints,
    access_token: &str,
    id: &str,
) -> Result<MessageDetail> {
    let url = format!("{}/messages/{}?format=full", endpoints.api_base, url_encode(id));
    let response = http
        .get(url)
        .bearer_auth(access_token)
        .send()
        .await
        .map_err(|_| Error::bad("Could not fetch Gmail message content."))?;
    if !response.status().is_success() {
        return Err(Error::bad("Gmail declined a message read request."));
    }
    response
        .json::<MessageDetail>()
        .await
        .map_err(|_| Error::bad("Could not parse Gmail message content."))
}
