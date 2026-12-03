// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Transfer encodings: base64, quoted-printable, and RFC 2047 encoded-words.

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Base64 with padding, no line breaks.
pub fn base64_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity((data.len() + 2) / 3 * 4);
    for ch in data.chunks(3) {
        let b0 = ch[0] as u32;
        let b1 = *ch.get(1).unwrap_or(&0) as u32;
        let b2 = *ch.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(B64[((n >> 18) & 63) as usize] as char);
        out.push(B64[((n >> 12) & 63) as usize] as char);
        if ch.len() > 1 {
            out.push(B64[((n >> 6) & 63) as usize] as char);
        } else {
            out.push('=');
        }
        if ch.len() > 2 {
            out.push(B64[(n & 63) as usize] as char);
        } else {
            out.push('=');
        }
    }
    out
}

/// Base64 in lines of 76 characters, each ended by CRLF.
pub fn base64_wrapped(data: &[u8]) -> String {
    let s = base64_encode(data);
    let mut out = String::with_capacity(s.len() + s.len() / 76 * 2 + 2);
    for chunk in s.as_bytes().chunks(76) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or(""));
        out.push_str("\r\n");
    }
    out
}

fn find_crlf(d: &[u8]) -> Option<usize> {
    d.windows(2).position(|w| w == b"\r\n")
}

/// Quoted-printable.  `data` has CRLF line ends (a final line without one gets one).  Output lines
/// are at most 76 characters including the soft-break `=`; a space or tab before a line end is
/// encoded so no transport can trim it.
pub fn qp_encode(data: &[u8]) -> String {
    let mut out = String::with_capacity(data.len() + data.len() / 4 + 8);
    let mut rest = data;
    while !rest.is_empty() {
        let (line, next) = match find_crlf(rest) {
            Some(p) => (&rest[..p], &rest[p + 2..]),
            None => (rest, &rest[rest.len()..]),
        };
        qp_line(line, &mut out);
        out.push_str("\r\n");
        rest = next;
    }
    out
}

fn qp_line(line: &[u8], out: &mut String) {
    let mut cur = 0usize;
    for (i, &b) in line.iter().enumerate() {
        let last = i + 1 == line.len();
        let tok: String = if (33..=126).contains(&b) && b != b'=' {
            (b as char).to_string()
        } else if (b == b' ' || b == b'\t') && !last {
            (b as char).to_string()
        } else {
            format!("={:02X}", b)
        };
        let n = tok.len();
        if cur + n > 75 && !(last && cur + n <= 76) {
            out.push_str("=\r\n");
            cur = 0;
        }
        out.push_str(&tok);
        cur += n;
    }
}

/// RFC 2047 encoded-words (`=?UTF-8?B?...?=`) for `s`, each at most 52 characters (room for a following ` <address>` on a 78-column line), split on
/// character boundaries.  The caller joins them with CRLF + space.  `s` must not be empty.
pub fn encoded_words(s: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut cur = String::new();
    for c in s.chars() {
        if cur.len() + c.len_utf8() > 30 {
            words.push(word(&cur));
            cur.clear();
        }
        cur.push(c);
    }
    if !cur.is_empty() {
        words.push(word(&cur));
    }
    words
}

fn word(s: &str) -> String {
    format!("=?UTF-8?B?{}?=", base64_encode(s.as_bytes()))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn base64_vectors() {
        assert_eq!(base64_encode(b""), "");
        assert_eq!(base64_encode(b"f"), "Zg==");
        assert_eq!(base64_encode(b"fo"), "Zm8=");
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
    }

    #[test]
    fn qp_basics() {
        assert_eq!(qp_encode(b"a=b\r\n"), "a=3Db\r\n");
        assert_eq!(qp_encode(b"x \r\n"), "x=20\r\n");
        assert_eq!(qp_encode("é\r\n".as_bytes()), "=C3=A9\r\n");
        let long = "a".repeat(200) + "\r\n";
        for l in qp_encode(long.as_bytes()).split("\r\n") {
            assert!(l.len() <= 76);
        }
    }

    #[test]
    fn words_are_short_and_whole() {
        let ws = encoded_words(&"é".repeat(100));
        assert!(ws.len() > 1);
        assert!(ws.iter().all(|w| w.len() <= 60));
    }
}
