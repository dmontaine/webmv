// WebMV - Web Multi-value Database. Copyright (c) Donald Montaine.
// Licensed under the BSD 2-Clause License (SPDX-License-Identifier: BSD-2-Clause); the full text is in LICENSE.
// Written in a clean room from a behavioural specification; contains no GPL or other copyleft code.

//! `wmv profile show` and `wmv profile set learning|standard` (names table `shared/profiles-p1-names.md`, C1, C2): the profile is
//! the system's starting values and bounds.  Who may set it is the kernel's answer (`SO_PEERCRED`) by the form: the INSTALLED form
//! (a service account runs the server) root only; the DEVELOPMENT form the one who owns the data.  A move to a looser profile is
//! confirmed by the client (the typed name, or `--confirm NAME`), as `backup security open` is: the server applies only a request
//! carrying the marker the client puts there, and the client first drops any marker a person typed.  A stricter move applies at
//! once and ends every signed-in session.

use crate::admin::{actor, fail, json_format, open_system, uerr, usage, Args};
use settings::SecurityProfile;
use text::json::Json;

const USAGE: &str = "Usage:
  wmv profile show [--format json] [--data-dir DIR] [--key-file FILE]
  wmv profile set learning|standard [--confirm NAME] [--data-dir DIR] [--key-file FILE]
The profile sets the starting value and the bound of the security settings (`wmv settings show`).  `learning` lets a signed-in session
sit idle for an hour instead of 15 minutes; `standard` stays the tighter choice.  Setting a looser profile lists what loosens and asks
for the profile's name typed (or --confirm NAME); a stricter one applies at once and ends every signed-in session.  Only root (the
installed form) or the one who owns the data (the development form) may set it.  `regulated` is not yet built.";

/// Whether this caller may set the profile: the installed form (a service account runs the server) root only, the development form
/// (the server runs as the person who owns the data) whoever the administration socket admitted.
pub fn set_allowed(installed: bool, uid: u32) -> bool {
    !installed || uid == 0
}

/// The kernel's uid of the caller: the administration socket's `SO_PEERCRED` answer inside the server, this process's own when the
/// command runs directly on the files.
fn caller_uid() -> u32 {
    let who = actor();
    who.strip_prefix("local administration, uid ").and_then(|n| n.trim().parse().ok()).or_else(oslayer::effective_uid).unwrap_or(u32::MAX)
}

/// Inside a running server (DF-33, FD33-1): the INSTALLED form is THIS server's, not the machine's.  Installed when the credentials
/// directory is set and not empty (systemd started it with its credential; the development form never has one - a service started from
/// credentials under a renamed or packaged unit is still installed), or when the install's unit is present AND this server's data is the
/// installation's (installed data served without the credential, as a recovery start, stays installed).  A server on its own data, on a
/// machine that also has the service, is the development form.
pub fn installed_in_server(credentials_directory: Option<&std::ffi::OsStr>, unit_present: bool, data_is_installed: bool) -> bool {
    credentials_directory.is_some_and(|v| !v.is_empty()) || (unit_present && data_is_installed)
}

/// This server's form, decided once when it starts (the credentials variable, the unit, and whether `data_dir` is the installation's
/// `/var/lib/wmv`, both canonical), the value `Admin` keeps.
pub fn server_form_at_start(data_dir: &std::path::Path) -> bool {
    let canon = |p: &std::path::Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    let data_is_installed = canon(data_dir) == canon(std::path::Path::new(&crate::kitcli::under_root(crate::DEFAULT_DATA_DIR)));
    installed_in_server(std::env::var_os("CREDENTIALS_DIRECTORY").as_deref(), crate::kitcli::machine_is_installed(), data_is_installed)
}

thread_local! {
    /// The form of the server whose administration command is running on this thread (set by `with_server_form`).
    static SERVER_FORM: std::cell::Cell<Option<bool>> = const { std::cell::Cell::new(None) };
}

/// Runs `f` with the form its server decided at start.
pub fn with_server_form<R>(installed: bool, f: impl FnOnce() -> R) -> R {
    let before = SERVER_FORM.with(|c| c.replace(Some(installed)));
    let r = f();
    SERVER_FORM.with(|c| c.set(before));
    r
}

/// True when the server is (or, run directly, would be) the INSTALLED form.
fn installed(a: &Args) -> bool {
    if api::current_api().is_some() {
        // the form kept at the server's start; none known inside a server is read as installed (the stricter)
        SERVER_FORM.with(|c| c.get()).unwrap_or(true)
    } else {
        crate::kitcli::installed_form_for(a.opt("key-file"))
    }
}

fn lines_of(plan: &auth::profile::ProfilePlan) -> Vec<String> {
    let mut out = Vec::new();
    for m in &plan.moved {
        let word = match m.direction {
            settings::Direction::Neither => String::new(),
            d => format!(" ({})", d.word()),
        };
        out.push(format!("{}: {} -> {}{}", m.name, m.old.to_text(), m.new.to_text(), word));
    }
    if plan.moved.is_empty() {
        out.push("no value moves now".to_string());
    }
    // C-19: a looser move that moves no value now (explicit values pin them all) says which settings follow the profile
    if plan.looser && plan.moved.is_empty() {
        for n in &plan.follows {
            out.push(format!("{} follows the profile", n));
        }
    }
    out
}

fn kept_lines(plan: &auth::profile::ProfilePlan) -> Vec<String> {
    plan.explicit_looser
        .iter()
        .map(|k| {
            if k.held {
                format!("{} {} (set) - looser than the profile's {} and beyond its bound: it reads as the bound", k.name, k.value.to_text(), k.column_value.to_text())
            } else {
                format!("{} {} (set) - looser than the profile's {}, inside its bound", k.name, k.value.to_text(), k.column_value.to_text())
            }
        })
        .collect()
}

/// The command (carried out inside the running server, or directly on the files).
pub fn run_profile(raw: &[Vec<u8>]) -> i32 {
    let a = match Args::parse(raw, &["format", "data-dir", "key-file", "typed-profile", "claimed-user"], &["help", "show-plan"]) {
        Ok(a) => a,
        Err(m) => return usage("profile", &format!("{}\n{}", m, USAGE)),
    };
    if a.flag("help") {
        oslayer::outln!("{}", USAGE);
        return 0;
    }
    let r = (|| -> Result<i32, String> {
        let json = json_format(&a)?;
        match (a.pos.first().map(String::as_str), a.pos.len()) {
            (Some("show"), 1) => {
                let (sys, _) = open_system(&a, false)?;
                if json {
                    oslayer::outln!("{}", sys.profile_json().to_text());
                    return Ok(0);
                }
                let st = sys.profile_state();
                match &st {
                    settings::ProfileState::Damaged(_) => oslayer::outln!("profile: damaged: read as regulated (the profile record is damaged, or names an unknown profile; `wmv profile set standard` repairs it)"),
                    s => oslayer::outln!("profile: {}", s.name()),
                }
                oslayer::outln!("way of use: not yet declared - treated as the internet");
                if let settings::ProfileState::Valid(r) = &st {
                    oslayer::outln!("set by uid {}{} at {}", r.set_by_uid, r.claimed_user.as_deref().and_then(auth::profile::clean_claimed_user).map_or(String::new(), |c| format!(" (claimed: {})", c)), r.at);
                }
                for d in settings::defs(settings::Scope::System).filter(|d| d.is_by_profile()) {
                    let e = sys.effective(d);
                    let cv = d.column(st.column()).expect("by profile");
                    oslayer::outln!("  {} = {} ({}); the profile's value {}, bound {}{}", d.name, e.value.to_text(), if e.set { "set" } else { "the profile's" }, cv.value, cv.bound, if e.held { "; held to the bound" } else { "" });
                }
                Ok(0)
            }
            (Some("set"), 2) => {
                let new = SecurityProfile::from_word(&a.pos[1]).ok_or_else(|| uerr(format!("profile.unknown: {:?} is not a profile; learning or standard", a.pos[1])))?;
                let (sys, _) = open_system(&a, false)?;
                let uid = caller_uid();
                let claimed = a.opt("claimed-user").and_then(auth::profile::clean_claimed_user);
                let claimed = claimed.as_deref();
                // a refused set is audited (one entry, denied, the kernel's uid in it); the preview (`--show-plan`) changes and audits nothing else
                let refused = |code: &str, why: &str| {
                    let _ = sys.audit_profile_refused(uid, claimed, "local", new.word(), code, why);
                };
                if !set_allowed(installed(&a), uid) {
                    refused("profile.denied", "the profile is set by root at the machine");
                    oslayer::errln!("wmv profile: profile.denied: the profile is set by root at the machine; user {} may not", uid);
                    return Ok(1);
                }
                let plan = match sys.plan_profile(new) {
                    Ok(p) => p,
                    Err((code, m)) => {
                        refused(code, &m);
                        oslayer::errln!("wmv profile: {}: {}", code, m);
                        return Ok(1);
                    }
                };
                if a.flag("show-plan") {
                    let lines: Vec<Json> = lines_of(&plan).iter().map(|l| auth::jx::s(l)).collect();
                    oslayer::outln!("{}", auth::jx::obj(vec![("old", auth::jx::s(plan.old)), ("new", auth::jx::s(new.word())), ("looser", Json::Bool(plan.looser && !plan.same)), ("same", Json::Bool(plan.same)), ("lines", Json::Arr(lines))]).to_text());
                    return Ok(0);
                }
                let confirmed = a.opt("typed-profile") == Some(new.word());
                if plan.looser && !plan.same && !confirmed {
                    refused("profile.unconfirmed", "a looser profile is confirmed by typing its name");
                    oslayer::errln!("wmv profile: a looser profile is confirmed by typing its name: `wmv profile set {} --confirm {}`", new.word(), new.word());
                    return Ok(1);
                }
                let done = sys.apply_profile(new, uid, claimed, "local", confirmed).map_err(|(c, m)| {
                    if c == "profile.unconfirmed" {
                        refused(c, &m);
                    }
                    format!("{}: {}", c, m)
                })?;
                if done.same {
                    oslayer::outln!("the profile is already {}: nothing was changed", new.word());
                    return Ok(0);
                }
                oslayer::outln!("profile: {} -> {}", done.old, new.word());
                for l in lines_of(&done) {
                    oslayer::outln!("  {}", l);
                }
                for l in kept_lines(&done) {
                    oslayer::outln!("  {}", l);
                }
                match api::current_api() {
                    Some(api) => {
                        // R8: the session times follow the profile at once; a stricter move ends every signed-in session and admin mode
                        if done.tighter {
                            // C-25: only the signed-in (cookie) sessions end and are counted; token sessions keep working
                            let n = api.sessions.end_cookie_sessions();
                            oslayer::outln!("{} sessions ended", n);
                        }
                        api.refresh_capacity();
                    }
                    None => oslayer::outln!("no sessions were running"),
                }
                Ok(0)
            }
            _ => Err(uerr(format!("say what to do\n{}", USAGE))),
        }
    })();
    match r {
        Ok(c) => c,
        Err(m) => match m.strip_prefix('\u{1}') {
            Some(m) => usage("profile", m),
            None => fail("profile", &m),
        },
    }
}

/// The client side of `wmv profile`: for `set`, the list of what loosens is asked of the server (that changes nothing), shown, and the
/// profile's name typed (or `--confirm NAME`) before a looser move goes anywhere.  A confirmation marker a person typed is dropped:
/// only this puts it there.
pub fn run_client(rest: &[Vec<u8>]) -> i32 {
    let is_set = rest.first().map(|a| a.as_slice()) == Some(b"set".as_slice());
    if !is_set {
        return crate::local::run_or_send("profile", run_profile, rest);
    }
    let (args, confirm, name) = match gate_args(rest) {
        Ok(x) => x,
        Err(c) => return c,
    };
    let Some(name) = name else { return crate::local::run_or_send("profile", run_profile, &args) };
    // C-20: --confirm must be the new profile's name, whatever the move
    if let Some(c) = &confirm {
        if *c != name {
            oslayer::errln!("wmv profile: --confirm must be the profile's name ({}), not {:?}: nothing was changed", name, c);
            return 1;
        }
    }
    let mut preview = args.clone();
    preview.push(b"--show-plan".to_vec());
    oslayer::capture::begin(Vec::new(), "wmv (command line)");
    let code = crate::local::run_or_send("profile", run_profile, &preview);
    let (out, err) = oslayer::capture::end();
    if code != 0 {
        oslayer::capture::write_out_bytes(&out);
        oslayer::capture::write_err_bytes(&err);
        return code;
    }
    let Ok(Json::Obj(plan)) = text::json::parse(&String::from_utf8_lossy(&out)) else {
        oslayer::errln!("wmv profile: the server's answer could not be read");
        return 1;
    };
    let get = |k: &str| plan.iter().find(|(n, _)| n == k).map(|(_, v)| v);
    let mut args = args;
    if matches!(get("looser"), Some(Json::Bool(true))) {
        let old = match get("old") {
            Some(Json::Str(s)) => s.clone(),
            _ => String::new(),
        };
        oslayer::outln!("Setting {} loosens:", name);
        if let Some(Json::Arr(lines)) = get("lines") {
            for l in lines {
                if let Json::Str(s) = l {
                    oslayer::outln!("  {}", s);
                }
            }
        }
        oslayer::outln!("The tighter alternative: stay {}.", if old == "damaged" { "as it is (repair with standard)" } else { old.as_str() });
        if confirm.is_none() {
            if !oslayer::is_terminal(0) || !oslayer::is_terminal(1) {
                oslayer::errln!("wmv profile: a looser profile is confirmed by typing its name at a terminal, and this is not one: use --confirm {} in a script", name);
                return 1;
            }
            print!("Type {} to make it so, anything else to leave the profile as it is: ", name);
            use std::io::Write;
            let _ = std::io::stdout().flush();
            let mut line = String::new();
            let _ = std::io::stdin().read_line(&mut line);
            if line.trim() != name {
                println!("Not changed: the profile stays {}.", old);
                return 1;
            }
        }
        args.push(b"--typed-profile".to_vec());
        args.push(name.clone().into_bytes());
    }
    if let Some(u) = std::env::var("SUDO_USER").ok().filter(|u| !u.is_empty()) {
        args.push(b"--claimed-user".to_vec());
        args.push(u.into_bytes());
    }
    crate::local::run_or_send("profile", run_profile, &args)
}

/// The arguments of `profile set` with the client's own markers removed, `--confirm`'s value and the profile's name (when there is one).
fn gate_args(rest: &[Vec<u8>]) -> Result<(Vec<Vec<u8>>, Option<String>, Option<String>), i32> {
    let mut out: Vec<Vec<u8>> = Vec::new();
    let mut confirm = None;
    let mut name = None;
    let mut positional = 0;
    let mut i = 0;
    while i < rest.len() {
        let a = rest[i].as_slice();
        if a == b"--typed-profile" || a == b"--claimed-user" {
            i += 2;
        } else if a == b"--show-plan" {
            i += 1;
        } else if a == b"--confirm" {
            match rest.get(i + 1) {
                Some(v) => confirm = Some(String::from_utf8_lossy(v).into_owned()),
                None => {
                    oslayer::errln!("wmv profile: --confirm needs the profile's name");
                    return Err(2);
                }
            }
            i += 2;
        } else {
            if matches!(a, b"--data-dir" | b"--key-file" | b"--format" | b"--socket") {
                out.push(rest[i].clone());
                if let Some(v) = rest.get(i + 1) {
                    out.push(v.clone());
                }
                i += 2;
                continue;
            }
            // the profile's name is the first argument after `set` that is not an option, wherever it stands
            if !a.starts_with(b"--") {
                positional += 1;
                if positional == 2 {
                    name = Some(String::from_utf8_lossy(a).into_owned());
                }
            }
            out.push(rest[i].clone());
            i += 1;
        }
    }
    Ok((out, confirm, name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b(l: &[&str]) -> Vec<Vec<u8>> {
        l.iter().map(|s| s.as_bytes().to_vec()).collect()
    }

    #[test]
    fn p1_the_installed_form_admits_root_only_and_the_development_form_the_data_owner() {
        assert!(set_allowed(true, 0), "root at the machine");
        assert!(!set_allowed(true, 999), "the service account's own uid is refused");
        assert!(!set_allowed(true, 1000));
        assert!(set_allowed(false, 1000), "the development form: the operator of their own data");
        assert!(set_allowed(false, 0));
    }

    #[test]
    fn df33_the_form_is_the_servers_own_credential_or_the_unit_with_the_installations_data() {
        use std::ffi::OsStr;
        let cred = Some(OsStr::new("/run/credentials/wmv.service"));
        assert!(installed_in_server(cred, false, false), "a credentials directory: installed, with no unit and other data");
        assert!(!installed_in_server(None, false, false), "none, no unit: development");
        assert!(!installed_in_server(Some(OsStr::new("")), false, false), "an empty variable is none");
        assert!(installed_in_server(None, true, true), "the unit present and the installation's data: installed");
        assert!(!installed_in_server(None, true, false), "the unit present and other data: development (DF-33)");
        // and what the form decides: the service account's uid is refused, root admitted; the owner of development data admitted
        assert!(!set_allowed(installed_in_server(cred, true, true), 998));
        assert!(set_allowed(installed_in_server(cred, true, true), 0));
        assert!(set_allowed(installed_in_server(None, true, false), 1000));
    }

    #[test]
    fn p1_the_profile_name_is_the_first_argument_that_is_not_an_option_wherever_it_stands() {
        let (args, _, name) = gate_args(&b(&["set", "--data-dir", "/d", "learning", "--confirm", "learning"])).unwrap();
        assert_eq!(name.as_deref(), Some("learning"));
        assert_eq!(args, b(&["set", "--data-dir", "/d", "learning"]));
        let (_, _, name) = gate_args(&b(&["set", "--key-file", "/k", "--data-dir", "/d", "standard"])).unwrap();
        assert_eq!(name.as_deref(), Some("standard"));
        let (_, _, name) = gate_args(&b(&["set", "--data-dir", "/d"])).unwrap();
        assert_eq!(name, None);
    }

    #[test]
    fn p1_a_hand_typed_marker_is_dropped_by_the_client() {
        let (args, confirm, name) = gate_args(&b(&["set", "learning", "--typed-profile", "learning", "--claimed-user", "mallory", "--show-plan", "--confirm", "learning", "--data-dir", "/d"])).unwrap();
        assert_eq!(args, b(&["set", "learning", "--data-dir", "/d"]), "no marker survives the client's gate");
        assert_eq!((confirm.as_deref(), name.as_deref()), (Some("learning"), Some("learning")));
    }
}
