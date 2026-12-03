// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Outgoing mail, stage 1: build a message, hand it to the machine's own mail system over
//! SMTP on the loopback, and fill a text template.
//!
//! std only.  No TLS (the local MTA does that), no exec of a program, no AUTH, no attachments,
//! no logging: nothing in this crate writes a message body anywhere but to the loopback socket.

pub mod address;
pub mod encode;
pub mod message;
pub mod smtp;
pub mod template;

pub use address::Address;
pub use message::{Built, Message};
pub use smtp::{send, Delivery, Refused, SmtpConfig, SmtpError, Stage};
pub use template::{render, Rendered, TemplateError};

use std::fmt;

/// A message could not be built.  Every variant is a permanent refusal of the input.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    /// The address failed the syntax check.
    InvalidAddress { input: String, reason: &'static str },
    /// A CR or LF in a header value.  Refused, never stripped.
    HeaderInjection { field: &'static str },
    /// A header value with another control character, or too long.
    InvalidHeader { field: &'static str, reason: &'static str },
    /// The body holds something that cannot be sent (a NUL byte).
    InvalidBody(&'static str),
    NoRecipients,
    TooManyRecipients { limit: usize },
    /// The finished message is larger than the size limit passed in.
    TooLarge { size: usize, limit: usize },
}

impl fmt::Display for MailError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            MailError::InvalidAddress { input, reason } => {
                write!(f, "invalid address {:?}: {}", input, reason)
            }
            MailError::HeaderInjection { field } => {
                write!(f, "the {} holds a line break; refused", field)
            }
            MailError::InvalidHeader { field, reason } => write!(f, "the {}: {}", field, reason),
            MailError::InvalidBody(r) => write!(f, "the body cannot be sent: {}", r),
            MailError::NoRecipients => write!(f, "the message has no recipient"),
            MailError::TooManyRecipients { limit } => {
                write!(f, "more than {} recipients", limit)
            }
            MailError::TooLarge { size, limit } => {
                write!(f, "the message is {} bytes; the limit is {}", size, limit)
            }
        }
    }
}

impl std::error::Error for MailError {}
