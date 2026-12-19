//! ============================================================================
//! Module:      crate::gmail::imap
//! Purpose:     Hardened pure-Rust IMAP4rev1 client over TLS.
//! Details:     Connects via `tokio-rustls` with Mozilla root certificates,
//!              scans mailboxes read-only (`EXAMINE` + `BODY.PEEK`) so unread
//!              flags stay untouched, and supports explicit deletion via
//!              read-write `SELECT` (moving to `\Trash` / `[Gmail]/Bin` when
//!              available, or marking `\Deleted` + `EXPUNGE`).
//! ============================================================================

use std::{sync::Arc, time::Duration};

use chrono::{DateTime, NaiveDateTime, TimeZone, Utc};
use rustls::{ClientConfig, RootCertStore, pki_types::ServerName};
use tokio::{
    io::{AsyncBufReadExt, AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, BufReader},
    net::TcpStream,
    time::timeout,
};
use tokio_rustls::TlsConnector;

use crate::{
    gmail::{
        encoding::{base64_decode, decode_mime_header, decode_quoted_printable},
        parser::{collapse_whitespace, normalise_body_lines, strip_html},
    },
    server::{Error, Result},
};

/// TCP + TLS connection timeout.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Per-command read/write timeout.
const IO_TIMEOUT: Duration = Duration::from_secs(15);
/// Overall timeout for a full inbox scan.
const SCAN_TIMEOUT: Duration = Duration::from_secs(45);
/// Maximum length of a single IMAP response line (64 KiB).
const MAX_LINE_BYTES: usize = 64 * 1024;
/// Maximum literal block read from a single IMAP response (384 KiB).
const MAX_LITERAL_BYTES: usize = 384 * 1024;
/// Maximum response lines read per IMAP command before aborting.
const MAX_COMMAND_LINES: usize = 1_024;
/// Maximum body bytes requested from the IMAP server per message (256 KiB).
const MAX_BODY_PEEK_BYTES: usize = 256 * 1024;

/// IMAP connection credentials and target mailbox.
#[derive(Clone, Debug)]
pub struct Credentials {
    pub host: String,
    pub port: u16,
    pub email: String,
    pub password: String,
    pub mailbox: String,
    pub use_tls: bool,
}

/// Raw email summary fetched from IMAP for keyword/offer parsing.
#[derive(Clone, Debug)]
pub struct FetchedMessage {
    pub uid: String,
    pub from: String,
    pub subject: String,
    pub body: String,
    pub snippet: String,
    pub received_at: DateTime<Utc>,
}

trait ImapStream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> ImapStream for T {}

struct Session {
    reader: BufReader<Box<dyn ImapStream>>,
    next_tag: u32,
}

/// Tests IMAP login and read-only `EXAMINE` on the configured mailbox.
pub async fn test_connection(creds: &Credentials) -> Result<()> {
    timeout(SCAN_TIMEOUT, async {
        let mut session = connect_and_open(creds, false).await?;
        session.logout().await;
        Ok(())
    })
    .await
    .map_err(|_| Error::bad("Timed out while connecting to the IMAP server."))?
}

/// Deletes a single email by UID using read-write `SELECT`.
///
/// Moves the email to the server's `\Trash` folder (e.g. `[Gmail]/Bin` or `[Gmail]/Trash`)
/// when advertised via `LIST "" "*"`, falling back to `\Deleted` + `EXPUNGE`.
/// Returns the Trash folder name when moved, or `None` when expunged directly.
pub async fn delete_message(creds: &Credentials, uid: u64) -> Result<Option<String>> {
    timeout(SCAN_TIMEOUT, async {
        let mut session = connect_and_open(creds, true).await?;
        let list_lines = session.command("LIST \"\" \"*\"").await.unwrap_or_default();
        let trash = parse_trash_mailbox(&list_lines)
            .filter(|name| !name.eq_ignore_ascii_case(&creds.mailbox));

        let moved_to = if let Some(trash_box) = trash {
            let quoted_trash = imap_quote(&trash_box);
            let move_cmd = format!("UID MOVE {uid} {quoted_trash}");
            if session.command(&move_cmd).await.is_err() {
                let copy_cmd = format!("UID COPY {uid} {quoted_trash}");
                session
                    .command(&copy_cmd)
                    .await
                    .map_err(|_| Error::bad("Could not move that email to Trash on the IMAP server."))?;
                let store_cmd = format!("UID STORE {uid} +FLAGS.SILENT (\\Deleted)");
                session
                    .command(&store_cmd)
                    .await
                    .map_err(|_| Error::bad("Could not mark that email as deleted on the IMAP server."))?;
                session
                    .command("EXPUNGE")
                    .await
                    .map_err(|_| Error::bad("Could not expunge that email from the mailbox."))?;
            }
            Some(trash_box)
        } else {
            let store_cmd = format!("UID STORE {uid} +FLAGS.SILENT (\\Deleted)");
            session
                .command(&store_cmd)
                .await
                .map_err(|_| Error::bad("Could not mark that email as deleted on the IMAP server."))?;
            session
                .command("EXPUNGE")
                .await
                .map_err(|_| Error::bad("Could not expunge that email from the mailbox."))?;
            None
        };

        session.logout().await;
        Ok(moved_to)
    })
    .await
    .map_err(|_| Error::bad("Timed out while deleting the email from your mailbox."))?
}

/// Scans recent messages in the configured mailbox (read-only) without modifying unread state.
pub async fn fetch_recent(
    creds: &Credentials,
    lookback_days: u16,
    max_messages: u16,
) -> Result<Vec<FetchedMessage>> {
    timeout(SCAN_TIMEOUT, async {
        let mut session = connect_and_open(creds, false).await?;
        let since = format_imap_date(
            Utc::now() - chrono::Duration::days(i64::from(lookback_days.clamp(1, 90))),
        );
        let search_lines = session
            .command(&format!("UID SEARCH SINCE {since}"))
            .await?;
        let mut uids = parse_search_uids(&search_lines);
        // Scan newest emails first and respect the configured cap.
        uids.sort_unstable_by(|a, b| b.cmp(a));
        uids.truncate(usize::from(max_messages.clamp(1, 100)));

        let mut messages = Vec::with_capacity(uids.len());
        for uid in uids {
            let cmd = format!(
                "UID FETCH {uid} (INTERNALDATE BODY.PEEK[HEADER.FIELDS (FROM SUBJECT DATE)] BODY.PEEK[TEXT]<0.{MAX_BODY_PEEK_BYTES}>)"
            );
            let Ok(parts) = session.command_with_literals(&cmd).await else {
                continue;
            };
            if let Some(msg) = parse_fetch_response(uid, &parts) {
                messages.push(msg);
            }
        }
        session.logout().await;
        Ok(messages)
    })
    .await
    .map_err(|_| Error::bad("Timed out while scanning your mailbox. Try reducing max emails or lookback days."))?
}

async fn connect_and_open(creds: &Credentials, writable: bool) -> Result<Session> {
    validate_imap_string(&creds.host, "IMAP host")?;
    validate_imap_string(&creds.email, "email address")?;
    validate_imap_string(&creds.password, "App Password")?;
    validate_imap_string(&creds.mailbox, "mailbox name")?;

    let addr = format!("{}:{}", creds.host, creds.port);
    let tcp = timeout(CONNECT_TIMEOUT, TcpStream::connect(&addr))
        .await
        .map_err(|_| Error::bad("Timed out reaching the IMAP server. Check host and port."))?
        .map_err(|_| Error::bad("Could not connect to the IMAP server. Check host and port."))?;

    let stream: Box<dyn ImapStream> = if creds.use_tls {
        let connector = build_tls_connector()?;
        let server_name = ServerName::try_from(creds.host.clone())
            .map_err(|_| Error::bad("Invalid IMAP server hostname."))?;
        let tls = timeout(CONNECT_TIMEOUT, connector.connect(server_name, tcp))
            .await
            .map_err(|_| Error::bad("TLS handshake with the IMAP server timed out."))?
            .map_err(|_| Error::bad("TLS handshake with the IMAP server failed."))?;
        Box::new(tls)
    } else {
        #[cfg(test)]
        {
            Box::new(tcp)
        }
        #[cfg(not(test))]
        {
            return Err(Error::bad("IMAP connections must use TLS."));
        }
    };

    let mut session = Session {
        reader: BufReader::new(stream),
        next_tag: 1,
    };

    let greeting = session.read_line_bounded().await?;
    if !greeting.starts_with("* OK") && !greeting.starts_with("* PREAUTH") {
        return Err(Error::bad("Unexpected greeting from the IMAP server."));
    }

    let login_cmd = format!(
        "LOGIN {} {}",
        imap_quote(&creds.email),
        imap_quote(&creds.password)
    );
    session.command(&login_cmd).await.map_err(|_| {
        Error::bad(
            "IMAP login failed. For Gmail, use a 16-character Google App Password (not your regular Google password).",
        )
    })?;

    let verb = if writable { "SELECT" } else { "EXAMINE" };
    let open_cmd = format!("{verb} {}", imap_quote(&creds.mailbox));
    session.command(&open_cmd).await.map_err(|_| {
        Error::bad("Signed in, but could not open that mailbox folder. Try INBOX.")
    })?;

    Ok(session)
}

fn build_tls_connector() -> Result<TlsConnector> {
    let mut roots = RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let config = ClientConfig::builder_with_provider(Arc::new(
        rustls::crypto::ring::default_provider(),
    ))
    .with_safe_default_protocol_versions()
    .map_err(|_| Error::bad("Could not initialise TLS protocol versions."))?
    .with_root_certificates(roots)
    .with_no_client_auth();
    Ok(TlsConnector::from(Arc::new(config)))
}

struct ResponseChunk {
    line: String,
    literal: Option<Vec<u8>>,
}

impl Session {
    fn alloc_tag(&mut self) -> String {
        let tag = format!("A{:04}", self.next_tag);
        self.next_tag = self.next_tag.saturating_add(1);
        tag
    }

    async fn send_line(&mut self, line: &str) -> Result<()> {
        let payload = format!("{line}\r\n");
        timeout(IO_TIMEOUT, self.reader.get_mut().write_all(payload.as_bytes()))
            .await
            .map_err(|_| Error::bad("Timed out sending command to IMAP server."))?
            .map_err(|_| Error::bad("Lost connection to IMAP server."))?;
        timeout(IO_TIMEOUT, self.reader.get_mut().flush())
            .await
            .map_err(|_| Error::bad("Timed out flushing command to IMAP server."))?
            .map_err(|_| Error::bad("Lost connection to IMAP server."))?;
        Ok(())
    }

    async fn read_line_bounded(&mut self) -> Result<String> {
        let mut buf = Vec::new();
        let mut total = 0usize;
        loop {
            let chunk = timeout(IO_TIMEOUT, self.reader.fill_buf())
                .await
                .map_err(|_| Error::bad("Timed out waiting for IMAP server response."))?
                .map_err(|_| Error::bad("Connection dropped while reading from IMAP server."))?;
            if chunk.is_empty() {
                return Err(Error::bad("IMAP server closed the connection unexpectedly."));
            }
            if let Some(pos) = chunk.iter().position(|&b| b == b'\n') {
                let take = pos + 1;
                if total + take > MAX_LINE_BYTES {
                    return Err(Error::bad("IMAP response line exceeded safety limit."));
                }
                buf.extend_from_slice(&chunk[..take]);
                self.reader.consume(take);
                break;
            }
            let len = chunk.len();
            if total + len > MAX_LINE_BYTES {
                return Err(Error::bad("IMAP response line exceeded safety limit."));
            }
            buf.extend_from_slice(chunk);
            total += len;
            self.reader.consume(len);
        }
        while matches!(buf.last(), Some(b'\n' | b'\r')) {
            buf.pop();
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }

    async fn read_exact_bounded(&mut self, len: usize) -> Result<Vec<u8>> {
        if len > MAX_LITERAL_BYTES {
            return Err(Error::bad("IMAP message payload exceeded safety limit."));
        }
        let mut data = vec![0u8; len];
        timeout(IO_TIMEOUT, self.reader.read_exact(&mut data))
            .await
            .map_err(|_| Error::bad("Timed out reading IMAP message body."))?
            .map_err(|_| Error::bad("Connection dropped while reading IMAP message body."))?;
        Ok(data)
    }

    async fn command(&mut self, cmd: &str) -> Result<Vec<String>> {
        let chunks = self.command_with_literals(cmd).await?;
        Ok(chunks.into_iter().map(|c| c.line).collect())
    }

    async fn command_with_literals(&mut self, cmd: &str) -> Result<Vec<ResponseChunk>> {
        let tag = self.alloc_tag();
        self.send_line(&format!("{tag} {cmd}")).await?;

        let mut chunks = Vec::new();
        let ok_prefix = format!("{tag} OK");
        let no_prefix = format!("{tag} NO");
        let bad_prefix = format!("{tag} BAD");

        for _ in 0..MAX_COMMAND_LINES {
            let line = self.read_line_bounded().await?;
            if line.starts_with(&ok_prefix) {
                return Ok(chunks);
            }
            if line.starts_with(&no_prefix) || line.starts_with(&bad_prefix) {
                return Err(Error::bad("IMAP server rejected the request."));
            }
            let literal = if let Some(size) = trailing_literal_size(&line) {
                Some(self.read_exact_bounded(size).await?)
            } else {
                None
            };
            chunks.push(ResponseChunk { line, literal });
        }
        Err(Error::bad("IMAP server response exceeded safety limits."))
    }

    async fn logout(&mut self) {
        let _ = self.command("LOGOUT").await;
    }
}

fn validate_imap_string(value: &str, field: &'static str) -> Result<()> {
    if value.trim().is_empty() {
        return Err(Error::bad("Fill in all required email connection fields."));
    }
    if value.bytes().any(|b| b < 0x20 || b == 0x7f) {
        let _ = field;
        return Err(Error::bad("Email settings contain invalid control characters."));
    }
    Ok(())
}

fn imap_quote(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for ch in value.chars() {
        if ch == '\\' || ch == '"' {
            out.push('\\');
        }
        out.push(ch);
    }
    out.push('"');
    out
}

fn trailing_literal_size(line: &str) -> Option<usize> {
    let stripped = line.strip_suffix('}')?;
    let brace = stripped.rfind('{')?;
    let digits = &stripped[brace + 1..];
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    digits.parse::<usize>().ok()
}

fn format_imap_date(dt: DateTime<Utc>) -> String {
    const MONTHS: [&str; 12] = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    let month_idx = dt.format("%m").to_string().parse::<usize>().unwrap_or(1);
    let month = MONTHS.get(month_idx.saturating_sub(1)).copied().unwrap_or("Jan");
    format!("{}-{}-{}", dt.format("%d"), month, dt.format("%Y"))
}

fn parse_search_uids(lines: &[String]) -> Vec<u64> {
    let mut uids = Vec::new();
    for line in lines {
        if let Some(rest) = line.strip_prefix("* SEARCH") {
            for token in rest.split_whitespace() {
                if let Ok(uid) = token.parse::<u64>() {
                    uids.push(uid);
                }
            }
        }
    }
    uids
}

/// Finds the mailbox carrying the RFC 6154 `\Trash` special-use attribute (e.g. `[Gmail]/Bin` or `[Gmail]/Trash`).
fn parse_trash_mailbox(lines: &[String]) -> Option<String> {
    for line in lines {
        let Some(rest) = line.strip_prefix("* LIST (") else {
            continue;
        };
        let Some((attrs, after_attrs)) = rest.split_once(") ") else {
            continue;
        };
        if !attrs
            .split_whitespace()
            .any(|attr| attr.eq_ignore_ascii_case("\\Trash"))
        {
            continue;
        }
        // Format after attributes: `<delimiter> <mailbox>` where delimiter is `"/"` or `NIL`.
        let after_delim = if let Some(tail) = after_attrs.strip_prefix('"') {
            let Some((_, tail)) = tail.split_once("\" ") else {
                continue;
            };
            tail.trim()
        } else if let Some((_, tail)) = after_attrs.split_once(' ') {
            tail.trim()
        } else {
            continue;
        };
        let name = imap_unquote(after_delim);
        if !name.is_empty() && !name.bytes().any(|b| b < 0x20 || b == 0x7f) {
            return Some(name);
        }
    }
    None
}

fn imap_unquote(raw: &str) -> String {
    let trimmed = raw.trim();
    if let Some(inner) = trimmed.strip_prefix('"').and_then(|s| s.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(ch) = chars.next() {
            if ch == '\\'
                && let Some(next) = chars.next()
            {
                out.push(next);
            } else {
                out.push(ch);
            }
        }
        out
    } else {
        trimmed.to_owned()
    }
}

fn parse_fetch_response(uid: u64, chunks: &[ResponseChunk]) -> Option<FetchedMessage> {
    let mut header_bytes: Option<&[u8]> = None;
    let mut body_bytes: Option<&[u8]> = None;
    let mut received_at: Option<DateTime<Utc>> = None;

    for chunk in chunks {
        let upper = chunk.line.to_ascii_uppercase();
        if received_at.is_none()
            && let Some(date) = extract_internal_date(&chunk.line)
        {
            received_at = Some(date);
        }
        if let Some(lit) = chunk.literal.as_deref() {
            if upper.contains("HEADER.FIELDS") {
                header_bytes = Some(lit);
            } else if upper.contains("[TEXT]") {
                body_bytes = Some(lit);
            } else if header_bytes.is_none() {
                header_bytes = Some(lit);
            } else if body_bytes.is_none() {
                body_bytes = Some(lit);
            }
        }
    }

    let header_text = header_bytes
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let (from_raw, subject_raw) = parse_email_headers(&header_text);
    let from = decode_mime_header(&from_raw);
    let subject = decode_mime_header(&subject_raw);
    let raw_body = body_bytes
        .map(|b| String::from_utf8_lossy(b).into_owned())
        .unwrap_or_default();
    let body = extract_readable_body(&raw_body);
    let snippet = collapse_whitespace(&body, 220);

    if from.is_empty() && subject.is_empty() && body.is_empty() {
        return None;
    }

    Some(FetchedMessage {
        uid: format!("imap-{uid}"),
        from,
        subject,
        body,
        snippet,
        received_at: received_at.unwrap_or_else(Utc::now),
    })
}

fn extract_internal_date(line: &str) -> Option<DateTime<Utc>> {
    let upper = line.to_ascii_uppercase();
    let pos = upper.find("INTERNALDATE \"")?;
    let rest = &line[pos + 14..];
    let end = rest.find('"')?;
    let raw = &rest[..end];
    if let Ok(fixed) = DateTime::parse_from_str(raw, "%d-%b-%Y %H:%M:%S %z") {
        return Some(fixed.with_timezone(&Utc));
    }
    if let Ok(fixed) = DateTime::parse_from_str(raw.trim(), "%e-%b-%Y %H:%M:%S %z") {
        return Some(fixed.with_timezone(&Utc));
    }
    let naive_part = raw.split_whitespace().take(2).collect::<Vec<_>>().join(" ");
    NaiveDateTime::parse_from_str(&naive_part, "%d-%b-%Y %H:%M:%S")
        .ok()
        .map(|dt| Utc.from_utc_datetime(&dt))
}

fn parse_email_headers(raw: &str) -> (String, String) {
    let mut unfolded: Vec<String> = Vec::new();
    for line in raw.lines() {
        let trimmed_cr = line.trim_end_matches('\r');
        if (trimmed_cr.starts_with(' ') || trimmed_cr.starts_with('\t'))
            && let Some(last) = unfolded.last_mut()
        {
            last.push(' ');
            last.push_str(trimmed_cr.trim());
        } else if !trimmed_cr.is_empty() {
            unfolded.push(trimmed_cr.to_owned());
        }
    }
    let mut from = String::new();
    let mut subject = String::new();
    for line in unfolded {
        if let Some((name, val)) = line.split_once(':') {
            if name.eq_ignore_ascii_case("from") && from.is_empty() {
                from = val.trim().to_owned();
            } else if name.eq_ignore_ascii_case("subject") && subject.is_empty() {
                subject = val.trim().to_owned();
            }
        }
    }
    (from, subject)
}

/// Extracts readable text from a raw IMAP `BODY[TEXT]` payload (handling plain, HTML, multipart, QP, and Base64).
pub fn extract_readable_body(raw: &str) -> String {
    let mut plain = String::new();
    let mut html = String::new();

    if let Some(boundary) = find_first_boundary(raw) {
        for part in raw.split(&boundary).skip(1) {
            if part.starts_with("--") {
                break;
            }
            let (part_headers, part_body) = split_headers_body(part);
            let content_type = find_header(part_headers, "content-type").to_ascii_lowercase();
            let encoding = find_header(part_headers, "content-transfer-encoding").to_ascii_lowercase();
            if content_type.contains("multipart/") {
                let nested = extract_readable_body(part_body);
                if plain.is_empty() && !nested.is_empty() {
                    plain.push_str(&nested);
                }
                continue;
            }
            let decoded = decode_transfer_body(part_body, &encoding);
            if content_type.contains("text/plain") {
                if !plain.is_empty() {
                    plain.push('\n');
                }
                plain.push_str(&decoded);
            } else if content_type.contains("text/html") {
                if !html.is_empty() {
                    html.push('\n');
                }
                html.push_str(&decoded);
            }
        }
    }

    let html_text = if !html.trim().is_empty() {
        strip_html(&html)
    } else {
        String::new()
    };
    let plain_trimmed = plain.trim();
    let html_trimmed = html_text.trim();
    let chosen = if !plain_trimmed.is_empty() && !html_trimmed.is_empty() {
        // Many bookmaker newsletters put only a stub in text/plain and all promo cards in text/html.
        if html_trimmed.len() > plain_trimmed.len()
            && (plain_trimmed.len() < 240
                || html_trimmed.len() > plain_trimmed.len().saturating_mul(3) / 2)
        {
            html_text
        } else {
            plain
        }
    } else if !plain_trimmed.is_empty() {
        plain
    } else if !html_trimmed.is_empty() {
        html_text
    } else {
        let unescaped = if raw.contains("=C2=A3") || raw.contains("=\r\n") || raw.contains("=3D") {
            String::from_utf8_lossy(&decode_quoted_printable(raw, false)).into_owned()
        } else {
            raw.to_owned()
        };
        if unescaped.contains("<html")
            || unescaped.contains("<body")
            || unescaped.contains("<div")
            || unescaped.contains("<p>")
            || unescaped.contains("<table")
        {
            strip_html(&unescaped)
        } else {
            unescaped
        }
    };
    normalise_body_lines(&chosen, 96_000)
}

fn find_first_boundary(raw: &str) -> Option<String> {
    for line in raw.lines().take(20) {
        let trimmed = line.trim();
        if trimmed.starts_with("--") && trimmed.len() >= 6 && trimmed.len() <= 100 && !trimmed.ends_with("--") {
            return Some(trimmed.to_owned());
        }
    }
    None
}

fn split_headers_body(part: &str) -> (&str, &str) {
    let trimmed = part.trim_start_matches(['\r', '\n']);
    if let Some(idx) = trimmed.find("\r\n\r\n") {
        (&trimmed[..idx], &trimmed[idx + 4..])
    } else if let Some(idx) = trimmed.find("\n\n") {
        (&trimmed[..idx], &trimmed[idx + 2..])
    } else {
        ("", trimmed)
    }
}

fn find_header(headers: &str, name: &str) -> String {
    for line in headers.lines() {
        if let Some((k, v)) = line.split_once(':')
            && k.trim().eq_ignore_ascii_case(name)
        {
            return v.trim().to_owned();
        }
    }
    String::new()
}

fn decode_transfer_body(body: &str, encoding: &str) -> String {
    if encoding.contains("base64") {
        if let Some(bytes) = base64_decode(body) {
            return String::from_utf8_lossy(&bytes).into_owned();
        }
    } else if encoding.contains("quoted-printable") {
        return String::from_utf8_lossy(&decode_quoted_printable(body, false)).into_owned();
    }
    body.to_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_imap_dates_search_uids_and_multipart_bodies() {
        let dt = Utc.with_ymd_and_hms(2026, 12, 17, 10, 0, 0).unwrap();
        assert_eq!(format_imap_date(dt), "17-Dec-2026");

        let uids = parse_search_uids(&["* SEARCH 12 45 99".into()]);
        assert_eq!(uids, vec![12, 45, 99]);

        let raw = "--abc123\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: quoted-printable\r\n\r\nBet =C2=A310 get =C2=A35 Free Bet!\r\n--abc123\r\nContent-Type: text/html\r\n\r\n<p>HTML copy</p>\r\n--abc123--";
        assert_eq!(extract_readable_body(raw), "Bet £10 get £5 Free Bet!");

        assert_eq!(trailing_literal_size("* 1 FETCH (BODY[TEXT] {42}"), Some(42));
        assert!(extract_internal_date("* 1 FETCH (INTERNALDATE \"17-Dec-2026 14:30:00 +0000\" UID 1)").is_some());

        let uk_gmail = vec![
            "* LIST (\\HasNoChildren) \"/\" \"INBOX\"".into(),
            "* LIST (\\HasNoChildren \\Trash) \"/\" \"[Gmail]/Bin\"".into(),
        ];
        assert_eq!(parse_trash_mailbox(&uk_gmail).as_deref(), Some("[Gmail]/Bin"));

        let simple = vec!["* LIST (\\Trash) \"/\" Trash".into()];
        assert_eq!(parse_trash_mailbox(&simple).as_deref(), Some("Trash"));

        // Stub text/plain should fall back to richer text/html so lower offers are preserved.
        let stub_plain_rich_html = "--b1\r\nContent-Type: text/plain\r\n\r\nView this email in your browser.\r\n--b1\r\nContent-Type: text/html\r\n\r\n<div><h2>Offer 1</h2><p>Bet &pound;10 get &pound;5 Free Bet</p></div><div><h2>Offer 2</h2><p>Place &pound;20 acca get &pound;10 Free Bet</p></div>\r\n--b1--";
        let extracted = extract_readable_body(stub_plain_rich_html);
        assert!(extracted.contains("Offer 1"));
        assert!(extracted.contains("Offer 2"));
        assert!(extracted.contains("£20 acca"));
    }
}
