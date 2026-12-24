//! What the Lab tools conclude: faults and their verdicts, differences between two runs, and traces of a
//! typed value. No Windows calls, so it can be tested directly.

use crate::macros::*;
use crate::policy::{host_of, is_loopback};
use std::collections::BTreeMap;
use std::time::Duration;

/// A row of results, with everything known about it.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub text: String,
    pub note: String,
    pub bad: bool,
}

impl Row {
    pub fn new(text: impl Into<String>, note: impl Into<String>, bad: bool) -> Row {
        Row { text: text.into(), note: note.into(), bad }
    }
}

/// What a break test does to the page.
#[derive(Clone, Debug, PartialEq)]
pub enum Fault {
    None,
    /// The server answers this request with an error.
    Fail(String),
    Slow(String),
    /// Position of the step that is clicked twice.
    Twice(usize),
}

#[derive(Clone, Debug, PartialEq, Default)]
pub struct Request {
    /// Method and address without the query.
    pub key: String,
    /// Sent by a script, so the page has to deal with a failure.
    pub script: bool,
    /// None while there is no answer, 0 if there will be none.
    pub status: Option<u64>,
    pub took: f64,
}

/// What was observed during one run.
#[derive(Clone, Debug, Default)]
pub struct Seen {
    /// Why the macro stopped. Empty when it worked.
    pub error: String,
    pub took: Duration,
    pub requests: Vec<Request>,
    pub errors: Vec<String>,
    /// Lines of text on the page without their numbers: in how many looks they were there, and the text itself.
    pub lines: BTreeMap<String, (u32, String)>,
    pub last: Vec<String>,
}

pub const MAX_REQUESTS: usize = 8;
pub const MAX_CLICKS: usize = 8;

/// Method and address, without what changes from run to run.
pub fn key(method: &str, url: &str) -> String {
    format!("{method} {}", url.split(['?', '#']).next().unwrap_or_default())
}

fn writes(key: &str) -> bool {
    !["GET ", "HEAD ", "OPTIONS "].iter().any(|m| key.starts_with(m))
}

/// Text with the numbers taken out, because times and order numbers differ between runs.
fn plain(line: &str) -> String {
    let mut out = String::new();
    for c in line.chars() {
        if !c.is_ascii_digit() { out.push(c) } else if !out.ends_with('#') { out.push('#') }
    }
    out
}

impl Seen {
    pub fn look(&mut self, text: &str) {
        self.last = text.lines().map(str::trim).filter(|l| !l.is_empty()).take(2_000).map(|l| l.chars().take(200).collect()).collect();
        let now: BTreeMap<_, _> = self.last.iter().map(|l| (plain(l), l.clone())).collect();
        for (key, line) in now {
            let entry = self.lines.entry(key).or_default();
            *entry = (entry.0 + 1, line);
        }
    }

    /// A message box of the page.
    pub fn say(&mut self, text: &str) {
        self.lines.insert(plain(text), (2, text.into()));
    }

    fn count(&self, key: &str) -> usize {
        self.requests.iter().filter(|r| r.key == key).count()
    }
}

/// The faults worth trying, and whether some had to be left out.
pub fn faults(mac: &Macro, base: &Seen) -> (Vec<Fault>, bool) {
    let mut keys: Vec<&String> = vec![];
    for r in base.requests.iter().filter(|r| r.script) {
        if !keys.contains(&&r.key) { keys.push(&r.key) }
    }
    // What changes something on the server matters most.
    keys.sort_by_key(|k| !writes(k));
    let clicks: Vec<_> = (0..mac.steps.len()).filter(|i| mac.steps[*i].action == Action::Click).collect();
    let left_out = keys.len() > MAX_REQUESTS || clicks.len() > MAX_CLICKS;
    let keys = &keys[..keys.len().min(MAX_REQUESTS)];
    let all = keys.iter().map(|k| Fault::Fail(k.to_string())).chain(keys.iter().map(|k| Fault::Slow(k.to_string())))
        .chain(clicks.into_iter().take(MAX_CLICKS).map(Fault::Twice));
    (all.collect(), left_out)
}

impl Fault {
    pub fn describe(&self, mac: &Macro) -> String {
        match self {
            Fault::None => "Normal run".into(),
            Fault::Fail(k) => format!("{} fails", short_key(k)),
            Fault::Slow(k) => format!("{} takes 4 s longer", short_key(k)),
            Fault::Twice(i) => format!("{}, twice", mac.steps.get(*i).map_or("", |s| s.name.as_str())),
        }
    }
}

/// "POST https://a.com/save" as "POST /save"
pub fn short_key(key: &str) -> String {
    let (method, url) = key.split_once(' ').unwrap_or(("", key));
    let path = url.split_once("://").and_then(|(_, r)| r.find('/').map(|i| &r[i..])).unwrap_or("/");
    format!("{method} {path}")
}

fn waiting(line: &str) -> bool {
    let l = line.to_lowercase();
    l.ends_with('…') || l.ends_with("...") || l.starts_with("loading") || l.starts_with("please wait")
}

/// How the page coped with a fault, compared with a run without one.
pub fn verdict(fault: &Fault, base: &Seen, run: &Seen) -> (String, bool) {
    let new_error = run.errors.iter().find(|e| !base.errors.iter().any(|b| plain(b) == plain(e)));
    let twice = run.requests.iter().find(|r| writes(&r.key) && run.count(&r.key) > base.count(&r.key));
    // Text that was there for one look only may just have been missed in the normal run.
    let mut said: Vec<&String> = run.lines.iter().filter(|(l, (n, s))| *n > 1 && !waiting(s) && !base.lines.contains_key(*l)).map(|(_, (_, s))| s).collect();
    said.sort_by_key(|l| run.last.iter().position(|x| x == *l).unwrap_or(usize::MAX));
    let stuck = run.last.iter().find(|l| waiting(l) && !base.last.iter().any(|b| plain(b) == plain(l)));
    let stopped = |s: String| if run.error.is_empty() { s } else { format!("{s} {}", run.error) };
    match fault {
        Fault::None => (run.error.clone(), !run.error.is_empty()),
        Fault::Twice(_) => match twice {
            Some(r) => (format!("Sent {} {} times instead of {}.", short_key(&r.key), run.count(&r.key), base.count(&r.key)), true),
            None if !run.error.is_empty() => (run.error.clone(), true),
            None => (new_error.map_or("Nothing was sent twice.".into(), |e| format!("Error in the page: {e}")), new_error.is_some()),
        },
        Fault::Slow(_) => match (twice, new_error) {
            (Some(r), _) => (format!("Sent {} again while waiting.", short_key(&r.key)), true),
            (_, Some(e)) => (format!("Error in the page: {e}"), true),
            _ if !run.error.is_empty() => (run.error.clone(), true),
            _ => ("Waits, then works.".into(), false),
        },
        Fault::Fail(k) => {
            if let Some(l) = stuck { return (stopped(format!("Keeps showing \"{l}\".")), true) }
            if let Some(l) = said.first() { return (format!("Says \"{l}\"."), false) }
            if let Some(e) = new_error { return (stopped(format!("Says nothing. Error in the page: {e}")), true) }
            if !run.error.is_empty() { return (stopped("Says nothing.".into()), true) }
            if base.last.iter().any(|l| !run.lines.contains_key(&plain(l))) { return ("Says nothing, but something is missing on the page.".into(), true) }
            if writes(k) { ("Looks as if it had worked.".into(), true) } else { ("No visible effect.".into(), false) }
        }
    }
}

/// The same macro, but its first page is loaded even if it is open already. An address with a # only jumps in the page.
pub fn fresh(mac: &Macro) -> Macro {
    let mut mac = mac.clone();
    if matches!(mac.steps.first(), Some(Step { action: Action::Go(url), .. }) if url.contains('#')) {
        mac.steps.insert(1, Step::new(Action::Reload));
    }
    mac
}

/// Hosts a macro visits that are not on this PC.
pub fn remote_hosts(mac: &Macro) -> Vec<String> {
    let mut hosts: Vec<String> = vec![];
    for s in &mac.steps {
        let go = if let Action::Go(url) = &s.action { url } else { "" };
        for host in [go, &s.origin].map(host_of) {
            if !host.is_empty() && !is_loopback(host) && !hosts.iter().any(|h| h == host) { hosts.push(host.into()) }
        }
    }
    hosts
}

/// The same macro for a copy of the site at another address.
pub fn rebase(mac: &Macro, from: &str, to: &str) -> Macro {
    let swap = |o: &mut String| if o == from { *o = to.into() };
    let mut mac = mac.clone();
    for s in &mut mac.steps {
        swap(&mut s.origin);
        if let Action::Go(url) = &mut s.action
            && let Some(rest) = url.strip_prefix(from).filter(|r| r.is_empty() || r.starts_with(['/', '?', '#']))
        {
            *url = format!("{to}{rest}");
        }
        if let Some(f) = &mut s.frame {
            f.parents.iter_mut().for_each(swap);
        }
    }
    mac
}

/// Scheme, host and port of an address.
pub fn origin_of(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    let host = rest.split(['/', '?', '#']).next().filter(|h| !h.is_empty())?;
    ["http", "https"].contains(&scheme).then(|| format!("{scheme}://{host}"))
}

/// Request with "#" for parts of the path that are only a number. Those are ids, which differ between copies of a site.
fn without_ids(key: &str) -> String {
    key.split('/').map(|p| if !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()) { "#" } else { p }).collect::<Vec<_>>().join("/")
}

/// Differences between runs of one macro on two addresses.
pub fn differences(a: &Seen, b: &Seen, a_site: &str, b_site: &str) -> Vec<Row> {
    let mut rows = vec![];
    let result = |s: &Seen| if s.error.is_empty() { format!("worked in {:.1} s", s.took.as_secs_f64()) } else { format!("stopped. {}", s.error) };
    rows.push(Row::new("Result", format!("A {}\nB {}", result(a), result(b)), a.error.is_empty() != b.error.is_empty()));
    let mut only = |name: &str, x: Vec<String>, y: Vec<String>, same: fn(&str) -> String| {
        for (side, mine, other) in [("A", &x, &y), ("B", &y, &x)] {
            for v in mine.iter().filter(|v| !other.iter().any(|o| same(o) == same(v))).take(30) {
                rows.push(Row::new(format!("Only on {side}: {v}"), name, true));
            }
        }
    };
    only("Text at the end", a.last.clone(), b.last.clone(), plain);
    only("Error in the page", a.errors.clone(), b.errors.clone(), plain);
    // Requests to the site itself are the same request on both sides.
    let list = |s: &Seen, site: &str| {
        let mut all: BTreeMap<String, Vec<Request>> = BTreeMap::new();
        for r in &s.requests {
            all.entry(without_ids(&r.key.replacen(&format!(" {site}/"), " /", 1))).or_default().push(r.clone());
        }
        all
    };
    let (ra, rb) = (list(a, a_site), list(b, b_site));
    only("Request", ra.keys().cloned().collect(), rb.keys().cloned().collect(), str::to_string);
    for (key, x) in &ra {
        let Some(y) = rb.get(key) else { continue };
        let shown = |status: u64| if status == 0 { "nothing".into() } else { status.to_string() };
        let answers = x.iter().zip(y).enumerate().find_map(|(i, (x, y))| Some((i, x.status?, y.status?)).filter(|(_, x, y)| x != y));
        if let Some((i, sx, sy)) = answers {
            let time = if i > 0 { format!("Time {}: ", i + 1) } else { String::new() };
            rows.push(Row::new(key, format!("{time}A answers {}, B answers {}", shown(sx), shown(sy)), true));
        }
        if x.len() != y.len() {
            rows.push(Row::new(key, format!("A sends it {} times, B {} times", x.len(), y.len()), true));
        }
        let slowest = |r: &[Request]| r.iter().fold(0.0, |max: f64, r| max.max(r.took));
        let (ta, tb) = (slowest(x), slowest(y));
        if (ta - tb).abs() > 0.3 && ta.max(tb) > 2.0 * ta.min(tb) {
            rows.push(Row::new(key, format!("A takes {ta:.1} s, B takes {tb:.1} s"), false));
        }
    }
    if rows.len() == 1 {
        rows.push(Row::new("No differences found", "Text at the end, requests, errors and speed were compared.", false));
    }
    rows
}

/// The shapes in which a value may leave the page.
pub struct Traces {
    exact: String,
    /// Text to look for, and what it is. Hex is compared in lower case.
    coded: Vec<(String, bool, &'static str)>,
}

impl Traces {
    /// `hashes` gives MD5, SHA-1 and SHA-256 of a text.
    pub fn new(value: &str, hashes: impl Fn(&[u8]) -> Vec<(&'static str, Vec<u8>)>) -> Traces {
        let mut coded = vec![];
        // The place in a longer text decides how it looks in Base64. The outer characters mix with their neighbours.
        for shift in 0..3 {
            let code = base64(&[&vec![0; shift], value.as_bytes()].concat());
            let start = [0, 2, 3][shift];
            let end = (shift + value.len()) * 8 / 6;
            coded.push((code[start..end].to_string(), false, "as Base64"));
        }
        coded.push((hex(value.as_bytes()), true, "as hex"));
        // Trackers take fingerprints of the tidied value.
        let tidy = value.trim().to_lowercase();
        for text in if tidy == value { vec![tidy] } else { vec![value.to_string(), tidy] } {
            for (name, hash) in hashes(text.as_bytes()) {
                coded.push((hex(&hash), true, name));
                coded.push((base64(&hash).trim_end_matches('=').to_string(), false, name));
            }
        }
        Traces { exact: value.to_lowercase(), coded }
    }

    /// How the value is contained in the text, if it is.
    pub fn find(&self, text: &str) -> Option<&'static str> {
        // shortcut: the window waits for this, so very long texts are skipped. Search on another thread if they matter.
        if text.len() > 1_000_000 {
            return None;
        }
        let once = decode(text);
        let twice = decode(&once);
        let form = decode(&text.replace('+', " "));
        let all = [text, once.as_str(), twice.as_str(), form.as_str()];
        let low = all.map(str::to_lowercase);
        if low.iter().any(|t| t.contains(&self.exact)) {
            return Some("as typed");
        }
        let code = all.map(|t| t.replace('-', "+").replace('_', "/"));
        self.coded.iter().find(|(c, lower, _)| (if *lower { &low } else { &code }).iter().any(|t| t.contains(c))).map(|c| c.2)
    }
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|b| format!("{b:02x}")).collect()
}

fn base64(b: &[u8]) -> String {
    const SET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    b.chunks(3).flat_map(|c| {
        let n = (0..3).fold(0u32, |n, i| n << 8 | *c.get(i).unwrap_or(&0) as u32);
        (0..4).map(move |i| if i > c.len() { '=' } else { SET[(n >> (18 - 6 * i) & 63) as usize] as char })
    }).collect()
}

/// Percent signs decoded. A plus stays, because it belongs to Base64 too.
fn decode(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::with_capacity(b.len()), 0);
    while i < b.len() {
        let code = (b[i] == b'%').then(|| b.get(i + 1..i + 3)).flatten()
            .and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok());
        out.push(code.unwrap_or(b[i]));
        i += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether two addresses belong to the same organisation, as far as the names tell.
pub fn same_site(a: &str, b: &str) -> bool {
    // shortcut: no list of public suffixes, so "a.github.io" and "b.github.io" count as one site. Add the list if that matters.
    let site = |url: &str| {
        let host = host_of(url).to_string();
        let parts: Vec<_> = host.split('.').collect();
        let n = parts.len();
        if n < 3 || host.parse::<std::net::Ipv4Addr>().is_ok() { return host }
        // "co.uk" and the like are not a site.
        let take = if parts[n - 1].len() == 2 && parts[n - 2].len() <= 3 { 3 } else { 2 };
        parts[n - take..].join(".")
    };
    site(a) == site(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(texts: &[&str], requests: &[(&str, u64)]) -> Seen {
        let mut s = Seen::default();
        for t in texts { s.look(t) }
        s.requests = requests.iter().map(|(k, status)| Request { key: k.to_string(), script: true, status: Some(*status), took: 0.1 }).collect();
        s
    }
    const SAVE: &str = "POST https://a.com/save";

    #[test]
    fn failure_is_judged_by_what_the_page_says() {
        let base = seen(&["Form", "Form\nSaved at 10:15", "Form\nSaved at 10:15"], &[(SAVE, 200)]);
        let fail = Fault::Fail(SAVE.into());
        let v = |texts: &[&str]| verdict(&fail, &base, &seen(texts, &[(SAVE, 500)]));
        assert_eq!(v(&["Form", "Form\nCould not save", "Form\nCould not save"]), ("Says \"Could not save\".".into(), false));
        assert_eq!(v(&["Form", "Form\nSaved at 11:20", "Form\nSaved at 11:20"]), ("Looks as if it had worked.".into(), true));
        assert_eq!(v(&["Form", "Form"]), ("Says nothing, but something is missing on the page.".into(), true));
        assert_eq!(v(&["Form", "Form\nSaving…", "Form\nSaving…"]), ("Keeps showing \"Saving…\".".into(), true));
        let mut run = seen(&["Form", "Form"], &[]);
        run.say("Error 5");
        assert_eq!(verdict(&fail, &base, &run), ("Says \"Error 5\".".into(), false), "a message box counts");
        let mut run = seen(&["Form", "Form"], &[]);
        run.errors.push("TypeError: x".into());
        assert_eq!(verdict(&fail, &base, &run), ("Says nothing. Error in the page: TypeError: x".into(), true));
        let get = seen(&["Form"], &[]);
        assert!(!verdict(&Fault::Fail("GET https://a.com/ad".into()), &get, &get).1, "a missing extra is no fault");
    }

    #[test]
    fn sending_twice_and_waiting_are_judged() {
        let base = seen(&["Form"], &[(SAVE, 200)]);
        let double = seen(&["Form"], &[(SAVE, 200), (SAVE, 200)]);
        assert_eq!(verdict(&Fault::Twice(0), &base, &double), ("Sent POST /save 2 times instead of 1.".into(), true));
        assert!(!verdict(&Fault::Twice(0), &base, &base).1);
        assert!(verdict(&Fault::Slow(SAVE.into()), &base, &double).1);
        assert!(!verdict(&Fault::Slow(SAVE.into()), &base, &base).1);
    }

    #[test]
    fn faults_start_with_what_changes_something() {
        let click = Step::new(Action::Click);
        let mac = Macro { id: "a".into(), name: "a".into(), steps: vec![Step::new(Action::Go("https://a.com/".into())), click], schedule: None, exe: String::new(), private: false };
        let base = seen(&[], &[("GET https://a.com/list", 200), (SAVE, 200), (SAVE, 200)]);
        let (f, more) = faults(&mac, &base);
        assert_eq!((f.len(), &f[0], f.last().unwrap(), more), (5, &Fault::Fail(SAVE.into()), &Fault::Twice(1), false));
    }

    #[test]
    fn a_macro_moves_to_another_address() {
        let mut s = Step { origin: "http://localhost:3000".into(), ..Step::new(Action::Click) };
        s.frame = Some(Frame { parents: vec!["http://localhost:3000".into(), "https://x.com".into()], ..Default::default() });
        let go = |u: &str| Step::new(Action::Go(u.into()));
        let mac = Macro { id: "a".into(), name: "a".into(), steps: vec![go("http://localhost:3000/a?b"), go("http://localhost:30001/a"), s],
            schedule: None, exe: String::new(), private: false };
        let m = rebase(&mac, "http://localhost:3000", "https://a.com");
        assert_eq!(m.steps[0].action, Action::Go("https://a.com/a?b".into()));
        assert_eq!(m.steps[1].action, Action::Go("http://localhost:30001/a".into()), "another port is another site");
        assert_eq!((m.steps[2].origin.as_str(), m.steps[2].frame.as_ref().unwrap().parents[0].as_str()), ("https://a.com", "https://a.com"));
        assert_eq!(origin_of("https://a.com:81/x"), Some("https://a.com:81".into()));
        assert_eq!(origin_of("about:blank"), None);
        assert_eq!(remote_hosts(&m), ["a.com"]);
        assert_eq!(fresh(&mac).steps.len(), 3);
        assert_eq!(fresh(&Macro { steps: vec![go("http://a/#x")], ..mac }).steps[1].action, Action::Reload);
    }

    #[test]
    fn two_runs_are_compared() {
        let a = seen(&["Total 10\nOld"], &[("GET http://a/list", 200), ("GET http://a/x", 200)]);
        let b = seen(&["Total 12\nNew"], &[("GET https://b.com/list", 404)]);
        let text: Vec<_> = differences(&a, &b, "http://a", "https://b.com").into_iter().map(|r| format!("{} | {}", r.text, r.note)).collect();
        assert!(text.contains(&"Only on A: Old | Text at the end".into()) && text.contains(&"Only on B: New | Text at the end".into()), "{text:?}");
        assert!(text.contains(&"Only on A: GET /x | Request".into()) && text.contains(&"GET /list | A answers 200, B answers 404".into()), "{text:?}");
        assert!(!text.iter().any(|t| t.contains("Total")), "numbers do not count");
        let two = |x: &[(&str, u64)], y: &[(&str, u64)]| differences(&seen(&[], x), &seen(&[], y), "http://a", "https://b.com")[1..]
            .iter().map(|r| format!("{} | {}", r.text, r.note)).collect::<Vec<_>>();
        assert_eq!(two(&[("GET http://a/v1/x", 200)], &[("GET https://b.com/v2/x", 200)]), ["Only on A: GET /v1/x | Request", "Only on B: GET /v2/x | Request"]);
        assert_eq!(two(&[("GET http://a/order/17", 200)], &[("GET https://b.com/order/9", 404)]), ["GET /order/# | A answers 200, B answers 404"]);
        assert_eq!(two(&[("GET http://a/x", 200), ("GET http://a/x", 200)], &[("GET https://b.com/x", 200), ("GET https://b.com/x", 500)]),
            ["GET /x | Time 2: A answers 200, B answers 500"]);
        assert_eq!(differences(&a, &a, "http://a", "http://a")[1].text, "No differences found");
    }

    #[test]
    fn a_value_is_found_in_disguise() {
        assert_eq!((base64(b"Man"), base64(b"Ma"), base64(b"M")), ("TWFu".into(), "TWE=".into(), "TQ==".into()));
        let t = Traces::new("Test.User+1@example.com", |b| vec![("as a fingerprint", b.iter().rev().copied().collect())]);
        assert_eq!(t.find("a=test.user%2B1%40example.com"), Some("as typed"));
        assert_eq!(t.find("u=https%3A%2F%2Fx%2F%3Fe%3Dtest.user%252B1%2540example.com"), Some("as typed"));
        for before in ["", "x", "xy", "xyz"] {
            assert_eq!(t.find(&base64(format!("{before}Test.User+1@example.com and more").as_bytes())), Some("as Base64"), "{before}");
        }
        let reversed: Vec<u8> = b"test.user+1@example.com".iter().rev().copied().collect();
        assert_eq!(t.find(&hex(&reversed).to_uppercase()), Some("as a fingerprint"));
        assert_eq!(t.find("someone@example.com 100%"), None);
        assert_eq!(Traces::new("John Smith", |_| vec![]).find("name=John+Smith&x=1"), Some("as typed"));
    }

    #[test]
    fn sites_are_told_apart() {
        assert!(same_site("https://www.a.com/x", "https://api.a.com"));
        assert!(!same_site("https://a.com", "https://tracker.com"));
        assert!(!same_site("https://a.co.uk", "https://b.co.uk"));
        assert!(!same_site("http://127.0.0.1", "http://localhost"));
    }
}
