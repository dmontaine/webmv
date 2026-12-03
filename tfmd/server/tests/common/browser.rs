// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The one browser harness of the four browser test targets: headless Chrome / Chromium driven over
//! the DevTools protocol through a pipe (no extra tooling).
//!
//! Teardown is the harness's own job.  `Drop` writes `Browser.close` to the pipe it owns, waits up to
//! ten seconds for the browser to end, and only then kills it (never a blocking `wait`: under the
//! Claude desktop app's AppArmor label the kill of snap Chromium is refused).  The profile folder is
//! one the test can delete and snap Chromium can write - a subfolder of the snap's own writable
//! area, never `/tmp` - and `Drop` deletes it; folders a dead run left, older than an hour, are
//! removed at the next launch.
//!
//! A test file adds its own helpers with an `impl Browser` block of its own.

use auth::jx::Get;
use std::io::{Read, Write};
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant, SystemTime};
use text::json::{self, Json};

/// The first browser on the path, or `None` (the tests then skip, saying so).
pub fn chrome_path() -> Option<&'static str> {
    ["google-chrome", "google-chrome-stable", "chromium", "chromium-browser"].into_iter().find(|b| Command::new(b).arg("--version").stdout(Stdio::null()).stderr(Stdio::null()).status().is_ok())
}

const PREFIX: &str = "wmv-chrome-";

/// Where the profiles live: the snap's writable area when it exists (snap Chromium cannot write
/// into a hidden folder of the home, nor reach the real `/tmp`), else a folder of the user's cache.
fn base_dir() -> PathBuf {
    let home = PathBuf::from(std::env::var("HOME").expect("HOME is set"));
    let snap = home.join("snap/chromium/common");
    if snap.is_dir() {
        snap.join("wmv-test-browsers")
    } else {
        home.join(".cache/wmv-test-browsers")
    }
}

/// Removes the profile folders a dead run left behind (older than an hour).
fn remove_stale(base: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(base) else { return };
    for e in rd.flatten() {
        let name = e.file_name();
        if !name.to_string_lossy().starts_with(PREFIX) {
            continue;
        }
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| SystemTime::now().duration_since(t).ok()).map(|d| d > Duration::from_secs(3600)).unwrap_or(false);
        if old {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

pub struct Browser {
    pub child: Child,
    pub w: std::fs::File,
    pub rx: Receiver<String>,
    pub next: u64,
    pub session: String,
    pub events: Vec<Json>,
    pub dir: PathBuf,
    /// For a test's own mouse helper: whether a button is held.
    pub pressed: bool,
}

impl Browser {
    pub fn launch(chrome: &str) -> Browser {
        // Tests start browsers at the same moment: the millisecond alone is not a unique name.
        static LAUNCHES: AtomicU32 = AtomicU32::new(0);
        let base = base_dir();
        std::fs::create_dir_all(&base).unwrap();
        remove_stale(&base);
        let dir = base.join(format!("{}{}-{}-{}", PREFIX, std::process::id(), http::timefmt::now_ms(), LAUNCHES.fetch_add(1, Ordering::SeqCst)));
        std::fs::create_dir_all(&dir).unwrap();
        let (fin, fout) = (dir.join("in"), dir.join("out"));
        for f in [&fin, &fout] {
            assert!(Command::new("mkfifo").arg(f).status().unwrap().success());
        }
        let script = format!(
            "exec {} --headless=new --no-sandbox --disable-gpu --no-first-run --disable-extensions --user-data-dir={} --remote-debugging-pipe about:blank 3<{} 4>{}",
            chrome,
            dir.join("profile").display(),
            fin.display(),
            fout.display()
        );
        let child = Command::new("sh").arg("-c").arg(script).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        let w = std::fs::OpenOptions::new().write(true).open(&fin).unwrap();
        let mut r = std::fs::File::open(&fout).unwrap();
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let mut tmp = [0u8; 65536];
            loop {
                match r.read(&mut tmp) {
                    Ok(0) | Err(_) => return,
                    Ok(n) => {
                        buf.extend_from_slice(&tmp[..n]);
                        while let Some(i) = buf.iter().position(|&b| b == 0) {
                            let msg: Vec<u8> = buf.drain(..=i).take(i).collect();
                            if tx.send(String::from_utf8_lossy(&msg).into_owned()).is_err() {
                                return;
                            }
                        }
                    }
                }
            }
        });
        let mut b = Browser { child, w, rx, next: 0, session: String::new(), events: Vec::new(), dir, pressed: false };
        let t = b.call("Target.createTarget", "{\"url\":\"about:blank\"}", false);
        let target = t.get("targetId").and_then(|x| match x { Json::Str(s) => Some(s.clone()), _ => None }).expect("a target");
        let a = b.call("Target.attachToTarget", &format!("{{\"targetId\":\"{}\",\"flatten\":true}}", target), false);
        b.session = a.str("sessionId").expect("a session").to_string();
        for d in ["Page.enable", "Runtime.enable", "Log.enable"] {
            b.call(d, "{}", true);
        }
        b
    }

    pub fn call(&mut self, method: &str, params: &str, in_session: bool) -> Json {
        self.next += 1;
        let id = self.next;
        let sess = if in_session { format!(",\"sessionId\":\"{}\"", self.session) } else { String::new() };
        let msg = format!("{{\"id\":{},\"method\":\"{}\",\"params\":{}{}}}", id, method, params, sess);
        self.w.write_all(msg.as_bytes()).unwrap();
        self.w.write_all(&[0]).unwrap();
        let t0 = Instant::now();
        loop {
            let m = self.rx.recv_timeout(Duration::from_secs(30)).unwrap_or_else(|_| panic!("no answer to {} after {:?}", method, t0.elapsed()));
            let j = json::parse(&m).unwrap();
            if j.num("id") == Some(id) {
                if let Some(e) = j.get("error") {
                    panic!("{} failed: {}", method, e.to_text());
                }
                return j.get("result").cloned().unwrap_or(Json::Null);
            }
            self.events.push(j);
        }
    }

    /// Runs JavaScript in the page (awaiting a promise) and returns its value.
    pub fn eval(&mut self, expr: &str) -> Json {
        let params = format!("{{\"expression\":{},\"awaitPromise\":true,\"returnByValue\":true}}", Json::Str(expr.to_string()).to_text());
        let r = self.call("Runtime.evaluate", &params, true);
        if let Some(d) = r.get("exceptionDetails") {
            panic!("the page script failed: {}\nexpression: {}", d.to_text(), expr);
        }
        r.get("result").and_then(|x| x.get("value")).cloned().unwrap_or(Json::Null)
    }

    pub fn eval_str(&mut self, expr: &str) -> String {
        match self.eval(expr) {
            Json::Str(s) => s,
            other => other.to_text(),
        }
    }

    pub fn wait_for(&mut self, cond: &str, what: &str) {
        let t0 = Instant::now();
        loop {
            // While a page is being replaced there is briefly no document (or no body): that is
            // "not yet", never a failure, so the condition runs inside try / catch.
            if matches!(self.eval(&format!("(() => {{ try {{ return Boolean({}); }} catch (e) {{ return false; }} }})()", cond)), Json::Bool(true)) {
                return;
            }
            if t0.elapsed() > Duration::from_secs(15) {
                let page = self.eval_str("(() => { try { const m = document.getElementById('main'); return location.href + ' | ' + document.body.innerText.slice(0, 900) + ' | main: ' + (m ? m.outerHTML.slice(0, 600) : '(none)'); } catch (e) { return '(no page)'; } })()");
                let bad = self.problems();
                panic!("waited 15 s for {} ({}); the page shows: {}; problems: {:?}", what, cond, page, bad);
            }
            std::thread::sleep(Duration::from_millis(60));
        }
    }

    pub fn navigate(&mut self, url: &str) {
        // The page being left may still say "ready" when the wait starts: mark it not ready first,
        // so only the NEW document can satisfy the wait. (A change of the fragment alone keeps the
        // document, and its mark, so it is left alone.)
        let target = Json::Str(url.to_string()).to_text();
        self.eval(&format!("(() => {{ try {{ if (location.href.split('#')[0] !== {}.split('#')[0]) document.documentElement.dataset.ready = 'false'; }} catch (e) {{}} return true; }})()", target));
        self.call("Page.navigate", &format!("{{\"url\":{}}}", Json::Str(url.to_string()).to_text()), true);
        self.wait_for("document.documentElement.dataset.ready === 'true'", "the console to start");
        self.install();
    }

    /// Small helpers the tests use to act like a person.
    pub fn install(&mut self) {
        self.eval(
            r#"window.T = {
  el(s) { const e = document.querySelector(s); if (!e) throw new Error('nothing matches ' + s + ' on: ' + document.body.innerText.slice(0, 300)); return e; },
  set(s, v) { const e = this.el(s); e.value = v; e.dispatchEvent(new Event('input', { bubbles: true })); e.dispatchEvent(new Event('change', { bubbles: true })); return true; },
  click(s) { this.el(s).click(); return true; },
  clickText(t) { const e = [...document.querySelectorAll('main button, main a, #bar button, #bar a')].find((x) => x.textContent.trim() === t); if (!e) throw new Error('no button or link ' + t + ' on: ' + document.body.innerText.slice(0, 300)); e.click(); return true; },
  text(s) { const e = document.querySelector(s); return e ? e.textContent : null; },
  submit(s) { this.el(s).requestSubmit(); return true; },
  ids() { return [...document.querySelectorAll('#fd-tree li[data-control]')].map((x) => x.dataset.control).join(','); },
  rect(s) { const r = this.el(s).getBoundingClientRect(); return JSON.stringify({ x: r.left, y: r.top, w: r.width, h: r.height }); },
}; true"#,
        );
    }

    pub fn set(&mut self, sel: &str, v: &str) {
        self.eval(&format!("T.set({}, {})", Json::Str(sel.into()).to_text(), Json::Str(v.into()).to_text()));
    }
    pub fn click(&mut self, sel: &str) {
        self.eval(&format!("T.click({})", Json::Str(sel.into()).to_text()));
    }
    pub fn click_text(&mut self, t: &str) {
        self.eval(&format!("T.clickText({})", Json::Str(t.into()).to_text()));
    }
    pub fn text(&mut self, sel: &str) -> String {
        self.eval_str(&format!("T.text({}) ?? ''", Json::Str(sel.into()).to_text()))
    }
    pub fn count(&mut self, sel: &str) -> usize {
        self.eval_str(&format!("String(document.querySelectorAll({}).length)", Json::Str(sel.into()).to_text())).parse().unwrap()
    }
    pub fn wait_sel(&mut self, sel: &str) {
        self.wait_for(&format!("document.querySelector({})", Json::Str(sel.into()).to_text()), sel);
    }
    pub fn goto(&mut self, hash: &str) {
        self.eval(&format!("location.hash = {}; true", Json::Str(hash.into()).to_text()));
    }

    /// Presses a key in the focused element, as a keyboard would.
    pub fn press(&mut self, key: &str, code: &str, vk: u32, text: &str) {
        for ty in ["keyDown", "keyUp"] {
            let t = if ty == "keyDown" && !text.is_empty() { format!(",\"text\":\"{}\"", text.replace('\r', "\\r")) } else { String::new() };
            self.call("Input.dispatchKeyEvent", &format!("{{\"type\":\"{}\",\"key\":\"{}\",\"code\":\"{}\",\"windowsVirtualKeyCode\":{}{}}}", ty, key, code, vk, t), true);
        }
    }

    /// Problems the page reported: script errors, CSP violations, console errors (failed
    /// requests for 4xx answers the tests provoke on purpose are not counted).
    pub fn problems(&mut self) -> Vec<String> {
        while let Ok(m) = self.rx.try_recv() {
            self.events.push(json::parse(&m).unwrap());
        }
        let mut out = Vec::new();
        for e in &self.events {
            let method = e.str("method").unwrap_or("");
            let text = e.to_text();
            let bad = method == "Runtime.exceptionThrown"
                || (method == "Runtime.consoleAPICalled" && e.get("params").and_then(|p| p.str("type")) == Some("error"))
                || (method == "Log.entryAdded" && e.get("params").and_then(|p| p.get("entry")).and_then(|x| x.str("level")) == Some("error"));
            if bad && !text.contains("Failed to load resource") {
                out.push(text);
            }
        }
        out
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        // Ask the browser to close, through the pipe this harness owns.
        self.next += 1;
        let msg = format!("{{\"id\":{},\"method\":\"Browser.close\"}}", self.next);
        let _ = self.w.write_all(msg.as_bytes());
        let _ = self.w.write_all(&[0]);
        let _ = self.w.flush();
        let t0 = Instant::now();
        let mut ended = false;
        while t0.elapsed() < Duration::from_secs(10) {
            if matches!(self.child.try_wait(), Ok(Some(_))) {
                ended = true;
                break;
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        if !ended {
            let _ = self.child.kill();
            // Never a blocking wait: a refused kill must not hang the test.
            for _ in 0..20 {
                if matches!(self.child.try_wait(), Ok(Some(_))) {
                    break;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        // Chrome's helper processes may still be writing for a moment.
        for _ in 0..10 {
            if std::fs::remove_dir_all(&self.dir).is_ok() {
                break;
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }
}
