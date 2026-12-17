//! ============================================================================
//! Module:      crate::gmail::encoding
//! Purpose:     Bounded Base64url encoding/decoding and URL percent-encoding.
//! Details:     Zero-dependency RFC 4648 URL-safe Base64 for PKCE S256
//!              challenges and Gmail MIME payloads, plus RFC 3986 query encoding.
//! ============================================================================

/// Maximum decoded payload size accepted from a single Gmail MIME body (256 KiB).
const MAX_DECODED_BYTES: usize = 256 * 1024;

const B64URL_ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

/// Encodes `input` into unpadded URL-safe Base64 (RFC 4648 §5).
pub fn base64url_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity((input.len() * 4).div_ceil(3));
    let mut i = 0usize;
    while i < input.len() {
        let b0 = input[i];
        let b1 = input.get(i + 1).copied();
        let b2 = input.get(i + 2).copied();

        let n0 = usize::from(b0 >> 2);
        let n1 = usize::from(((b0 & 0x03) << 4) | (b1.unwrap_or(0) >> 4));
        out.push(char::from(B64URL_ALPHABET[n0]));
        out.push(char::from(B64URL_ALPHABET[n1]));

        if let Some(v1) = b1 {
            let n2 = usize::from(((v1 & 0x0f) << 2) | (b2.unwrap_or(0) >> 6));
            out.push(char::from(B64URL_ALPHABET[n2]));
        }
        if let Some(v2) = b2 {
            let n3 = usize::from(v2 & 0x3f);
            out.push(char::from(B64URL_ALPHABET[n3]));
        }
        i += 3;
    }
    out
}

/// Decodes standard or URL-safe Base64 into bytes, capped at `MAX_DECODED_BYTES`.
pub fn base64url_decode(input: &str) -> Option<Vec<u8>> {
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

/// Percent-encodes a string for URL query parameters (RFC 3986 unreserved characters kept raw).
pub fn url_encode(input: &str) -> String {
    let mut out = String::with_capacity(input.len() + 16);
    for byte in input.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.' | b'~') {
            out.push(char::from(byte));
        } else {
            out.push('%');
            let hi = HEX[(byte >> 4) as usize];
            let lo = HEX[(byte & 0x0f) as usize];
            out.push(char::from(hi));
            out.push(char::from(lo));
        }
    }
    out
}

const HEX: &[u8; 16] = b"0123456789ABCDEF";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encodes_and_decodes_base64url_roundtrip() {
        let samples: &[&[u8]] = &[b"", b"f", b"fo", b"foo", b"Bet \xc2\xa310 get \xc2\xa35 free bet!"];
        for sample in samples {
            let encoded = base64url_encode(sample);
            assert!(!encoded.contains('='));
            assert!(!encoded.contains('+'));
            assert!(!encoded.contains('/'));
            let decoded = base64url_decode(&encoded).unwrap();
            assert_eq!(decoded.as_slice(), *sample);
        }
    }

    #[test]
    fn encodes_url_query_parameters() {
        assert_eq!(
            url_encode("https://example.com/api/gmail/callback?a=1 2"),
            "https%3A%2F%2Fexample.com%2Fapi%2Fgmail%2Fcallback%3Fa%3D1%202"
        );
    }
}
