//! ============================================================================
//! Module:      crate::gmail::encoding
//! Purpose:     Bounded Base64, quoted-printable, and RFC 2047 header decoding.
//! Details:     Zero-dependency decoders used by the IMAP client to turn raw
//!              MIME headers and message bodies into readable UTF-8 text.
//! ============================================================================

/// Maximum decoded payload size accepted from a single MIME body (256 KiB).
const MAX_DECODED_BYTES: usize = 256 * 1024;

/// Decodes standard or URL-safe Base64 into bytes, capped at `MAX_DECODED_BYTES`.
pub fn base64_decode(input: &str) -> Option<Vec<u8>> {
    let mut vals = Vec::with_capacity(input.len().min(MAX_DECODED_BYTES * 4 / 3 + 4));
    for byte in input.bytes() {
        if byte.is_ascii_whitespace() || byte == b'=' {
            continue;
        }
        let val = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'-' | b'+' => 62,
            b'_' | b'/' => 63,
            _ => return None,
        };
        vals.push(val);
        if vals.len() > MAX_DECODED_BYTES * 4 / 3 + 4 {
            break;
        }
    }
    let mut out = Vec::with_capacity((vals.len() * 3) / 4);
    let mut i = 0usize;
    while i + 1 < vals.len() && out.len() < MAX_DECODED_BYTES {
        let v0 = vals[i];
        let v1 = vals[i + 1];
        out.push((v0 << 2) | (v1 >> 4));
        if i + 2 < vals.len() && out.len() < MAX_DECODED_BYTES {
            let v2 = vals[i + 2];
            out.push((v1 << 4) | (v2 >> 2));
            if i + 3 < vals.len() && out.len() < MAX_DECODED_BYTES {
                let v3 = vals[i + 3];
                out.push((v2 << 6) | v3);
            }
        }
        i += 4;
    }
    Some(out)
}

/// Decodes MIME quoted-printable text (or RFC 2047 Q-encoding when `header_mode` is true).
pub fn decode_quoted_printable(input: &str, header_mode: bool) -> Vec<u8> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len().min(MAX_DECODED_BYTES));
    let mut i = 0usize;
    while i < bytes.len() && out.len() < MAX_DECODED_BYTES {
        if header_mode && bytes[i] == b'_' {
            out.push(b' ');
            i += 1;
            continue;
        }
        if bytes[i] == b'=' {
            if i + 2 < bytes.len() && bytes[i + 1] == b'\r' && bytes[i + 2] == b'\n' {
                i += 3;
                continue;
            }
            if i + 1 < bytes.len() && bytes[i + 1] == b'\n' {
                i += 2;
                continue;
            }
            if i + 2 < bytes.len()
                && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
            {
                out.push((hi << 4) | lo);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

/// Decodes RFC 2047 encoded-words (`=?charset?B?...?=` and `=?charset?Q?...?=`) inside a header value.
pub fn decode_mime_header(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut rest = input;
    while let Some(start) = rest.find("=?") {
        let prefix = &rest[..start];
        // RFC 2047 §6.2: whitespace solely between adjacent encoded-words is ignored.
        if !(out.ends_with(|_: char| true) && prefix.chars().all(char::is_whitespace) && start > 0 && !out.is_empty()) {
            out.push_str(prefix);
        }
        let after_start = &rest[start + 2..];
        if let Some((decoded, consumed)) = parse_encoded_word(after_start) {
            out.push_str(&decoded);
            rest = &after_start[consumed..];
        } else {
            out.push_str("=?");
            rest = after_start;
        }
    }
    out.push_str(rest);
    out.trim().to_owned()
}

fn parse_encoded_word(after_start: &str) -> Option<(String, usize)> {
    let q1 = after_start.find('?')?;
    let rest1 = &after_start[q1 + 1..];
    let q2 = rest1.find('?')?;
    let encoding = &rest1[..q2];
    let rest2 = &rest1[q2 + 1..];
    let end = rest2.find("?=")?;
    let payload = &rest2[..end];
    let consumed = q1 + 1 + q2 + 1 + end + 2;

    let bytes = if encoding.eq_ignore_ascii_case("B") {
        base64_decode(payload)?
    } else if encoding.eq_ignore_ascii_case("Q") {
        decode_quoted_printable(payload, true)
    } else {
        return None;
    };
    Some((String::from_utf8_lossy(&bytes).into_owned(), consumed))
}

fn hex_val(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_base64_and_quoted_printable_headers() {
        assert_eq!(
            decode_mime_header("=?UTF-8?Q?Weekend_=C2=A35_Free_Bet?= Offer"),
            "Weekend £5 Free Bet Offer"
        );
        assert_eq!(
            decode_mime_header("=?UTF-8?B?QmV0IMKjMTAgZ2V0IMKjNQ==?="),
            "Bet £10 get £5"
        );
        assert_eq!(
            String::from_utf8(decode_quoted_printable("Bet =C2=A310=\r\n get =C2=A35", false)).unwrap(),
            "Bet £10 get £5"
        );
    }
}
