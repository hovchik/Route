//! The Lab side panel and its four tools: Live code, Break test, Data trail and Twin run.
//! What their results mean is decided in lab.rs.

use crate::engine::{self, Engine, Event, Want};
use crate::lab::*;
use crate::macros::*;
use crate::panel::{CANCEL, CLOSE, PRIMARY, STATUS, TITLE, View};
use crate::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::Duration;
use windows::Win32::Security::Cryptography::*;

pub const TOOL: usize = 230;
pub const FROM_LABEL: usize = 231;
pub const FROM: usize = 232;
pub const VALUE_LABEL: usize = 233;
pub const VALUE: usize = 234;
pub const CSS_LABEL: usize = 235;
pub const CSS: usize = 236;
pub const JS_LABEL: usize = 237;
pub const JS: usize = 238;
pub const RESULTS: usize = 239;

// Places in the list of tools.
const CODE: usize = 0;
const BREAK: usize = 1;
const TRAIL: usize = 2;
const TWIN: usize = 3;
pub const TOOLS: [&str; 4] = ["Live code", "Break test", "Data trail", "Twin run"];

/// Choices before the macros in Live code.
const KEEP: usize = 0;
const RELOAD: usize = 1;

const SLOWER: Duration = Duration::from_secs(4);
const MAX_ROWS: usize = 500;

#[derive(Default)]
pub struct Lab {
    macros: RefCell<Vec<Macro>>,
    pub results: RefCell<Vec<Row>>,
    status: RefCell<String>,
    /// A break test or twin run is under way.
    running: Cell<bool>,
    hook: RefCell<Option<Hook>>,
    /// The page is being loaded again to run the JavaScript in it.
    pending: Cell<bool>,
    /// Macro the user agreed to run again and again while typing.
    agreed: RefCell<String>,
}

/// The tab that Live code or Data trail works in.
struct Hook {
    tab: Rc<Tab>,
    engine: Rc<Engine>,
    /// Site the code was written for. It is not put into others.
    origin: String,
    trail: Option<Rc<Trail>>,
}

struct Trail {
    traces: Traces,
    tab: Rc<Tab>,
    /// Addresses of requests, for the events that only give their number.
    urls: RefCell<HashMap<String, String>>,
    polled: Cell<Option<Instant>>,
}

/// One run of a macro for a tool.
pub struct Trial {
    pub watch: Rc<Watch>,
    done: Cell<Option<Box<dyn FnOnce(String)>>>,
}

impl Trial {
    pub fn end(&self, error: &str) {
        if let Some(done) = self.done.take() {
            done(error.into());
        }
    }
}

/// Notes what happens during a run, and causes the fault that is tested.
pub struct Watch {
    pub fault: Fault,
    seen: RefCell<Seen>,
    /// Requests without an answer: place in `seen` and start.
    open: RefCell<HashMap<String, (usize, f64)>>,
    /// Requests to let go later: when, session and number.
    held: RefCell<Vec<(Instant, String, Value)>>,
    last: Cell<Instant>,
    looking: Cell<bool>,
    /// Start of the last look that got an answer.
    looked: Cell<Option<Instant>>,
}

fn word(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

/// First line of an error, as the console shows it.
fn error_text(details: &Value) -> String {
    let long = word(&details["exception"]["description"]);
    let line = long.lines().next().filter(|l| !l.is_empty()).or(details["exception"]["value"].as_str()).unwrap_or(word(&details["text"]));
    line.chars().take(300).collect()
}

impl Watch {
    pub fn new(fault: Fault) -> Watch {
        Watch { fault, seen: RefCell::default(), open: RefCell::default(), held: RefCell::default(), last: Cell::new(Instant::now()), looking: Cell::default(), looked: Cell::default() }
    }

    /// Forgets what the page of the run before did. The engine tells its errors again.
    pub fn begin(&self) {
        self.open.borrow_mut().clear();
        self.seen.take();
    }

    pub fn holds(&self) -> bool {
        matches!(self.fault, Fault::Fail(_) | Fault::Slow(_))
    }

    /// A script waits for an answer.
    pub fn waiting(&self) -> bool {
        let seen = self.seen.borrow();
        self.open.borrow().values().any(|(i, _)| seen.requests[*i].script && seen.requests[*i].status.is_none())
    }

    /// Errors and failed requests so far.
    pub fn problems(&self) -> Vec<String> {
        let seen = self.seen.borrow();
        let requests = seen.requests.iter().filter_map(|r| match r.status {
            Some(0) => Some(format!("No answer: {}", r.key)),
            Some(s) if s >= 400 => Some(format!("Answer {s}: {}", r.key)),
            _ => None,
        });
        seen.errors.iter().map(|e| format!("Error: {e}")).chain(requests).take(100).collect()
    }

    /// Something is still going on, or was until a moment ago, or the page was not read since then.
    pub fn busy(&self, since: Instant) -> bool {
        !self.held.borrow().is_empty() || self.waiting() || self.last.get().elapsed() < Duration::from_secs(1)
            || self.looked.get().is_none_or(|t| t < since)
    }

    pub fn hear(&self, engine: &Engine, session: &str, name: &str, e: &Value) {
        let id = format!("{session} {}", word(&e["requestId"]));
        let time = e["timestamp"].as_f64().unwrap_or(0.0);
        let mut seen = self.seen.borrow_mut();
        let mut open = self.open.borrow_mut();
        match name {
            "Network.requestWillBeSent" => {
                let url = word(&e["request"]["url"]);
                if !url.starts_with("http") || e["type"] == "Preflight" || seen.requests.len() >= 5_000 {
                    return;
                }
                if let Some((i, start)) = open.remove(&id) {
                    seen.requests[i].status = e["redirectResponse"]["status"].as_u64();
                    seen.requests[i].took = time - start;
                }
                let script = e["type"] == "XHR" || e["type"] == "Fetch";
                seen.requests.push(Request { key: key(word(&e["request"]["method"]), url), script, status: None, took: 0.0 });
                open.insert(id, (seen.requests.len() - 1, time));
            }
            // An answer whose content the page does not read is never reported as finished.
            "Network.responseReceived" => if let Some((i, start)) = open.get(&id) {
                seen.requests[*i].status = e["response"]["status"].as_u64();
                seen.requests[*i].took = time - start;
                self.last.set(Instant::now());
            },
            "Network.loadingFinished" | "Network.loadingFailed" => if let Some((i, start)) = open.remove(&id) {
                seen.requests[i].took = time - start;
                if name == "Network.loadingFailed" && e["canceled"] != true && seen.requests[i].status.is_none() {
                    seen.requests[i].status = Some(0);
                }
                if seen.requests[i].script {
                    self.last.set(Instant::now());
                }
            },
            "Runtime.exceptionThrown" => {
                let error = error_text(&e["exceptionDetails"]);
                if !seen.errors.contains(&error) && seen.errors.len() < 200 {
                    seen.errors.push(error);
                }
            }
            "Page.javascriptDialogOpening" if e["type"] == "alert" || e["type"] == "beforeunload" => {
                if e["type"] == "alert" {
                    seen.say(word(&e["message"]));
                }
                engine.input("Page.handleJavaScriptDialog", json!({ "accept": true }));
            }
            "Fetch.requestPaused" => {
                let (request, number) = (&e["request"], e["requestId"].clone());
                let this = key(word(&request["method"]), word(&request["url"]));
                match &self.fault {
                    Fault::Fail(k) if *k == this => {
                        // Without these the page would see a refused request instead of an error of the server.
                        let headers = match request["headers"]["Origin"].as_str() {
                            Some(o) => json!([{ "name": "Access-Control-Allow-Origin", "value": o }, { "name": "Access-Control-Allow-Credentials", "value": "true" }]),
                            None => json!([{ "name": "Access-Control-Allow-Origin", "value": "*" }]),
                        };
                        engine.tell(session, "Fetch.fulfillRequest", json!({ "requestId": number, "responseCode": 500, "responseHeaders": headers, "body": "" }));
                    }
                    Fault::Slow(k) if *k == this => self.held.borrow_mut().push((Instant::now() + SLOWER, session.into(), number)),
                    _ => engine.tell(session, "Fetch.continueRequest", json!({ "requestId": number })),
                }
            }
            _ => {}
        }
    }

    /// Lets requests go whose time has come, and with `look` reads the page.
    pub fn tick(self: &Rc<Self>, engine: &Rc<Engine>, look: bool) {
        let now = Instant::now();
        self.held.borrow_mut().retain(|(until, session, number)| {
            if *until <= now {
                engine.tell(session, "Fetch.continueRequest", json!({ "requestId": number }));
                self.last.set(now);
            }
            *until > now
        });
        if !look || self.looking.replace(true) {
            return;
        }
        let (watch, engine) = (self.clone(), engine.clone());
        engine::spawn(async move {
            // shortcut: text of embedded pages is not compared. Look at `places` one by one if that is needed.
            if let Some(page) = engine.places("").await.first()
                && let Some(text) = engine.evaluate(page, "(document.body?.innerText ?? '').slice(0, 200000)").await
            {
                watch.seen.borrow_mut().look(word(&text));
                watch.looked.set(Some(now));
            }
            watch.looking.set(false);
        });
    }
}

fn hashes(text: &[u8]) -> Vec<(&'static str, Vec<u8>)> {
    [("as an MD5 fingerprint", BCRYPT_MD5_ALG_HANDLE, 16), ("as a SHA-1 fingerprint", BCRYPT_SHA1_ALG_HANDLE, 20), ("as a SHA-256 fingerprint", BCRYPT_SHA256_ALG_HANDLE, 32)]
        .into_iter().filter_map(|(name, kind, size)| {
            let mut hash = vec![0; size];
            unsafe { BCryptHash(kind, None, text, &mut hash) }.is_ok().then_some((name, hash))
        }).collect()
}

impl App {
    fn tool(&self) -> usize {
        self.send(self.ctl(TOOL), CB_GETCURSEL, 0, 0) as usize
    }

    fn lab_status(&self, status: &str) {
        *self.lab.status.borrow_mut() = status.into();
        self.set_label(STATUS, status);
    }

    fn show_rows(&self, rows: Vec<Row>) {
        *self.lab.results.borrow_mut() = rows;
        self.rows_changed();
    }

    fn add_row(&self, row: Row) {
        {
            let mut rows = self.lab.results.borrow_mut();
            if rows.len() >= MAX_ROWS || rows.contains(&row) {
                return;
            }
            rows.push(row);
        }
        self.rows_changed();
    }

    pub fn rows_changed(&self) {
        let rows: Vec<_> = self.lab.results.borrow().iter().map(|r| format!("{}. {}", r.text, r.note.replace('\n', ". "))).collect();
        self.fill_list(RESULTS, &rows, None);
    }

    pub fn lab_row(&self, i: usize) -> Option<Row> {
        self.lab.results.borrow().get(i).cloned()
    }

    /// The whole text of the selected result, because the list cuts long ones.
    pub fn open_row(&'static self) {
        if let Some(row) = self.selected(RESULTS).and_then(|i| self.lab_row(i)) {
            self.ask(&format!("{}\n\n{}", row.text, row.note), MB_OK);
        }
    }

    pub fn toggle_lab(&'static self) {
        if self.ai.on {
            self.ask("Macros and the Lab are not available in the window of an AI app.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        match self.panel.view.get() {
            View::Lab => self.close_lab(),
            View::Hidden | View::List => {
                self.show_panel(View::Lab);
                self.tool_changed();
            }
            _ => {}
        }
    }

    fn close_lab(&'static self) {
        if self.playing().is_some() {
            self.end_play(STOPPED);
        }
        self.show_panel(View::Hidden);
    }

    /// Fills the panel for the chosen tool.
    pub fn tool_changed(&'static self) {
        self.unhook();
        let tool = self.tool();
        // Macros from private windows belong in private windows, also here.
        *self.lab.macros.borrow_mut() = store::load_all().into_iter().map(|m| m.0).filter(|m| !m.private || self.private).collect();
        self.send(self.ctl(FROM), CB_RESETCONTENT, 0, 0);
        if tool == CODE {
            self.add_text(FROM, CB_ADDSTRING, "Keep the page as it is");
            self.add_text(FROM, CB_ADDSTRING, "Reload the page");
        }
        for m in self.lab.macros.borrow().iter() {
            self.add_text(FROM, CB_ADDSTRING, &if tool == CODE { format!("Run {}", m.name) } else { m.name.clone() });
        }
        self.send(self.ctl(FROM), CB_SETCURSEL, if tool == CODE { RELOAD } else { 0 }, 0);
        self.set_label(FROM_LABEL, if tool == CODE { "Before the JavaScript runs" } else { "Macro" });
        self.set_label(VALUE_LABEL, if tool == TWIN { "Address of the other copy of the site" } else { "Value to follow" });
        self.set_label(VALUE, "");
        self.show_rows(vec![]);
        self.lab_status(match tool {
            CODE => "CSS shows while you type. JavaScript runs when you pause.",
            BREAK if self.lab.macros.borrow().is_empty() => "Record a macro first. The test replays it and breaks one thing each time.",
            BREAK => "Replays the macro up to 25 times with real clicks. Each time, one request fails or is slow, or one click is a double click.",
            TRAIL => "Enter something you will type on a website, such as a test email address. Values that the site encrypts are not found.",
            _ if self.lab.macros.borrow().is_empty() => "Record a macro first. Twin run replays it on two copies of a site and compares them.",
            _ => "Runs the macro on its own site (A), then at the other address (B), and lists the differences.",
        });
        self.refresh_panel();
        self.layout();
    }

    fn lab_person(&self) -> bool {
        self.playing().is_some_and(|p| p.person.get().is_some())
    }

    pub fn refresh_lab(&self) {
        let (tool, person) = (self.tool(), self.lab_person());
        let (running, following) = (self.lab.running.get() || self.playing().is_some(), self.lab.hook.borrow().as_ref().is_some_and(|h| h.trail.is_some()));
        self.set_label(TITLE, "Lab");
        let status = self.lab.status.borrow().clone();
        self.set_label(STATUS, if person { "Solve the CAPTCHA in the page. The run then goes on by itself. If it does not, press Continue." } else { &status });
        self.set_label(PRIMARY, if person { "Continue" } else if running { "Stop" } else {
            match tool { CODE => "Run again", BREAK => "Start test", TRAIL if following => "Stop following", TRAIL => "Follow", _ => "Compare" }
        });
        self.set_label(CANCEL, if person { "Stop" } else { "Clear" });
        for (id, on) in [(TOOL, !running), (FROM, !running), (VALUE, !running && !following)] {
            let _ = unsafe { EnableWindow(self.ctl(id), on) };
        }
    }

    pub fn lab_layout(&self, area: RECT, mut y: i32, out: &mut Vec<(usize, RECT)>) {
        let px = |v| self.px(v);
        let (l, r, tool) = (area.left + px(16), area.right - px(16), self.tool());
        out[0].1.right -= px(40);
        out.push((CLOSE, RECT { left: r - px(32), top: area.top + px(8), right: r, bottom: area.top + px(40) }));
        let foot = area.bottom - px(50);
        // What Live code leaves for the two fields and the results, below the rows above them.
        let left = foot - y - px(12 + 156);
        let mut row = |id, h: i32, gap: i32, drop: i32| {
            out.push((id, RECT { left: l, top: y, right: r, bottom: y + px(h + drop) }));
            y += px(h + gap);
        };
        row(TOOL, 30, 8, 250);
        row(STATUS, 56, 4, 0);
        if tool != TRAIL {
            row(FROM_LABEL, 18, 2, 0);
            row(FROM, 30, 8, 250);
        }
        if tool == TRAIL || tool == TWIN {
            row(VALUE_LABEL, 18, 2, 0);
            row(VALUE, 30, 10, 0);
        }
        if tool == CODE {
            let field = (left * 2 / 5 - px(28)).max(px(24)) * 96 / px(96);
            for (label, id) in [(CSS_LABEL, CSS), (JS_LABEL, JS)] {
                row(label, 18, 2, 0);
                row(id, field, 8, 0);
            }
        }
        out.push((RESULTS, RECT { left: area.left + px(8), top: y, right: area.right - px(8), bottom: (foot - px(12)).max(y) }));
        let half = (l + r) / 2;
        let two = self.lab_person() || tool == CODE;
        out.push((PRIMARY, RECT { left: l, top: foot, right: if two { half - px(4) } else { r }, bottom: foot + px(34) }));
        if two {
            out.push((CANCEL, RECT { left: half + px(4), top: foot, right: r, bottom: foot + px(34) }));
        }
    }

    pub fn lab_command(&'static self, id: usize) {
        match id {
            CLOSE => self.close_lab(),
            CANCEL if self.lab_person() => self.end_play(STOPPED),
            CANCEL => {
                self.set_label(CSS, "");
                self.set_label(JS, "");
                self.show_rows(vec![]);
                self.run_code(false);
            }
            PRIMARY if self.lab_person() => self.go_on_after_person(true),
            PRIMARY if self.playing().is_some() => self.end_play(STOPPED),
            PRIMARY => match self.tool() {
                CODE => self.run_code(true),
                BREAK => self.break_test(),
                TRAIL => self.follow(),
                _ => self.twin_run(),
            },
            _ => {}
        }
    }

    // ---- the tab a tool works in ----

    /// Works in this tab from now on. The tools share one connection, and a macro needs it for itself.
    fn hook(&'static self, tab: &Rc<Tab>, trail: Option<Rc<Trail>>) -> Option<Rc<Engine>> {
        let origin = origin_of(&tab.url.borrow()).unwrap_or_default();
        if let Some(h) = &mut *self.lab.hook.borrow_mut() && h.tab.id == tab.id && trail.is_none() && h.trail.is_none() {
            h.origin = origin;
            return Some(h.engine.clone());
        }
        self.unhook();
        let t = trail.clone();
        let opened = Engine::open(&tab.view()?.1, Want { watch: true, ..Default::default() }, move |event| if let Event::Seen(session, name, e) = event {
            match &t {
                Some(trail) => self.follow_event(trail, &session, name, &e),
                None if name == "Runtime.exceptionThrown" => self.add_row(Row::new(error_text(&e["exceptionDetails"]), "Error in the page", true)),
                None => {}
            }
        });
        let engine = opened.ok()?;
        *self.lab.hook.borrow_mut() = Some(Hook { tab: tab.clone(), engine: engine.clone(), origin, trail });
        let e = engine.clone();
        engine::spawn(async move { e.prepare("").await; });
        Some(engine)
    }

    /// Lets go of the tab. The page stays as it is.
    pub fn unhook(&self) {
        let Some(hook) = self.lab.hook.take() else { return };
        hook.engine.close();
        self.lab.pending.set(false);
        for timer in [TIMER_CSS, TIMER_JS, TIMER_TRAIL] {
            let _ = unsafe { KillTimer(Some(self.hwnd), timer) };
        }
        if self.panel.view.get() == View::Lab {
            self.refresh_lab();
        }
    }

    /// A page has loaded in a tab.
    pub fn lab_page_ready(&'static self, tab: &Rc<Tab>) {
        let same = match &*self.lab.hook.borrow() {
            Some(h) if h.tab.id == tab.id && h.trail.is_none() => origin_of(&tab.url.borrow()).unwrap_or_default() == h.origin,
            _ => return,
        };
        // Only after a reload by Live code itself. Code that opens a page would otherwise run for ever.
        let js = self.lab.pending.replace(false);
        if same {
            self.apply(js);
        }
    }

    pub fn in_lab(&self, id: usize) -> bool {
        self.lab.hook.borrow().as_ref().is_some_and(|h| h.tab.id == id)
    }

    pub fn lab_tab_closed(&self, id: usize) {
        if self.in_lab(id) {
            self.unhook();
        }
    }

    // ---- Live code ----

    pub fn code_changed(&self, id: usize) {
        let (timer, wait) = if id == CSS { (TIMER_CSS, 250) } else { (TIMER_JS, 1_000) };
        unsafe { SetTimer(Some(self.hwnd), timer, wait, None) };
    }

    /// Puts the CSS into the page in front. With `js`, prepares the page for the JavaScript and runs it.
    pub fn run_code(&'static self, js: bool) {
        for timer in [TIMER_CSS, TIMER_JS] {
            if js || timer == TIMER_CSS {
                let _ = unsafe { KillTimer(Some(self.hwnd), timer) };
            }
        }
        if self.auto.borrow().is_some() || self.panel.view.get() != View::Lab || self.tool() != CODE {
            return; // at the end of a run the page gets the newest text
        }
        let tab = self.active_tab().filter(|t| !t.home.get());
        let Some((tab, engine)) = tab.and_then(|t| self.hook(&t, None).map(|e| (t, e))) else {
            return self.lab_status("Open a website first. The code then works in the tab in front.");
        };
        let code = self.label_of(JS);
        let before = self.send(self.ctl(FROM), CB_GETCURSEL, 0, 0) as usize;
        if !js || code.trim().is_empty() || before == KEEP {
            return self.apply(js);
        }
        self.apply(false);
        engine::spawn(async move {
            // Half a statement is no reason to load the page again.
            let check = json!({ "expression": format!("(async () => {{\n{code}\n}})"), "sourceURL": "", "persistScript": false });
            let checked = engine.call("", "Runtime.compileScript", check).await.unwrap_or_default();
            // The user may be somewhere else by now.
            let hooked = self.lab.hook.borrow().as_ref().is_some_and(|h| Rc::ptr_eq(&h.engine, &engine));
            if !hooked || self.label_of(JS) != code || self.auto.borrow().is_some() {
                return;
            }
            if checked["exceptionDetails"].is_object() {
                return self.show_rows(vec![js_error(&checked["exceptionDetails"], code.lines().count())]);
            }
            match self.lab_macro(before.wrapping_sub(RELOAD + 1)) {
                None => if let Some((_, web)) = tab.view() {
                    self.lab.pending.set(true);
                    let _ = unsafe { web.Reload() };
                },
                Some(mac) => {
                    if *self.lab.agreed.borrow() != mac.id
                        && !self.may_repeat(&[&mac], false, &format!("Live code runs \"{}\" again each time you pause typing.", mac.name))
                    {
                        self.send(self.ctl(FROM), CB_SETCURSEL, KEEP, 0);
                        return;
                    }
                    *self.lab.agreed.borrow_mut() = mac.id.clone();
                    self.unhook();
                    let seen = self.observe(&mac, &tab, Fault::None).await;
                    if self.panel.view.get() != View::Lab || self.tool() != CODE {
                        return;
                    }
                    self.refresh_lab();
                    self.layout();
                    if !seen.error.is_empty() {
                        return self.show_rows(vec![Row::new(format!("{} did not finish", mac.name), seen.error, true)]);
                    }
                    if self.hook(&tab, None).is_some() {
                        self.apply(true);
                    }
                }
            }
        });
    }

    /// Runs the code in the page as it is now.
    fn apply(&'static self, with_js: bool) {
        let Some(engine) = self.lab.hook.borrow().as_ref().map(|h| h.engine.clone()) else { return };
        let (css, js) = (self.label_of(CSS), self.label_of(JS));
        engine::spawn(async move {
            // A sheet made in Skiff's own script world works even where the site forbids added styles.
            // shortcut: embedded pages and shadow roots do not get it. Add it to each of them if that matters.
            let sheet = format!("(() => {{ const s = globalThis.skiffSheet ??= new CSSStyleSheet(); s.replaceSync({});
                if (!document.adoptedStyleSheets.includes(s)) document.adoptedStyleSheets = [...document.adoptedStyleSheets, s] }})()", json!(css));
            if let Some(page) = engine.places("").await.first() {
                engine.evaluate(page, &sheet).await;
            }
            if !with_js || js.trim().is_empty() {
                return;
            }
            self.show_rows(vec![]);
            // The time limit ends loops that never do.
            let run = json!({ "expression": js, "replMode": true, "awaitPromise": true, "userGesture": true, "timeout": 5_000 });
            let answer = engine.call("", "Runtime.evaluate", run).await;
            self.add_row(match &answer {
                None => Row::new("The JavaScript did not finish", "The page was left, or the code ran for more than 5 seconds.", true),
                Some(a) if a["exceptionDetails"].is_object() => js_error(&a["exceptionDetails"], js.lines().count()),
                Some(a) => {
                    let r = &a["result"];
                    let value = r["description"].as_str().map(String::from).or(r["value"].as_str().map(String::from));
                    let value = value.or((!r["value"].is_null()).then(|| r["value"].to_string()));
                    Row::new("JavaScript ran", value.map_or(String::new(), |v| format!("Result: {}", v.chars().take(500).collect::<String>())), false)
                }
            });
        });
    }

    // ---- running macros ----

    fn lab_macro(&self, i: usize) -> Option<Macro> {
        self.lab.macros.borrow().get(i).map(fresh)
    }

    /// Asks before real clicks are repeated where that could do harm. True if they may be.
    fn may_repeat(&self, macros: &[&Macro], sites: bool, what: &str) -> bool {
        let list = |mut all: Vec<String>| {
            all.dedup();
            let more = if all.len() > 8 { format!("\n…and {} more", all.len() - 8) } else { String::new() };
            all.truncate(8);
            all.join("\n") + &more
        };
        let hosts: Vec<_> = if sites { macros.iter().flat_map(|m| remote_hosts(m)).collect() } else { vec![] };
        let risky: Vec<_> = macros[0].steps.iter().filter(|s| s.risky).map(|s| s.name.clone()).collect();
        if hosts.is_empty() && risky.is_empty() {
            return true;
        }
        let mut question = format!("{what} The clicks are real.");
        if !hosts.is_empty() {
            question += &format!("\n\nThese websites are not on this PC:\n{}", list(hosts));
        }
        if !risky.is_empty() {
            question += &format!("\n\nThese steps may buy, send or delete something each time:\n{}", list(risky));
        }
        self.ask(&(question + "\n\nStart?"), MB_YESNO | MB_DEFBUTTON2 | MB_ICONWARNING) == IDYES
    }

    /// Runs the macro once and tells what happened.
    async fn observe(&'static self, mac: &Macro, tab: &Rc<Tab>, fault: Fault) -> Seen {
        let (done, ended) = engine::later();
        let watch = Rc::new(Watch::new(fault));
        // What an earlier run left behind does not count.
        tab.failed.set(false);
        tab.downloads.borrow_mut().clear();
        let start = Instant::now();
        self.start_play(mac.clone(), tab.clone(), Some(Trial { watch: watch.clone(), done: Cell::new(Some(Box::new(done))) }));
        self.refresh_lab();
        let error = ended.await;
        let mut seen = watch.seen.take();
        (seen.error, seen.took) = (error, start.elapsed());
        seen
    }

    fn lab_begin(&'static self) -> Rc<Tab> {
        self.unhook();
        self.show_rows(vec![]);
        self.lab.running.set(true);
        self.active_tab().filter(|t| t.home.get()).unwrap_or_else(|| self.add_tab(BLANK, true))
    }

    fn lab_end(&'static self, status: &str) {
        self.lab.running.set(false);
        if self.panel.view.get() == View::Lab {
            self.lab_status(status);
            self.refresh_lab();
            self.layout();
        }
    }

    fn chosen_macro(&self) -> Option<Macro> {
        let mac = self.lab_macro(self.send(self.ctl(FROM), CB_GETCURSEL, 0, 0) as usize);
        if mac.is_none() {
            self.ask("Record a macro first. You find that in the menu under Record a macro.", MB_OK | MB_ICONINFORMATION);
        }
        mac
    }

    fn break_test(&'static self) {
        let Some(mac) = self.chosen_macro() else { return };
        if self.auto.borrow().is_some() || !self.may_repeat(&[&mac], true, &format!("The test runs \"{}\" up to 25 times.", mac.name)) {
            return;
        }
        let tab = self.lab_begin();
        engine::spawn(async move {
            self.lab_status("First, a normal run to compare with.");
            let base = self.observe(&mac, &tab, Fault::None).await;
            if over(&base) {
                return self.lab_end("Stopped.");
            }
            if !base.error.is_empty() {
                self.show_rows(vec![Row::new("The macro does not work", base.error, true)]);
                return self.lab_end("The macro has to work before it can be tested.");
            }
            let (faults, left_out) = faults(&mac, &base);
            let mut bad_ones = 0;
            for (i, fault) in faults.iter().enumerate() {
                let name = fault.describe(&mac);
                self.lab_status(&format!("Run {} of {}: {name}", i + 1, faults.len()));
                let run = self.observe(&mac, &tab, fault.clone()).await;
                if over(&run) || tab.closed.get() {
                    return self.lab_end(&format!("Stopped after {i} of {} runs.", faults.len()));
                }
                let (what, bad) = verdict(fault, &base, &run);
                bad_ones += bad as usize;
                self.add_row(Row::new(name, format!("{}. {what}", if bad { "Problem" } else { "OK" }), bad));
            }
            let more = if left_out { " Only the first 8 requests and clicks were tried." } else { "" };
            self.lab_end(&match (faults.len(), bad_ones) {
                (0, _) => "There was nothing to break: no clicks, and no requests made by scripts.".into(),
                (n, 0) => format!("The page coped with all {n} faults.{more}"),
                (n, b) => format!("{b} of {n} faults cause a problem.{more}"),
            });
        });
    }

    fn twin_run(&'static self) {
        let Some(a) = self.chosen_macro() else { return };
        let address = self.label_of(VALUE);
        let other = policy::resolve_input(&address).filter(|u| !u.starts_with(policy::SEARCH)).and_then(|u| origin_of(&u));
        // The address that was typed can lead to another one, such as from example.com to https://www.example.com.
        let typed = a.steps.iter().find_map(|s| if let Action::Go(url) = &s.action { origin_of(url) } else { None });
        let (Some(other), Some(typed)) = (other, typed) else {
            self.ask("Enter the address of the other copy, such as https://example.com or localhost:3000.", MB_OK | MB_ICONINFORMATION);
            return;
        };
        let site = a.steps.iter().filter_map(|s| s.frame.as_ref().map_or(Some(&s.origin), |f| f.parents.last())).find(|o| !o.is_empty());
        let site = site.cloned().unwrap_or(typed.clone());
        // Skiff opens other sites over https unless the user allowed http for them.
        let host = policy::host_of(&other);
        let plain = policy::is_loopback(host) || self.http_allowed.borrow().contains(host);
        let other = if plain { other } else { other.replacen("http://", "https://", 1) };
        if other == site {
            self.ask("That is the site the macro was recorded on. Enter the address of the other copy.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        let b = rebase(&rebase(&a, &typed, &other), &site, &other);
        if self.auto.borrow().is_some() || !self.may_repeat(&[&a, &b], true, &format!("\"{}\" runs once on {site} (A) and once on {other} (B).", a.name)) {
            return;
        }
        let tab = self.lab_begin();
        engine::spawn(async move {
            self.lab_status(&format!("Run A on {site}"));
            let first = self.observe(&a, &tab, Fault::None).await;
            if over(&first) || tab.closed.get() {
                return self.lab_end("Stopped.");
            }
            self.lab_status(&format!("Run B on {other}"));
            let second = self.observe(&b, &tab, Fault::None).await;
            if over(&second) || tab.closed.get() {
                return self.lab_end("Stopped.");
            }
            self.show_rows(differences(&first, &second, &site, &other));
            self.lab_end(&format!("A is {site}\nB is {other}"));
        });
    }

    // ---- Data trail ----

    fn follow(&'static self) {
        if self.lab.hook.borrow().is_some() {
            self.unhook();
            return self.lab_status("Stopped. The list shows what was found.");
        }
        let value = self.label_of(VALUE);
        if value.trim().chars().count() < 5 {
            self.ask("Enter at least 5 characters. Shorter values turn up by chance.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        let Some(tab) = self.active_tab() else { return };
        let trail = Rc::new(Trail { traces: Traces::new(value.trim(), hashes), tab: tab.clone(), urls: RefCell::default(), polled: Cell::default() });
        self.show_rows(vec![]);
        if self.hook(&tab, Some(trail)).is_none() {
            return self.lab_status("This tab cannot be watched. Open a website first.");
        }
        unsafe { SetTimer(Some(self.hwnd), TIMER_TRAIL, 1_500, None) };
        self.lab_status("Now use the website in this tab. Requests, cookies and storage that hold the value are listed here.");
        self.refresh_lab();
    }

    fn follow_event(&'static self, trail: &Rc<Trail>, session: &str, name: &str, e: &Value) {
        let id = format!("{session} {}", word(&e["requestId"]));
        let known = trail.urls.borrow().get(&id).cloned().unwrap_or_default();
        match name {
            "Network.requestWillBeSent" => {
                let request = &e["request"];
                let url = word(&request["url"]).to_string();
                if !url.starts_with("http") {
                    return;
                }
                let method = word(&request["method"]).to_string();
                self.sent(trail, &method, &url, "the address", &url);
                self.sent_headers(trail, &method, &url, &request["headers"]);
                if let Some(body) = request["postData"].as_str() {
                    self.sent(trail, &method, &url, "the body", body);
                } else if request["hasPostData"] == true && let Some(engine) = self.lab.hook.borrow().as_ref().map(|h| h.engine.clone()) {
                    let (trail, url, session, number) = (trail.clone(), url.clone(), session.to_string(), e["requestId"].clone());
                    engine::spawn(async move {
                        if let Some(body) = engine.call(&session, "Network.getRequestPostData", json!({ "requestId": number })).await {
                            self.sent(&trail, &method, &url, "the body", word(&body["postData"]));
                        }
                    });
                }
                trail.urls.borrow_mut().insert(id, url);
            }
            // The headers as they were really sent, with the cookies.
            "Network.requestWillBeSentExtraInfo" => {
                let headers = &e["headers"];
                let host = headers["Host"].as_str().or(headers[":authority"].as_str());
                let url = if known.is_empty() { host.map(|h| format!("https://{h}/")).unwrap_or_default() } else { known };
                self.sent_headers(trail, "", &url, headers);
            }
            "Network.webSocketCreated" => {
                let url = word(&e["url"]).to_string();
                self.sent(trail, "WebSocket", &url, "the address", &url);
                trail.urls.borrow_mut().insert(id, url);
            }
            "Network.webSocketFrameSent" => self.sent(trail, "WebSocket", &known, "a message", word(&e["response"]["payloadData"])),
            _ => {}
        }
    }

    fn sent_headers(&'static self, trail: &Trail, method: &str, url: &str, headers: &Value) {
        for (name, value) in headers.as_object().into_iter().flatten().filter(|(n, _)| !n.starts_with(':')) {
            self.sent(trail, method, url, &format!("the header {}", name.to_lowercase()), word(value));
        }
    }

    fn sent(&'static self, trail: &Trail, method: &str, url: &str, part: &str, text: &str) {
        let Some(form) = trail.traces.find(text) else { return };
        let request = if method.is_empty() { String::new() } else { format!(" of {}", short_key(&key(method, url))) };
        self.trace(trail, &format!("Sent to {}", policy::host_of(url)), url, &format!("{form}, in {part}{request}"));
    }

    fn trace(&'static self, trail: &Trail, what: &str, url: &str, how: &str) {
        let page = trail.tab.url.borrow();
        let other = !same_site(&page, url);
        self.add_row(Row::new(what, format!("{}, {how}", if other { "Another site" } else { "This site" }), other));
    }

    /// Looks through cookies and storage.
    pub fn trail_tick(&'static self) {
        let found = self.lab.hook.borrow().as_ref().and_then(|h| Some((h.trail.clone()?, h.engine.clone())));
        // An embedded page that hangs never answers, so do not wait for it for ever.
        let Some((trail, engine)) = found.filter(|(t, _)| t.polled.get().is_none_or(|at| at.elapsed() > Duration::from_secs(10))) else { return };
        trail.polled.set(Some(Instant::now()));
        engine::spawn(async move {
            let cookies = engine.call("", "Network.getCookies", json!({})).await.unwrap_or_default();
            for c in cookies["cookies"].as_array().into_iter().flatten() {
                if let Some(form) = trail.traces.find(word(&c["value"])) {
                    let domain = word(&c["domain"]).trim_start_matches('.');
                    self.trace(&trail, &format!("Cookie of {domain}"), &format!("https://{domain}/"), &format!("{form}, in {}", word(&c["name"])));
                }
            }
            let mut places = engine.places("").await;
            for far in [false, true] {
                if far {
                    places = engine.far_places().await;
                }
                for place in &places {
                    let code = "['localStorage', 'sessionStorage'].flatMap(s => { try { return Object.entries(globalThis[s]).map(e => [s, ...e]) } catch { return [] } })";
                    let all = engine.evaluate(place, code).await.unwrap_or_default();
                    for item in all.as_array().into_iter().flatten() {
                        if let Some(form) = trail.traces.find(word(&item[2])).or_else(|| trail.traces.find(word(&item[1]))) {
                            self.trace(&trail, &format!("Stored by {}", policy::host_of(&place.url)), &place.url,
                                &format!("{form}, in {} {}", word(&item[0]), word(&item[1])));
                        }
                    }
                }
            }
            trail.polled.set(None);
        });
    }
}

/// The run says nothing about the page.
fn over(run: &Seen) -> bool {
    [STOPPED, DIED].contains(&run.error.as_str())
}

/// Names the line of the code, which has `lines` lines.
fn js_error(details: &Value, lines: usize) -> Row {
    // For code that ran, the stack tells the line. The number beside it counts differently.
    let stack = word(&details["exception"]["description"]);
    let ran = stack.split("<anonymous>:").nth(1).and_then(|s| s.split(':').next()?.parse::<usize>().ok());
    // The syntax check has one more line above the code, and counts from 0.
    let line = ran.or(details["lineNumber"].as_u64().map(|n| n as usize)).unwrap_or(1).clamp(1, lines.max(1));
    Row::new(error_text(details), format!("JavaScript, line {line}"), true)
}
