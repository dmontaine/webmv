// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Addresses and the header-value check.
//!
//! The syntax accepted is deliberately the plain, safe subset of RFC 5321 / 5322: a local part of
//! dot-separated atoms (no quoted local parts, no comments), up to 64 bytes, and an ASCII domain of
//! letter-digit-hyphen labels.  Internationalized domain names are REFUSED, not punycoded: a correct
//! conversion needs UTS 46 mapping tables that std does not have, and a wrong one would send mail
//! to the wrong place.  The caller gives the `xn--` form.  A non-ASCII local part is refused too
//! (it would need SMTPUTF8, which the loopback MTA need not offer).

use crate::MailError;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Address {
    name: Option<String>,
    local: String,
    domain: String,
}

fn bad(input: &str, reason: &'static str) -> MailError {
    let shown: String = input.chars().take(100).collect();
    MailError::InvalidAddress { input: shown, reason }
}

fn is_atext(c: char) -> bool {
    c.is_ascii_alphanumeric() || "!#$%&'*+/=?^_`{|}~-".contains(c)
}

/// Refuse a CR or LF (HeaderInjection) or any other control character, and a value that is too long.
pub(crate) fn check_text(field: &'static str, s: &str, max_chars: usize) -> Result<(), MailError> {
    let mut n = 0usize;
    for c in s.chars() {
        if c == '\r' || c == '\n' {
            return Err(MailError::HeaderInjection { field });
        }
        if c.is_control() || c == '\u{2028}' || c == '\u{2029}' {
            return Err(MailError::InvalidHeader { field, reason: "holds a control character" });
        }
        n += 1;
    }
    if n > max_chars {
        return Err(MailError::InvalidHeader { field, reason: "is too long" });
    }
    Ok(())
}

impl Address {
    /// A bare `local@domain`.
    pub fn parse(addr: &str) -> Result<Address, MailError> {
        Address::new(None, addr)
    }

    /// `local@domain` with an optional display name (any UTF-8; an empty name means none).
    pub fn new(name: Option<&str>, addr: &str) -> Result<Address, MailError> {
        if addr.contains('\r') || addr.contains('\n') {
            return Err(MailError::HeaderInjection { field: "address" });
        }
        let (local, domain) = addr.rsplit_once('@').ok_or_else(|| bad(addr, "no @"))?;
        check_local(addr, local)?;
        check_domain(addr, domain)?;
        let name = match name {
            Some(n) if !n.is_empty() => {
                check_text("display name", n, limits::MAIL_DISPLAY_NAME_CHARS)?;
                Some(n.to_string())
            }
            _ => None,
        };
        Ok(Address { name, local: local.to_string(), domain: domain.to_string() })
    }

    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }
    pub fn local(&self) -> &str {
        &self.local
    }
    pub fn domain(&self) -> &str {
        &self.domain
    }
    /// The bare `local@domain`.
    pub fn addr(&self) -> String {
        format!("{}@{}", self.local, self.domain)
    }
}

fn check_local(whole: &str, local: &str) -> Result<(), MailError> {
    if local.is_empty() {
        return Err(bad(whole, "empty local part"));
    }
    if !local.is_ascii() {
        return Err(bad(whole, "a non-ASCII local part is not supported"));
    }
    if local.len() > limits::MAIL_LOCAL_BYTES {
        return Err(bad(whole, "local part longer than 64 bytes"));
    }
    for atom in local.split('.') {
        if atom.is_empty() {
            return Err(bad(whole, "empty dot-separated part in the local part"));
        }
        if !atom.chars().all(is_atext) {
            return Err(bad(whole, "a character not allowed in the local part"));
        }
    }
    Ok(())
}

fn check_domain(whole: &str, domain: &str) -> Result<(), MailError> {
    if domain.is_empty() {
        return Err(bad(whole, "empty domain"));
    }
    if !domain.is_ascii() {
        return Err(bad(
            whole,
            "an internationalized domain is refused; give its xn-- (punycode) form",
        ));
    }
    if domain.len() > limits::MAIL_DOMAIN_BYTES {
        return Err(bad(whole, "domain longer than 253 bytes"));
    }
    let mut last = "";
    for label in domain.split('.') {
        if label.is_empty() || label.len() > limits::MAIL_LABEL_BYTES {
            return Err(bad(whole, "a domain label is empty or longer than 63 bytes"));
        }
        if label.starts_with('-') || label.ends_with('-') {
            return Err(bad(whole, "a domain label starts or ends with a hyphen"));
        }
        if !label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
            return Err(bad(whole, "a character not allowed in the domain"));
        }
        last = label;
    }
    if last.chars().all(|c| c.is_ascii_digit()) {
        return Err(bad(whole, "the last domain label is all digits (an address literal is not accepted)"));
    }
    Ok(())
}
