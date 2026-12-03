// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! Tests against a fake SMTP server (a TcpListener on 127.0.0.1 inside the test).  Nothing leaves
//! this machine.

use mail::smtp::{check_loopback, dot_stuff};
use mail::{render, send, Address, MailError, Message, SmtpConfig, SmtpError, Stage, TemplateError};
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

// ------------------------------------------------------------ the fake server

#[derive(Clone)]
struct Script {
    greeting: String,
    ehlo: String,
    mail: String,
    /// (substring of the RCPT line, reply)
    rcpt: Vec<(String, String)>,
    rcpt_default: String,
    data: String,
    end: String,
    /// Stop answering at this verb (sleep, then hang up).
    stall: Option<&'static str>,
}

impl Script {
    fn ok() -> Script {
        Script {
            greeting: "220 fake.test ESMTP ready".into(),
            ehlo: "250-fake.test\r\n250-PIPELINING\r\n250 8BITMIME".into(),
            mail: "250 2.1.0 ok".into(),
            rcpt: vec![],
            rcpt_default: "250 2.1.5 ok".into(),
            data: "354 end with dot".into(),
            end: "250 2.0.0 queued as ABC123".into(),
            stall: None,
        }
    }
}

#[derive(Default)]
struct Captured {
    commands: Vec<String>,
    /// DATA as received, before the server removed the dot-stuffing.
    raw: Vec<u8>,
    /// DATA after unstuffing.
    data: Vec<u8>,
}

fn start(s: Script) -> (u16, JoinHandle<Captured>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = thread::spawn(move || {
        let mut cap = Captured::default();
        let (stream, _) = l.accept().unwrap();
        serve(stream, &s, &mut cap);
        cap
    });
    (port, h)
}

fn say(w: &mut TcpStream, text: &str) {
    let _ = w.write_all(format!("{}\r\n", text).as_bytes());
}

fn serve(stream: TcpStream, s: &Script, cap: &mut Captured) {
    let mut w = stream.try_clone().unwrap();
    let mut r = BufReader::new(stream);
    if s.stall == Some("greeting") {
        thread::sleep(Duration::from_millis(1500));
        return;
    }
    say(&mut w, &s.greeting);
    if !s.greeting.starts_with("220") {
        return;
    }
    loop {
        let mut line = String::new();
        if r.read_line(&mut line).unwrap_or(0) == 0 {
            return;
        }
        let line = line.trim_end().to_string();
        cap.commands.push(line.clone());
        let verb = line.split([' ', ':']).next().unwrap_or("").to_ascii_uppercase();
        if s.stall == Some(verb.as_str()) {
            thread::sleep(Duration::from_millis(1500));
            return;
        }
        match verb.as_str() {
            "EHLO" | "HELO" => say(&mut w, &s.ehlo),
            "MAIL" => say(&mut w, &s.mail),
            "RCPT" => {
                let reply = s
                    .rcpt
                    .iter()
                    .find(|(k, _)| line.contains(k.as_str()))
                    .map(|(_, v)| v.clone())
                    .unwrap_or_else(|| s.rcpt_default.clone());
                say(&mut w, &reply);
            }
            "DATA" => {
                say(&mut w, &s.data);
                if !s.data.starts_with("354") {
                    continue;
                }
                loop {
                    let mut l = Vec::new();
                    if r.read_until(b'\n', &mut l).unwrap_or(0) == 0 {
                        return;
                    }
                    cap.raw.extend_from_slice(&l);
                    if l == b".\r\n" {
                        break;
                    }
                    if l.first() == Some(&b'.') {
                        l.remove(0);
                    }
                    cap.data.extend_from_slice(&l);
                }
                say(&mut w, &s.end);
            }
            "QUIT" => {
                say(&mut w, "221 bye");
                return;
            }
            _ => say(&mut w, "500 what"),
        }
    }
}

fn cfg(port: u16) -> SmtpConfig {
    let mut c = SmtpConfig::new("127.0.0.1", port);
    c.reply_timeout = Duration::from_secs(5);
    c
}

fn addr(a: &str) -> Address {
    Address::parse(a).unwrap()
}

fn simple(to: &[&str]) -> mail::Built {
    let mut m = Message::new(addr("tfmd@example.org"), "hello", "body\n");
    for t in to {
        m = m.to(addr(t));
    }
    m.build(1_000_000).unwrap()
}

// ------------------------------------------------------------ test-side decoders

fn b64_decode(s: &str) -> Vec<u8> {
    let val = |c: u8| -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a') as u32 + 26),
            b'0'..=b'9' => Some((c - b'0') as u32 + 52),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    };
    let mut out = Vec::new();
    let mut acc = 0u32;
    let mut bits = 0;
    for &c in s.as_bytes() {
        if let Some(v) = val(c) {
            acc = (acc << 6) | v;
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push((acc >> bits) as u8);
                acc &= (1 << bits) - 1;
            }
        }
    }
    out
}

fn qp_decode(s: &str) -> Vec<u8> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'=' {
            if b.get(i + 1) == Some(&b'\r') {
                i += 3;
                continue;
            }
            let h = std::str::from_utf8(&b[i + 1..i + 3]).unwrap();
            out.push(u8::from_str_radix(h, 16).unwrap());
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

/// Decode a header value made of encoded-words and plain words (whitespace between two encoded
/// words is dropped, as RFC 2047 says).
fn decode_value(v: &str) -> String {
    let unfolded = v.replace("\r\n", "");
    let mut out = String::new();
    let mut prev_enc = false;
    let mut first = true;
    for tok in unfolded.split(' ').filter(|t| !t.is_empty()) {
        let enc = tok.starts_with("=?UTF-8?B?") && tok.ends_with("?=");
        if !first && !(enc && prev_enc) {
            out.push(' ');
        }
        if enc {
            out.push_str(&String::from_utf8(b64_decode(&tok[10..tok.len() - 2])).unwrap());
        } else {
            out.push_str(tok);
        }
        prev_enc = enc;
        first = false;
    }
    out
}

fn split_msg(data: &[u8]) -> (String, String) {
    let s = String::from_utf8(data.to_vec()).unwrap();
    let p = s.find("\r\n\r\n").unwrap();
    (s[..p].to_string(), s[p + 4..].to_string())
}

/// Header value by name, folding kept.
fn header(head: &str, name: &str) -> Option<String> {
    let mut cur: Option<String> = None;
    for line in head.split("\r\n") {
        if line.starts_with(' ') {
            if let Some(c) = cur.as_mut() {
                c.push_str("\r\n");
                c.push_str(line);
            }
            continue;
        }
        if let Some(c) = cur.take() {
            return Some(c);
        }
        if let Some(rest) = line.strip_prefix(&format!("{}:", name)) {
            cur = Some(rest.trim_start().to_string());
        }
    }
    cur
}

fn decode_part(body: &str, cte: &str) -> String {
    match cte {
        "base64" => String::from_utf8(b64_decode(body)).unwrap(),
        "quoted-printable" => String::from_utf8(qp_decode(body)).unwrap(),
        _ => body.to_string(),
    }
}

// ------------------------------------------------------------ building

#[test]
fn non_ascii_message_round_trips() {
    let from = Address::new(Some("Zoë Ñandú ☃ tfmd server"), "tfmd@example.org").unwrap();
    let to = Address::new(Some("Renée \"R\" O'Brien-Ünal"), "rene@example.com").unwrap();
    let subject = "Código de acceso – tfmd ✓ válido por diez minutos";
    let text = "Grüße!\nYour code: 12345678\n.starts with a dot\n..two dots\n.\nlast line, no newline é";
    let html = "<!DOCTYPE html><html><body><p>Gr&uuml;ße ☃</p></body></html>";
    let built = Message::new(from, subject, text)
        .to(to)
        .cc(addr("cc@example.com"))
        .bcc(addr("hidden@example.com"))
        .html(html)
        .build(1_000_000)
        .unwrap();

    let (port, h) = start(Script::ok());
    let d = send(&cfg(port), &built).unwrap();
    assert_eq!(d.accepted.len(), 3);
    assert!(d.refused.is_empty());
    assert!(d.server_reply.contains("ABC123"));
    let cap = h.join().unwrap();

    // The server saw exactly the built bytes once the dot-stuffing was removed.
    assert_eq!(cap.data, built.bytes());
    assert!(cap.raw.windows(3).any(|w| w == b"\n.."), "stuffed dots on the wire");
    // Envelope: three RCPT, Bcc not in any header.
    assert_eq!(cap.commands.iter().filter(|c| c.starts_with("RCPT TO:")).count(), 3);
    assert!(cap.commands.contains(&"MAIL FROM:<tfmd@example.org>".to_string()));
    assert!(cap.commands.contains(&"RCPT TO:<hidden@example.com>".to_string()));
    let (head, body) = split_msg(&cap.data);
    assert!(!head.contains("hidden@"));
    assert!(head.split("\r\n").all(|l| l.len() <= 78), "header lines are short");
    assert!(head.is_ascii());
    assert_eq!(header(&head, "MIME-Version").unwrap(), "1.0");
    assert!(header(&head, "Date").unwrap().ends_with("+0000"));
    assert!(header(&head, "Message-ID").unwrap().starts_with('<'));

    // Decoded by the test.
    assert_eq!(decode_value(&header(&head, "Subject").unwrap()), subject);
    assert_eq!(decode_value(&header(&head, "From").unwrap()), "Zoë Ñandú ☃ tfmd server <tfmd@example.org>");
    assert_eq!(
        decode_value(&header(&head, "To").unwrap()),
        "Renée \"R\" O'Brien-Ünal <rene@example.com>"
    );
    assert_eq!(decode_value(&header(&head, "Cc").unwrap()), "cc@example.com");

    // multipart/alternative, both parts decode.
    let ct = header(&head, "Content-Type").unwrap().replace("\r\n", "");
    assert!(ct.starts_with("multipart/alternative; boundary=\""));
    let boundary = ct.split('"').nth(1).unwrap();
    let parts: Vec<&str> = body.split(&format!("--{}", boundary)).collect();
    assert_eq!(parts.len(), 4); // preamble, text, html, "--\r\n"
    assert_eq!(parts[3], "--\r\n");
    let mut decoded = Vec::new();
    for p in &parts[1..3] {
        let p = p.strip_prefix("\r\n").unwrap();
        let (ph, pb) = split_msg(p.as_bytes());
        let cte = header(&ph, "Content-Transfer-Encoding").unwrap();
        assert!(ph.contains("charset=utf-8"));
        // The CRLF before a boundary belongs to the boundary; the part ends without it.
        decoded.push(decode_part(&pb, &cte).trim_end_matches("\r\n").to_string());
    }
    assert_eq!(decoded[0], text.replace('\n', "\r\n"));
    assert!(decoded[1].starts_with("<!DOCTYPE html>") && decoded[1].contains("☃"));
    // The text part is quoted-printable (mostly ASCII with a few non-ASCII bytes).
    assert!(parts[1].contains("Content-Transfer-Encoding: quoted-printable"));
}

#[test]
fn body_encodings_are_chosen_by_need() {
    let from = addr("a@example.org");
    // Plain ASCII: 7bit, untouched.
    let m = Message::new(from.clone(), "s", "short ascii\nlines\n").to(addr("b@example.org")).build(10_000).unwrap();
    let (head, body) = split_msg(m.bytes());
    assert_eq!(header(&head, "Content-Transfer-Encoding").unwrap(), "7bit");
    assert_eq!(body, "short ascii\r\nlines\r\n");

    // Mostly non-ASCII: base64, lines <= 76.
    let cjk = "日本語のテキスト".repeat(60);
    let m = Message::new(from.clone(), "s", &cjk).to(addr("b@example.org")).build(100_000).unwrap();
    let (head, body) = split_msg(m.bytes());
    assert_eq!(header(&head, "Content-Transfer-Encoding").unwrap(), "base64");
    assert!(body.split("\r\n").all(|l| l.len() <= 76));
    assert_eq!(String::from_utf8(b64_decode(&body)).unwrap(), format!("{}\r\n", cjk));

    // A very long ASCII line: quoted-printable with soft breaks, lines <= 76, decodes back.
    let long = format!("{} end\n", "word ".repeat(100));
    let m = Message::new(from, "s", &long).to(addr("b@example.org")).build(100_000).unwrap();
    let (head, body) = split_msg(m.bytes());
    assert_eq!(header(&head, "Content-Transfer-Encoding").unwrap(), "quoted-printable");
    assert!(body.split("\r\n").all(|l| l.len() <= 76));
    assert_eq!(String::from_utf8(qp_decode(&body)).unwrap(), long.replace('\n', "\r\n"));
}

#[test]
fn long_ascii_subject_folds_and_unfolds() {
    let subject = "A fairly long subject line made only of ASCII words that must be folded to stay short";
    let m = Message::new(addr("a@example.org"), subject, "x").to(addr("b@example.org")).build(10_000).unwrap();
    let (head, _) = split_msg(m.bytes());
    assert!(head.split("\r\n").all(|l| l.len() <= 78));
    assert_eq!(header(&head, "Subject").unwrap().replace("\r\n", ""), subject);
}

#[test]
fn dot_stuffing_on_the_wire() {
    assert_eq!(dot_stuff(b".a\r\nb\r\n.\r\n..c\r\n"), b"..a\r\nb\r\n..\r\n...c\r\n.\r\n".to_vec());
    assert_eq!(dot_stuff(b"x"), b"x\r\n.\r\n".to_vec());
    let m = Message::new(addr("a@example.org"), "dots", ".one\n..two\n.\nend\n")
        .to(addr("b@example.org"))
        .build(10_000)
        .unwrap();
    let (port, h) = start(Script::ok());
    send(&cfg(port), &m).unwrap();
    let cap = h.join().unwrap();
    let raw = String::from_utf8(cap.raw.clone()).unwrap();
    assert!(raw.contains("\r\n..one\r\n...two\r\n..\r\nend\r\n.\r\n"));
    let (_, body) = split_msg(&cap.data);
    assert_eq!(body, ".one\r\n..two\r\n.\r\nend\r\n");
}

// ------------------------------------------------------------ the conversation

#[test]
fn multi_line_replies_are_read_whole() {
    let mut s = Script::ok();
    s.greeting = "220-fake.test ESMTP\r\n220-second line\r\n220 ready".into();
    s.ehlo = "250-fake.test\r\n250-SIZE 5000000\r\n250-8BITMIME\r\n250-ENHANCEDSTATUSCODES\r\n250 SMTPUTF8".into();
    s.end = "250-2.0.0 first\r\n250 2.0.0 queued as XYZ".into();
    let (port, h) = start(s);
    let d = send(&cfg(port), &simple(&["b@example.org"])).unwrap();
    assert_eq!(d.server_reply, "2.0.0 first 2.0.0 queued as XYZ");
    let cap = h.join().unwrap();
    // SIZE was advertised, so the MAIL FROM carries it.
    assert!(cap.commands.iter().any(|c| c.starts_with("MAIL FROM:<tfmd@example.org> SIZE=")));
    assert_eq!(cap.commands.last().unwrap(), "QUIT");
}

#[test]
fn temporary_and_permanent_answers_are_told_apart() {
    // 4xx on the only recipient: temporary.
    let mut s = Script::ok();
    s.rcpt_default = "450 4.2.0 mailbox busy".into();
    let (port, h) = start(s);
    let e = send(&cfg(port), &simple(&["b@example.org"])).unwrap_err();
    assert!(matches!(e, SmtpError::NoRecipientAccepted { .. }), "{e}");
    assert!(e.is_temporary() && !e.is_permanent());
    h.join().unwrap();

    // 5xx on the only recipient: permanent.
    let mut s = Script::ok();
    s.rcpt_default = "550 5.1.1 no such user".into();
    let (port, h) = start(s);
    let e = send(&cfg(port), &simple(&["b@example.org"])).unwrap_err();
    assert!(e.is_permanent(), "{e}");
    if let SmtpError::NoRecipientAccepted { refused } = &e {
        assert_eq!(refused[0].code, 550);
        assert!(!refused[0].temporary);
    } else {
        panic!("{e}");
    }
    h.join().unwrap();

    // 451 after the message: temporary.  554 after the message: permanent.
    for (reply, temp) in [("451 4.3.0 local error", true), ("554 5.7.1 spam", false)] {
        let mut s = Script::ok();
        s.end = reply.into();
        let (port, h) = start(s);
        let e = send(&cfg(port), &simple(&["b@example.org"])).unwrap_err();
        match &e {
            SmtpError::Rejected { stage, code, .. } => {
                assert_eq!(*stage, Stage::DataBody);
                assert_eq!(*code, reply[..3].parse::<u16>().unwrap());
            }
            other => panic!("{other}"),
        }
        assert_eq!(e.is_temporary(), temp);
        h.join().unwrap();
    }

    // MAIL FROM refused 452 (temporary) and 553 (permanent); greeting 421 and 554.
    let cases: [(Stage, fn(&mut Script), bool); 5] = [
        (Stage::MailFrom, |s| s.mail = "452 4.3.1 insufficient storage".to_string(), true),
        (Stage::MailFrom, |s| s.mail = "553 5.1.8 bad sender".to_string(), false),
        (Stage::Greeting, |s| s.greeting = "421 4.3.2 shutting down".to_string(), true),
        (Stage::Greeting, |s| s.greeting = "554 5.3.2 no SMTP service here".to_string(), false),
        (Stage::Data, |s| s.data = "451 4.3.0 try later".to_string(), true),
    ];
    for (stage, mutate, temp) in cases {
        let mut s = Script::ok();
        mutate(&mut s);
        let (port, h) = start(s);
        let e = send(&cfg(port), &simple(&["b@example.org"])).unwrap_err();
        match &e {
            SmtpError::Rejected { stage: st, .. } => assert_eq!(*st, stage),
            other => panic!("{other}"),
        }
        assert_eq!(e.is_temporary(), temp, "{e}");
        h.join().unwrap();
    }
}

#[test]
fn several_recipients_one_refused() {
    let mut s = Script::ok();
    s.rcpt = vec![("bad@example.com".into(), "550 5.1.1 unknown user".into())];
    let m = Message::new(addr("tfmd@example.org"), "hi", "x")
        .to(addr("good@example.com"))
        .cc(addr("bad@example.com"))
        .bcc(addr("also@example.com"))
        .to(addr("GOOD@example.com")) // a duplicate, any case: sent once
        .build(10_000)
        .unwrap();
    assert_eq!(m.recipients().len(), 3);
    let (port, h) = start(s);
    let d = send(&cfg(port), &m).unwrap();
    assert_eq!(d.accepted, vec!["good@example.com".to_string(), "also@example.com".to_string()]);
    assert_eq!(d.refused.len(), 1);
    assert_eq!(d.refused[0].recipient, "bad@example.com");
    assert_eq!(d.refused[0].code, 550);
    assert!(!d.refused[0].temporary);
    let cap = h.join().unwrap();
    assert!(cap.commands.iter().any(|c| c == "DATA"));
    assert!(!cap.data.is_empty());
}

#[test]
fn a_silent_server_times_out() {
    for (stall, stage) in [("RCPT", Stage::RcptTo), ("greeting", Stage::Greeting), ("DATA", Stage::Data)] {
        let mut s = Script::ok();
        s.stall = Some(stall);
        let (port, h) = start(s);
        let mut c = cfg(port);
        c.reply_timeout = Duration::from_millis(300);
        let t = Instant::now();
        let e = send(&c, &simple(&["b@example.org"])).unwrap_err();
        assert_eq!(e, SmtpError::Timeout { stage });
        assert!(e.is_temporary());
        assert!(t.elapsed() < Duration::from_millis(1400), "gave up promptly");
        h.join().unwrap();
    }
}

#[test]
fn nothing_listening_is_a_temporary_unavailable() {
    let port = {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        l.local_addr().unwrap().port()
    };
    let e = send(&cfg(port), &simple(&["b@example.org"])).unwrap_err();
    assert!(matches!(e, SmtpError::Unavailable { .. }), "{e}");
    assert!(e.is_temporary());
    assert!(e.to_string().contains("Postfix or msmtp"));
}

#[test]
fn server_size_limit_stops_before_mail_from() {
    let mut s = Script::ok();
    s.ehlo = "250-fake.test\r\n250 SIZE 100".into();
    let (port, h) = start(s);
    let e = send(&cfg(port), &simple(&["b@example.org"])).unwrap_err();
    assert!(matches!(e, SmtpError::TooLarge { limit: 100, .. }), "{e}");
    assert!(e.is_permanent());
    let cap = h.join().unwrap();
    assert!(!cap.commands.iter().any(|c| c.starts_with("MAIL")));
}

// ------------------------------------------------------------ the loopback rule

#[test]
fn non_loopback_is_refused_before_any_connection() {
    // A listener that must never be touched, and addresses that would hang or connect if tried.
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    l.set_nonblocking(true).unwrap();
    let port = l.local_addr().unwrap().port();
    let m = simple(&["b@example.org"]);
    for host in ["192.0.2.1", "10.1.2.3", "0.0.0.0", "8.8.8.8", "2001:db8::1", "::ffff:127.0.0.1", "fe80::1", ""] {
        let t = Instant::now();
        let e = send(&SmtpConfig::new(host, port), &m).unwrap_err();
        assert!(matches!(e, SmtpError::NotLoopback { .. }), "{host}: {e}");
        assert!(e.is_permanent());
        assert!(t.elapsed() < Duration::from_millis(200), "{host} refused at once");
    }
    assert!(l.accept().is_err(), "nothing connected to the loopback listener either");
    // Loopback forms are accepted by the check.
    for host in ["127.0.0.1", "127.5.5.5", "::1", "[::1]"] {
        assert!(check_loopback(host, 25).is_ok(), "{host}");
    }
}

#[test]
fn a_name_that_resolves_to_loopback_works() {
    let (port, h) = start(Script::ok());
    let mut c = cfg(port);
    c.host = "localhost".into();
    // Skip quietly where the resolver cannot map localhost to loopback only.
    if check_loopback("localhost", port).is_err() {
        drop(TcpStream::connect(("127.0.0.1", port)));
        h.join().unwrap();
        return;
    }
    send(&c, &simple(&["b@example.org"])).unwrap();
    h.join().unwrap();
}

// ------------------------------------------------------------ safety of input

#[test]
fn header_injection_is_refused_not_stripped() {
    let ok_from = addr("a@example.org");
    let b = |m: Message| m.to(addr("b@example.org")).build(10_000);
    for subj in ["x\r\nBcc: evil@example.com", "x\nBcc: evil@example.com", "x\rBcc: evil@example.com"] {
        assert_eq!(
            b(Message::new(ok_from.clone(), subj, "t")).unwrap_err(),
            MailError::HeaderInjection { field: "subject" }
        );
    }
    assert_eq!(
        Address::new(Some("Eve\r\nBcc: x@y.zz"), "e@example.org").unwrap_err(),
        MailError::HeaderInjection { field: "display name" }
    );
    assert_eq!(
        Address::parse("e@example.org\r\nRCPT TO:<x@example.org>").unwrap_err(),
        MailError::HeaderInjection { field: "address" }
    );
    let mut m = Message::new(ok_from.clone(), "s", "t");
    m.message_id = Some("id@example.org\r\nX: y".into());
    assert!(matches!(b(m), Err(MailError::HeaderInjection { .. }) | Err(MailError::InvalidAddress { .. })));
    // Other control characters are refused too.
    assert!(matches!(
        b(Message::new(ok_from, "tab\there", "t")),
        Err(MailError::InvalidHeader { field: "subject", .. })
    ));
}

#[test]
fn addresses_are_validated() {
    for good in ["a@example.org", "first.last+tag@example.com", "o'brien@example.co.uk", "root@localhost", "x@xn--bcher-kva.de"] {
        assert!(Address::parse(good).is_ok(), "{good}");
    }
    for bad in [
        "", "a", "a@", "@x.com", "a@@b.com", "a b@c.de", "a..b@c.de", ".a@c.de", "a.@c.de", "a@-b.com", "a@b-.com",
        "a@b..com", "a@b.com.", "a@[127.0.0.1]", "a@1.2.3.4", "a<b>@c.de", "\"q\"@c.de", "ünï@example.com",
        "a@bücher.de", "a,b@c.de", "a@b.c d",
    ] {
        assert!(Address::parse(bad).is_err(), "{bad:?} should be refused");
    }
    // The IDN rule: refused, with the way out named.
    let e = Address::parse("a@bücher.de").unwrap_err();
    assert!(e.to_string().contains("xn--"));
    assert!(Address::parse(&format!("{}@example.com", "a".repeat(65))).is_err());
}

#[test]
fn size_limit_is_enforced() {
    let mk = || {
        Message::new(addr("a@example.org"), "s", &"line of text\n".repeat(200)).to(addr("b@example.org"))
    };
    let n = mk().build(1_000_000).unwrap().bytes().len();
    assert!(mk().build(n).is_ok());
    assert_eq!(mk().build(n - 1).unwrap_err(), MailError::TooLarge { size: n, limit: n - 1 });
    // A body far over the limit is refused before it is encoded.
    let e = mk().build(100).unwrap_err();
    assert!(matches!(e, MailError::TooLarge { limit: 100, .. }));
}

#[test]
fn no_recipient_and_too_many_are_refused() {
    let m = Message::new(addr("a@example.org"), "s", "t");
    assert_eq!(m.clone().build(1000).unwrap_err(), MailError::NoRecipients);
    let mut many = m;
    for i in 0..101 {
        many = many.to(addr(&format!("u{}@example.com", i)));
    }
    assert_eq!(many.build(100_000).unwrap_err(), MailError::TooManyRecipients { limit: 100 });
}

#[test]
fn debug_never_shows_the_body() {
    let m = Message::new(addr("a@example.org"), "s", "SECRET-BODY-TEXT 12345678").to(addr("b@example.org"));
    let built = m.build(10_000).unwrap();
    assert!(!format!("{:?}", m).contains("SECRET"));
    assert!(!format!("{:?}", built).contains("SECRET"));
    let mut s = Script::ok();
    s.end = "554 refused".into();
    let (port, h) = start(s);
    let e = send(&cfg(port), &built).unwrap_err();
    assert!(!format!("{} {:?}", e, e).contains("SECRET"));
    h.join().unwrap();
}

#[test]
fn explicit_date_and_message_id_are_used() {
    let mut m = Message::new(addr("a@example.org"), "s", "t").to(addr("b@example.org"));
    m.date = Some(UNIX_EPOCH + Duration::from_secs(1_700_000_000));
    m.message_id = Some("fixed.1@example.org".into());
    let built = m.build(10_000).unwrap();
    let (head, _) = split_msg(built.bytes());
    assert_eq!(header(&head, "Date").unwrap(), "Tue, 14 Nov 2023 22:13:20 +0000");
    assert_eq!(header(&head, "Message-ID").unwrap(), "<fixed.1@example.org>");
    // Generated ids are unique and on the From domain.
    let a = simple(&["b@example.org"]);
    let b = simple(&["b@example.org"]);
    assert_ne!(a.message_id(), b.message_id());
    assert!(a.message_id().ends_with("@example.org"));
    let _ = SystemTime::now();
}

// ------------------------------------------------------------ templates

#[test]
fn templates_fill_and_escape() {
    let r = render(
        "Hello {{ name }},\nyour code is {{code}}.\n\nLiteral {{{{braces}} & <b>.",
        &[("name", "<script>alert(1)</script> & \"Q\""), ("code", "12345678")],
    )
    .unwrap();
    assert_eq!(
        r.text,
        "Hello <script>alert(1)</script> & \"Q\",\nyour code is 12345678.\n\nLiteral {{braces}} & <b>."
    );
    assert!(!r.html.contains("<script>"));
    assert!(r.html.contains("&lt;script&gt;alert(1)&lt;/script&gt; &amp; &quot;Q&quot;"));
    assert!(r.html.contains("12345678"));
    assert!(r.html.contains("<b>".replace('<', "&lt;").replace('>', "&gt;").as_str()));
    assert!(r.html.contains("<p>") && r.html.contains("<br>"));
    assert!(!r.html.contains("http"), "no remote content");

    assert_eq!(render("x {{missing}}", &[]).unwrap_err(), TemplateError::MissingValue("missing".into()));
    assert!(matches!(render("x {{open", &[]), Err(TemplateError::Syntax(_))));
    assert!(matches!(render("x {{a b}}", &[("a b", "v")]), Err(TemplateError::Syntax(_))));
    // Unicode passes through.
    assert_eq!(render("é{{n}}☃", &[("n", "ü")]).unwrap().text, "éü☃");
}
