// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! A small SMTP client that talks ONLY to a loopback address.
//!
//! The loopback rule: the host must be an IP literal that is loopback (127.0.0.0/8 or `::1`), or a
//! name that resolves, every address of it, to loopback.  Anything else is refused before a socket
//! is opened, and the connected peer is checked again.  An IPv4-mapped IPv6 address (`::ffff:127.0.0.1`)
//! is NOT accepted.  No TLS, no STARTTLS, no AUTH: the local MTA does both outward.
//!
//! Nothing here logs.  Errors carry the server's reply text and recipient addresses, never the body.

use crate::message::Built;
use std::fmt;
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

#[derive(Clone, Debug)]
pub struct SmtpConfig {
    /// `127.0.0.1`, `::1` (brackets allowed) or a name that resolves only to loopback.
    pub host: String,
    pub port: u16,
    /// The name given in EHLO.
    pub helo_name: String,
    pub connect_timeout: Duration,
    /// For each reply (and each write).
    pub reply_timeout: Duration,
}

impl SmtpConfig {
    pub fn new(host: &str, port: u16) -> SmtpConfig {
        SmtpConfig {
            host: host.to_string(),
            port,
            helo_name: "localhost".to_string(),
            connect_timeout: Duration::from_secs(5),
            reply_timeout: Duration::from_secs(30),
        }
    }
}

/// Where in the conversation something happened.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Connect,
    Greeting,
    Ehlo,
    MailFrom,
    RcptTo,
    Data,
    DataBody,
}

impl fmt::Display for Stage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Stage::Connect => "connecting",
            Stage::Greeting => "the greeting",
            Stage::Ehlo => "EHLO",
            Stage::MailFrom => "MAIL FROM",
            Stage::RcptTo => "RCPT TO",
            Stage::Data => "DATA",
            Stage::DataBody => "the end of the message",
        })
    }
}

/// A recipient the mail system refused.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refused {
    pub recipient: String,
    pub code: u16,
    pub text: String,
    /// 4xx: may be tried again later.  5xx: will not be accepted.
    pub temporary: bool,
}

/// A message the mail system took.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Delivery {
    pub accepted: Vec<String>,
    pub refused: Vec<Refused>,
    /// The final reply text (usually holds the queue id).
    pub server_reply: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SmtpError {
    /// Not a loopback address; nothing was connected to.  Permanent.
    NotLoopback { host: String, reason: String },
    /// The name could not be resolved.  Temporary.
    Resolve { host: String, detail: String },
    /// No mail system answers there (refused, unreachable).  Temporary.
    Unavailable { addr: String, detail: String },
    /// No answer in time.  Temporary.
    Timeout { stage: Stage },
    /// The connection broke.  Temporary.
    Io { stage: Stage, detail: String },
    /// The answer was not SMTP.  Temporary.
    Protocol { stage: Stage, detail: String },
    /// The mail system answered 4xx (temporary) or 5xx (permanent).
    Rejected { stage: Stage, code: u16, text: String },
    /// Every recipient was refused.
    NoRecipientAccepted { refused: Vec<Refused> },
    /// Larger than the mail system's advertised SIZE.  Permanent.
    TooLarge { size: usize, limit: usize },
}

impl SmtpError {
    /// True when trying again later may work (a 4xx, a timeout, a mail system not answering).
    pub fn is_temporary(&self) -> bool {
        match self {
            SmtpError::NotLoopback { .. } | SmtpError::TooLarge { .. } => false,
            SmtpError::Resolve { .. }
            | SmtpError::Unavailable { .. }
            | SmtpError::Timeout { .. }
            | SmtpError::Io { .. }
            | SmtpError::Protocol { .. } => true,
            SmtpError::Rejected { code, .. } => *code < 500,
            SmtpError::NoRecipientAccepted { refused } => refused.iter().any(|r| r.temporary),
        }
    }
    pub fn is_permanent(&self) -> bool {
        !self.is_temporary()
    }
}

impl fmt::Display for SmtpError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SmtpError::NotLoopback { host, reason } => write!(
                f,
                "{:?} refused: mail is submitted to this machine's own mail system only ({})",
                host, reason
            ),
            SmtpError::Resolve { host, detail } => write!(f, "cannot resolve {:?}: {}", host, detail),
            SmtpError::Unavailable { addr, detail } => write!(
                f,
                "no mail system answers on {} ({}); start the local Postfix or msmtp SMTP listener",
                addr, detail
            ),
            SmtpError::Timeout { stage } => write!(f, "the mail system did not answer in time ({})", stage),
            SmtpError::Io { stage, detail } => write!(f, "connection to the mail system failed during {}: {}", stage, detail),
            SmtpError::Protocol { stage, detail } => write!(f, "unexpected answer during {}: {}", stage, detail),
            SmtpError::Rejected { stage, code, text } => write!(
                f,
                "the mail system answered {} during {} ({}): {}",
                code,
                stage,
                if *code < 500 { "temporary" } else { "permanent" },
                text
            ),
            SmtpError::NoRecipientAccepted { refused } => {
                write!(f, "every recipient was refused:")?;
                for r in refused {
                    write!(f, " {} ({} {});", r.recipient, r.code, r.text)?;
                }
                Ok(())
            }
            SmtpError::TooLarge { size, limit } => write!(
                f,
                "the message is {} bytes; the mail system accepts at most {}",
                size, limit
            ),
        }
    }
}

impl std::error::Error for SmtpError {}

// ---------------------------------------------------------------- loopback

/// Decide whether `host` is loopback and return the addresses to connect to.  Opens no socket
/// (a name is resolved, which reads /etc/hosts or asks the resolver).
pub fn check_loopback(host: &str, port: u16) -> Result<Vec<SocketAddr>, SmtpError> {
    let refuse = |reason: &str| SmtpError::NotLoopback { host: host.to_string(), reason: reason.to_string() };
    let h = host.trim();
    let h = h.strip_prefix('[').and_then(|x| x.strip_suffix(']')).unwrap_or(h);
    if h.is_empty() || h.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err(refuse("not a host name or address"));
    }
    if let Ok(ip) = h.parse::<IpAddr>() {
        if ip.is_loopback() {
            return Ok(vec![SocketAddr::new(ip, port)]);
        }
        return Err(refuse("not a loopback address (127.0.0.0/8 or ::1)"));
    }
    let addrs: Vec<SocketAddr> = (h, port)
        .to_socket_addrs()
        .map_err(|e| SmtpError::Resolve { host: host.to_string(), detail: e.to_string() })?
        .collect();
    if addrs.is_empty() {
        return Err(SmtpError::Resolve { host: host.to_string(), detail: "no address".to_string() });
    }
    if let Some(a) = addrs.iter().find(|a| !a.ip().is_loopback()) {
        return Err(refuse(&format!("the name resolves to {}, which is not loopback", a.ip())));
    }
    Ok(addrs)
}

// ---------------------------------------------------------------- the conversation

struct Reply {
    code: u16,
    text: String,
    lines: Vec<String>,
}

struct Conn {
    stream: TcpStream,
    buf: Vec<u8>,
    reply_timeout: Duration,
}

fn is_timeout(e: &std::io::Error) -> bool {
    matches!(e.kind(), std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut)
}

fn clean(s: &str) -> String {
    s.chars().filter(|c| !c.is_control()).take(300).collect()
}

impl Conn {
    fn write(&mut self, stage: Stage, data: &[u8]) -> Result<(), SmtpError> {
        let _ = self.stream.set_write_timeout(Some(self.reply_timeout));
        self.stream.write_all(data).and_then(|_| self.stream.flush()).map_err(|e| {
            if is_timeout(&e) {
                SmtpError::Timeout { stage }
            } else {
                SmtpError::Io { stage, detail: e.to_string() }
            }
        })
    }

    fn read_line(&mut self, stage: Stage, deadline: Instant) -> Result<String, SmtpError> {
        loop {
            if let Some(p) = self.buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = self.buf.drain(..=p).collect();
                let s = String::from_utf8_lossy(&line);
                return Ok(s.trim_end_matches(['\r', '\n']).to_string());
            }
            if self.buf.len() > 8192 {
                return Err(SmtpError::Protocol { stage, detail: "a reply line longer than 8192 bytes".into() });
            }
            let now = Instant::now();
            if now >= deadline {
                return Err(SmtpError::Timeout { stage });
            }
            let _ = self.stream.set_read_timeout(Some(deadline - now));
            let mut chunk = [0u8; 2048];
            match self.stream.read(&mut chunk) {
                Ok(0) => {
                    return Err(SmtpError::Io { stage, detail: "the mail system closed the connection".into() })
                }
                Ok(n) => self.buf.extend_from_slice(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) if is_timeout(&e) => return Err(SmtpError::Timeout { stage }),
                Err(e) => return Err(SmtpError::Io { stage, detail: e.to_string() }),
            }
        }
    }

    /// One whole (possibly multi-line) reply, within one deadline.
    fn read_reply(&mut self, stage: Stage) -> Result<Reply, SmtpError> {
        let deadline = Instant::now() + self.reply_timeout;
        let mut code = 0u16;
        let mut lines = Vec::new();
        loop {
            let line = self.read_line(stage, deadline)?;
            let b = line.as_bytes();
            let proto = |d: &str| SmtpError::Protocol { stage, detail: format!("{}: {:?}", d, clean(&line)) };
            if b.len() < 3 || !b[..3].iter().all(|c| c.is_ascii_digit()) {
                return Err(proto("not a reply line"));
            }
            let c: u16 = line[..3].parse().unwrap_or(0);
            let sep = b.get(3).copied().unwrap_or(b' ');
            if sep != b' ' && sep != b'-' {
                return Err(proto("not a reply line"));
            }
            if lines.is_empty() {
                code = c;
            } else if c != code {
                return Err(proto("the code changed inside a multi-line reply"));
            }
            lines.push(clean(line.get(4..).unwrap_or("")));
            if sep == b' ' {
                break;
            }
            if lines.len() > 200 {
                return Err(SmtpError::Protocol { stage, detail: "a reply of more than 200 lines".into() });
            }
        }
        Ok(Reply { code, text: lines.join(" "), lines })
    }

    /// Read a reply and require one of `ok`; a 4xx or 5xx becomes `Rejected`.
    fn expect(&mut self, stage: Stage, ok: &[u16]) -> Result<Reply, SmtpError> {
        let r = self.read_reply(stage)?;
        check(stage, r, ok)
    }

    fn command(&mut self, stage: Stage, line: &str, ok: &[u16]) -> Result<Reply, SmtpError> {
        self.write(stage, format!("{}\r\n", line).as_bytes())?;
        self.expect(stage, ok)
    }
}

fn check(stage: Stage, r: Reply, ok: &[u16]) -> Result<Reply, SmtpError> {
    if ok.contains(&r.code) {
        Ok(r)
    } else if (400..600).contains(&r.code) {
        Err(SmtpError::Rejected { stage, code: r.code, text: r.text })
    } else {
        Err(SmtpError::Protocol { stage, detail: format!("{} {}", r.code, r.text) })
    }
}

/// Dot-stuff for DATA and add the terminator.  `data` has CRLF line ends; a final line without one
/// gets one.
pub fn dot_stuff(data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(data.len() + 16);
    let mut at_line_start = true;
    for &b in data {
        if at_line_start && b == b'.' {
            out.push(b'.');
        }
        out.push(b);
        at_line_start = b == b'\n';
    }
    if !out.ends_with(b"\r\n") {
        out.extend_from_slice(b"\r\n");
    }
    out.extend_from_slice(b".\r\n");
    out
}

fn connect(cfg: &SmtpConfig) -> Result<TcpStream, SmtpError> {
    let addrs = check_loopback(&cfg.host, cfg.port)?;
    let mut last: Option<SmtpError> = None;
    for a in addrs {
        match TcpStream::connect_timeout(&a, cfg.connect_timeout) {
            Ok(s) => {
                // Checked again on the real peer: nothing but loopback is ever spoken to.
                match s.peer_addr() {
                    Ok(p) if p.ip().is_loopback() => {
                        let _ = s.set_nodelay(true);
                        return Ok(s);
                    }
                    _ => {
                        return Err(SmtpError::NotLoopback {
                            host: cfg.host.clone(),
                            reason: "the connected peer is not loopback".into(),
                        })
                    }
                }
            }
            Err(e) if is_timeout(&e) => last = Some(SmtpError::Timeout { stage: Stage::Connect }),
            Err(e) => last = Some(SmtpError::Unavailable { addr: a.to_string(), detail: e.to_string() }),
        }
    }
    Err(last.unwrap_or(SmtpError::Timeout { stage: Stage::Connect }))
}

/// Send `msg` to the local mail system.  Recipients refused one by one are reported in the
/// `Delivery` as long as at least one is accepted; if none is, the error is `NoRecipientAccepted`.
/// Match `SmtpError::is_temporary` to decide whether to retry.
pub fn send(cfg: &SmtpConfig, msg: &Built) -> Result<Delivery, SmtpError> {
    let stream = connect(cfg)?;
    let mut c = Conn { stream, buf: Vec::new(), reply_timeout: cfg.reply_timeout };
    let result = converse(&mut c, cfg, msg);
    // Best-effort goodbye; its outcome changes nothing.
    if c.write(Stage::DataBody, b"QUIT\r\n").is_ok() {
        c.reply_timeout = Duration::from_millis(500);
        let _ = c.read_reply(Stage::DataBody);
    }
    result
}

fn converse(c: &mut Conn, cfg: &SmtpConfig, msg: &Built) -> Result<Delivery, SmtpError> {
    c.expect(Stage::Greeting, &[220])?;

    // EHLO; an old server that refuses it is greeted with HELO.
    let mut size_limit: Option<usize> = None;
    match c.command(Stage::Ehlo, &format!("EHLO {}", cfg.helo_name), &[250]) {
        Ok(r) => {
            for l in r.lines.iter().skip(1) {
                let mut it = l.split_whitespace();
                if it.next().map_or(false, |w| w.eq_ignore_ascii_case("SIZE")) {
                    size_limit = it.next().and_then(|n| n.parse::<usize>().ok()).filter(|&n| n > 0);
                }
            }
        }
        Err(SmtpError::Rejected { code, .. }) if (500..600).contains(&code) => {
            c.command(Stage::Ehlo, &format!("HELO {}", cfg.helo_name), &[250])?;
        }
        Err(e) => return Err(e),
    }
    if let Some(limit) = size_limit {
        if msg.bytes().len() > limit {
            return Err(SmtpError::TooLarge { size: msg.bytes().len(), limit });
        }
    }

    let mail = if size_limit.is_some() {
        format!("MAIL FROM:<{}> SIZE={}", msg.envelope_from(), msg.bytes().len())
    } else {
        format!("MAIL FROM:<{}>", msg.envelope_from())
    };
    c.command(Stage::MailFrom, &mail, &[250])?;

    let mut accepted = Vec::new();
    let mut refused = Vec::new();
    for rcpt in msg.recipients() {
        c.write(Stage::RcptTo, format!("RCPT TO:<{}>\r\n", rcpt).as_bytes())?;
        let r = c.read_reply(Stage::RcptTo)?;
        if r.code == 250 || r.code == 251 {
            accepted.push(rcpt.clone());
        } else if r.code == 421 {
            // The service is going away: nothing further will work.
            return Err(SmtpError::Rejected { stage: Stage::RcptTo, code: 421, text: r.text });
        } else if (400..600).contains(&r.code) {
            refused.push(Refused { recipient: rcpt.clone(), code: r.code, text: r.text, temporary: r.code < 500 });
        } else {
            return Err(SmtpError::Protocol { stage: Stage::RcptTo, detail: format!("{} {}", r.code, r.text) });
        }
    }
    if accepted.is_empty() {
        return Err(SmtpError::NoRecipientAccepted { refused });
    }

    c.command(Stage::Data, "DATA", &[354])?;
    c.write(Stage::DataBody, &dot_stuff(msg.bytes()))?;
    let fin = c.expect(Stage::DataBody, &[250])?;
    Ok(Delivery { accepted, refused, server_reply: fin.text })
}
