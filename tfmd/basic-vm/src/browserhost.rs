// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! The page's side of a browser program (trial of 2 Dec 2026): a form held as values, and the changes a program makes to it.
//!
//! One event is a pure step: the form's values go in, the program runs, the changes to the screen come out
//! ([`run_event`]).  The page applies the changes; the server checks everything again on save.  The same function runs in the
//! browser (the WebAssembly build) and natively (a test with a scripted form, `wmv basic test`): an agent needs no browser.
//! No file, no clock, no thread: it is in both builds of the crate.

use crate::*;
use basic_check::Diagnostic;
use basic_compile::browser;
use basic_compile::{CompileOptions, Deployment};
use std::sync::{Arc, Mutex};
use text::json::write_string;

/// What one event did to the screen, in order.
#[derive(Clone, Debug, PartialEq)]
pub enum Change {
    Set { name: String, value: String },
    Message(String),
    Focus(String),
    Show { name: String, flag: bool },
    Enable { name: String, flag: bool },
    /// A server event to call, with the arguments the program gave.
    Server { event: String, args: Vec<String> },
}

/// The form during one event: its values and the changes made so far.
#[derive(Clone, Debug, Default)]
pub struct FormState {
    pub values: Vec<(String, String)>,
    pub changes: Vec<Change>,
}

impl FormState {
    pub fn new(values: &[(String, String)]) -> FormState {
        FormState { values: values.to_vec(), changes: Vec::new() }
    }
    fn get(&self, name: &str) -> Option<&str> {
        self.values.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
    fn set(&mut self, name: &str, value: &str) -> bool {
        match self.values.iter_mut().find(|(n, _)| n.eq_ignore_ascii_case(name)) {
            Some(slot) => {
                slot.1 = value.to_string();
                true
            }
            None => false,
        }
    }
}

/// The host of the run: the program's calls (`form_get`, `form_set` ...) land here.
pub struct FormHost(pub Arc<Mutex<FormState>>);

type StubAnswer = Option<Result<Vec<Option<String>>, String>>;

impl Executor for FormHost {
    fn execute(&mut self, _req: &ExecRequest) -> Result<ExecResult, String> {
        Err("execute is not available in the browser".to_string())
    }
    fn call_stub(&mut self, name: &str, args: &[String]) -> StubAnswer {
        let host = browser::host_call(name)?;
        let mut st = self.0.lock().ok()?;
        let a = |i: usize| args.get(i).cloned().unwrap_or_default();
        let flag = |i: usize| !matches!(a(i).trim().to_ascii_lowercase().as_str(), "" | "0" | "false" | "no");
        let none = |what: String| -> StubAnswer { Some(Err(format!("the form has no control named {}{}", what, ""))) };
        Some(Ok(match host.name {
            "form_get" => match st.get(&a(0)) {
                Some(v) => vec![Some(v.to_string())],
                None => return none(a(0)),
            },
            "form_set" => {
                if !st.set(&a(0), &a(1)) {
                    return none(a(0));
                }
                st.changes.push(Change::Set { name: a(0), value: a(1) });
                Vec::new()
            }
            "form_message" => {
                st.changes.push(Change::Message(a(0)));
                Vec::new()
            }
            "form_focus" => {
                st.changes.push(Change::Focus(a(0)));
                Vec::new()
            }
            "form_show" => {
                st.changes.push(Change::Show { name: a(0), flag: flag(1) });
                Vec::new()
            }
            "form_enable" => {
                st.changes.push(Change::Enable { name: a(0), flag: flag(1) });
                Vec::new()
            }
            "form_server" => {
                st.changes.push(Change::Server { event: a(0), args: args.iter().skip(1).cloned().collect() });
                Vec::new()
            }
            _ => return None,
        }))
    }
}

/// The result of one event.
pub struct EventResult {
    pub changes: Vec<Change>,
    /// What the program printed.
    pub output: String,
    /// The values of the form after the event.
    pub values: Vec<(String, String)>,
    /// The run-time error that stopped the event (the changes made before it stand).
    pub error: Option<RunError>,
    /// The checker's warnings.
    pub warnings: Vec<Diagnostic>,
}

/// The most instructions one event may take (the page must never hang; no clock reaches the browser build).
pub const EVENT_STEPS: u64 = 5_000_000;

/// Compile `src` as a browser program and run it once against a form with `values`.  `now` is the clock reading (the page's
/// `Date.now() / 1000`).  Err: the compile errors, including the browser subset's (B0280, B0281).
pub fn run_event(src: &str, values: &[(String, String)], now: i64) -> Result<EventResult, Vec<Diagnostic>> {
    let compiled = browser::check("event.bas", src, &CompileOptions::default())?;
    let state = Arc::new(Mutex::new(FormState::new(values)));
    let out = SharedBuffer::new();
    let cfg = Config {
        limits: Limits { time: None, memory: 32 << 20, output: 1 << 20, call_depth: limits::CALL_DEPTH, gosub_depth: limits::GOSUB_DEPTH, steps: Some(EVENT_STEPS) },
        clock: Clock { unix_seconds: now, utc_offset_seconds: 0 },
        seed: now as u64,
        coverage: false,
        api_run: false,
        page_length: 66,
        read_only: false,
        no_os: true,
        locale: None,
        user_locale: None,
    };
    let mut vm = Vm::new(cfg, Arc::new(Deployment::new()), Arc::new(compiled.program), Vec::new());
    vm.set_output(Box::new(out.clone()));
    vm.set_executor(Box::new(FormHost(state.clone())));
    let error = vm.run().err();
    let st = state.lock().map(|g| g.clone()).unwrap_or_default();
    Ok(EventResult { changes: st.changes, output: out.text(), values: st.values, error, warnings: compiled.warnings })
}

impl EventResult {
    /// The result as the page reads it: `{"changes":[...],"output":"...","error":null|{...}}`.
    pub fn to_json(&self) -> String {
        let mut o = String::from("{\"changes\":[");
        for (i, c) in self.changes.iter().enumerate() {
            if i > 0 {
                o.push(',');
            }
            let s = |o: &mut String, k: &str, v: &str| {
                o.push_str(&format!(",\"{}\":", k));
                write_string(o, v);
            };
            match c {
                Change::Set { name, value } => {
                    o.push_str("{\"do\":\"set\"");
                    s(&mut o, "name", name);
                    s(&mut o, "value", value);
                }
                Change::Message(m) => {
                    o.push_str("{\"do\":\"message\"");
                    s(&mut o, "text", m);
                }
                Change::Focus(n) => {
                    o.push_str("{\"do\":\"focus\"");
                    s(&mut o, "name", n);
                }
                Change::Show { name, flag } => {
                    o.push_str("{\"do\":\"show\"");
                    s(&mut o, "name", name);
                    o.push_str(&format!(",\"on\":{}", flag));
                }
                Change::Enable { name, flag } => {
                    o.push_str("{\"do\":\"enable\"");
                    s(&mut o, "name", name);
                    o.push_str(&format!(",\"on\":{}", flag));
                }
                Change::Server { event, args } => {
                    o.push_str("{\"do\":\"server\"");
                    s(&mut o, "event", event);
                    o.push_str(",\"args\":[");
                    for (j, a) in args.iter().enumerate() {
                        if j > 0 {
                            o.push(',');
                        }
                        write_string(&mut o, a);
                    }
                    o.push(']');
                }
            }
            o.push('}');
        }
        o.push_str("],\"output\":");
        write_string(&mut o, &self.output);
        o.push_str(",\"error\":");
        match &self.error {
            Some(e) => o.push_str(&e.to_json()),
            None => o.push_str("null"),
        }
        o.push('}');
        o
    }
}

/// Compile errors as the page reads them: `{"errors":[{"line":1,"code":"B0280","message":"..."}]}`.
pub fn diagnostics_json(ds: &[Diagnostic]) -> String {
    let mut o = String::from("{\"errors\":[");
    for (i, d) in ds.iter().enumerate() {
        if i > 0 {
            o.push(',');
        }
        o.push_str(&format!("{{\"line\":{},\"col\":{},\"code\":\"{}\",\"message\":", d.line, d.col, d.code));
        write_string(&mut o, &d.message);
        o.push('}');
    }
    o.push_str("]}");
    o
}
