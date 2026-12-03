// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Building the message: headers, MIME structure, encodings.  Output is CRLF throughout.

use crate::address::{check_text, Address};
use crate::encode::{base64_wrapped, encoded_words, qp_encode};
use crate::MailError;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::{BuildHasher, Hasher};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

/// The most recipients (To, Cc and Bcc together) one message may have.
pub const MAX_RECIPIENTS: usize = limits::MAIL_RECIPIENTS;

/// What to send.  `build` turns it into wire bytes.
#[derive(Clone)]
pub struct Message {
    pub from: Address,
    pub to: Vec<Address>,
    pub cc: Vec<Address>,
    /// Receive the message, appear in no header.
    pub bcc: Vec<Address>,
    pub subject: String,
    pub text: String,
    /// A minimal HTML alternative (make it with `template::render`); sent as multipart/alternative.
    pub html: Option<String>,
    /// Defaults to now.
    pub date: Option<SystemTime>,
    /// A `local@domain` (no angle brackets); defaults to a generated one on the From domain.
    pub message_id: Option<String>,
}

// The body is never printed, not even by a stray `{:?}`.
impl fmt::Debug for Message {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Message")
            .field("from", &self.from.addr())
            .field("recipients", &(self.to.len() + self.cc.len() + self.bcc.len()))
            .field("text_bytes", &self.text.len())
            .field("html", &self.html.is_some())
            .finish()
    }
}

impl Message {
    pub fn new(from: Address, subject: &str, text: &str) -> Message {
        Message {
            from,
            to: vec![],
            cc: vec![],
            bcc: vec![],
            subject: subject.to_string(),
            text: text.to_string(),
            html: None,
            date: None,
            message_id: None,
        }
    }
    pub fn to(mut self, a: Address) -> Message {
        self.to.push(a);
        self
    }
    pub fn cc(mut self, a: Address) -> Message {
        self.cc.push(a);
        self
    }
    pub fn bcc(mut self, a: Address) -> Message {
        self.bcc.push(a);
        self
    }
    pub fn html(mut self, html: &str) -> Message {
        self.html = Some(html.to_string());
        self
    }

    /// Build the wire message.  `max_size` is the largest finished message in bytes (a setting).
    pub fn build(&self, max_size: usize) -> Result<Built, MailError> {
        // Header values first: a CR or LF anywhere is refused.
        check_text("subject", &self.subject, limits::MAIL_SUBJECT_CHARS)?;
        let mut recipients: Vec<String> = Vec::new();
        for a in self.to.iter().chain(self.cc.iter()).chain(self.bcc.iter()) {
            let s = a.addr();
            if !recipients.iter().any(|r| r.eq_ignore_ascii_case(&s)) {
                recipients.push(s);
            }
        }
        if recipients.is_empty() {
            return Err(MailError::NoRecipients);
        }
        if recipients.len() > MAX_RECIPIENTS {
            return Err(MailError::TooManyRecipients { limit: MAX_RECIPIENTS });
        }
        let message_id = match &self.message_id {
            Some(m) => Address::parse(m)?.addr(),
            None => format!("{}@{}", unique_token(), self.from.domain()),
        };
        // Encoding only grows the body, so a body over the limit is refused before the work.
        let raw = self.text.len() + self.html.as_ref().map_or(0, |h| h.len());
        if raw > max_size {
            return Err(MailError::TooLarge { size: raw, limit: max_size });
        }

        let date = http_date(
            self.date
                .unwrap_or_else(SystemTime::now)
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs())
                .unwrap_or(0),
        );

        let mut head = String::new();
        head.push_str(&format!("From: {}\r\n", mailbox(&self.from)));
        if !self.to.is_empty() {
            head.push_str(&format!("To: {}\r\n", mailbox_list(&self.to)));
        }
        if !self.cc.is_empty() {
            head.push_str(&format!("Cc: {}\r\n", mailbox_list(&self.cc)));
        }
        head.push_str(&format!("Subject: {}\r\n", subject_value(&self.subject)));
        head.push_str(&format!("Date: {}\r\n", date));
        head.push_str(&format!("Message-ID: <{}>\r\n", message_id));
        head.push_str("MIME-Version: 1.0\r\n");

        let text_body = normalize_body(&self.text)?;
        let (text_cte, text_enc) = encode_body(&text_body);

        let mut bytes: Vec<u8> = Vec::new();
        match &self.html {
            None => {
                head.push_str("Content-Type: text/plain; charset=utf-8\r\n");
                head.push_str(&format!("Content-Transfer-Encoding: {}\r\n\r\n", text_cte));
                bytes.extend_from_slice(head.as_bytes());
                bytes.extend_from_slice(&text_enc);
            }
            Some(html) => {
                let html_body = normalize_body(html)?;
                let (html_cte, html_enc) = encode_body(&html_body);
                let mut boundary;
                loop {
                    boundary = format!("=_wmv_{}", unique_token());
                    let b = boundary.as_bytes();
                    if !contains(&text_enc, b) && !contains(&html_enc, b) {
                        break;
                    }
                }
                head.push_str(&format!(
                    "Content-Type: multipart/alternative;\r\n boundary=\"{}\"\r\n\r\n",
                    boundary
                ));
                bytes.extend_from_slice(head.as_bytes());
                bytes.extend_from_slice(
                    format!(
                        "--{}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Transfer-Encoding: {}\r\n\r\n",
                        boundary, text_cte
                    )
                    .as_bytes(),
                );
                bytes.extend_from_slice(&text_enc);
                bytes.extend_from_slice(
                    format!(
                        "--{}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Transfer-Encoding: {}\r\n\r\n",
                        boundary, html_cte
                    )
                    .as_bytes(),
                );
                bytes.extend_from_slice(&html_enc);
                bytes.extend_from_slice(format!("--{}--\r\n", boundary).as_bytes());
            }
        }
        if bytes.len() > max_size {
            return Err(MailError::TooLarge { size: bytes.len(), limit: max_size });
        }
        Ok(Built { bytes, envelope_from: self.from.addr(), recipients, message_id })
    }
}

/// A finished message.  Its fields are private: the envelope addresses can only have come through
/// the address check, so no SMTP command can be forged from them.  Its `Debug` shows sizes only.
#[derive(Clone)]
pub struct Built {
    bytes: Vec<u8>,
    envelope_from: String,
    recipients: Vec<String>,
    message_id: String,
}

impl Built {
    /// The message as it goes into DATA (CRLF lines, not dot-stuffed).
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }
    pub fn envelope_from(&self) -> &str {
        &self.envelope_from
    }
    /// To, Cc and Bcc together, without duplicates.
    pub fn recipients(&self) -> &[String] {
        &self.recipients
    }
    /// The Message-ID without angle brackets.
    pub fn message_id(&self) -> &str {
        &self.message_id
    }
}

impl fmt::Debug for Built {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Built")
            .field("bytes", &self.bytes.len())
            .field("recipients", &self.recipients.len())
            .field("message_id", &self.message_id)
            .finish()
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && hay.windows(needle.len()).any(|w| w == needle)
}

// ---------------------------------------------------------------- headers

fn mailbox(a: &Address) -> String {
    let addr = a.addr();
    let name = match a.name() {
        None => return addr,
        Some(n) => n,
    };
    if name.is_ascii() && name.len() <= 60 {
        let plain = name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == ' ' || "!#$%&'*+/=?^_`{|}~-".contains(c))
            && !name.starts_with(' ')
            && !name.ends_with(' ')
            && !name.contains("  ");
        if plain {
            return format!("{} <{}>", name, addr);
        }
        let mut q = String::from("\"");
        for c in name.chars() {
            if c == '"' || c == '\\' {
                q.push('\\');
            }
            q.push(c);
        }
        q.push('"');
        return format!("{} <{}>", q, addr);
    }
    format!("{} <{}>", encoded_words(name).join("\r\n "), addr)
}

fn mailbox_list(list: &[Address]) -> String {
    list.iter().map(mailbox).collect::<Vec<_>>().join(",\r\n ")
}

fn subject_value(s: &str) -> String {
    if s.is_empty() {
        return String::new();
    }
    let foldable = s.is_ascii()
        && !s.starts_with(' ')
        && !s.ends_with(' ')
        && !s.contains("  ")
        && s.split(' ').all(|w| w.len() <= 60);
    if foldable {
        let mut out = String::new();
        let mut line_len = 9; // "Subject: "
        for (i, w) in s.split(' ').enumerate() {
            if i > 0 {
                if line_len + 1 + w.len() > 76 {
                    out.push_str("\r\n ");
                    line_len = 1;
                } else {
                    out.push(' ');
                    line_len += 1;
                }
            }
            out.push_str(w);
            line_len += w.len();
        }
        out
    } else {
        encoded_words(s).join("\r\n ")
    }
}

// ---------------------------------------------------------------- bodies

/// Every line end becomes CRLF; the body ends with one (unless empty).  A NUL is refused.
fn normalize_body(s: &str) -> Result<Vec<u8>, MailError> {
    let mut out = Vec::with_capacity(s.len() + 8);
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            0 => return Err(MailError::InvalidBody("a NUL character")),
            b'\r' => {
                out.extend_from_slice(b"\r\n");
                if b.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            b'\n' => out.extend_from_slice(b"\r\n"),
            c => out.push(c),
        }
        i += 1;
    }
    if !out.is_empty() && !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    Ok(out)
}

/// 7bit when plain ASCII with short lines; quoted-printable when mostly ASCII; base64 otherwise.
fn encode_body(body: &[u8]) -> (&'static str, Vec<u8>) {
    let mut odd = 0usize;
    let mut line = 0usize;
    let mut longest = 0usize;
    for &b in body {
        if b == b'\r' || b == b'\n' {
            line = 0;
            continue;
        }
        line += 1;
        longest = longest.max(line);
        if !(b == b'\t' || (32..=126).contains(&b)) {
            odd += 1;
        }
    }
    if odd == 0 && longest <= 78 {
        return ("7bit", body.to_vec());
    }
    if odd * 3 > body.len() {
        ("base64", base64_wrapped(body).into_bytes())
    } else {
        ("quoted-printable", qp_encode(body).into_bytes())
    }
}

// ---------------------------------------------------------------- date and ids

pub(crate) fn http_date(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let mut y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    if m <= 2 {
        y += 1;
    }
    const WD: [&str; 7] = ["Sun", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat"];
    const MO: [&str; 12] =
        ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!(
        "{}, {} {} {} {:02}:{:02}:{:02} +0000",
        WD[((days + 4) % 7) as usize],
        d,
        MO[(m - 1) as usize],
        y,
        rem / 3600,
        (rem % 3600) / 60,
        rem % 60
    )
}

static COUNTER: AtomicU64 = AtomicU64::new(0);

fn random_u64() -> u64 {
    let mut h = RandomState::new().build_hasher();
    h.write_u64(COUNTER.fetch_add(1, Ordering::Relaxed));
    h.write_u128(SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
    h.write_u32(std::process::id());
    h.finish()
}

/// Letters and digits and dots only: safe in a Message-ID local part and in a boundary.
fn unique_token() -> String {
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    format!("{:x}.{:016x}{:016x}", secs, random_u64(), random_u64())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn date_is_rfc5322() {
        assert_eq!(http_date(1_700_000_000), "Tue, 14 Nov 2023 22:13:20 +0000");
        assert_eq!(http_date(0), "Thu, 1 Jan 1970 00:00:00 +0000");
        assert_eq!(http_date(1_709_164_800), "Thu, 29 Feb 2024 00:00:00 +0000");
    }

    #[test]
    fn body_line_ends_are_crlf() {
        assert_eq!(normalize_body("a\nb\rc\r\nd").unwrap(), b"a\r\nb\r\nc\r\nd\r\n");
        assert!(normalize_body("a\0b").is_err());
    }
}
