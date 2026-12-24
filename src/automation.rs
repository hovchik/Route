//! Records what the user does in one tab, and plays it back. Both go through the engine's debugging
//! protocol: recording stays out of the page's sight, and replayed input is real input.

use crate::macros::*;
use crate::*;
use serde_json::{Value, json};
use std::time::Duration;

const PAGE_JS: &str = include_str!("page.js");
const RECORDER_JS: &str = include_str!("recorder.js");
const REPLAY_JS: &str = include_str!("replay.js");

const STEP_TIMEOUT: Duration = Duration::from_secs(30);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(600);

#[derive(Clone)]
pub enum Auto {
    Rec(Rc<Rec>),
    Play(Rc<Play>),
}

pub struct Rec {
    pub tab: Rc<Tab>,
    pub steps: RefCell<Vec<Step>>,
    last: Cell<Instant>,
    script: RefCell<Option<String>>,
    events: RefCell<Option<(ICoreWebView2DevToolsProtocolEventReceiver, i64)>>,
}

pub struct Play {
    pub tab: Rc<Tab>,
    pub mac: Macro,
    pub at: Cell<usize>,
    /// The step's input was sent, its effect is not confirmed yet.
    acted: Cell<bool>,
    /// Number of the question the page is answering, and when it was asked.
    asked: Cell<Option<(u32, Instant)>>,
    count: Cell<u32>,
    since: Cell<Instant>,
    spot: Cell<Option<(i64, i64)>>,
    why: RefCell<String>,
}

fn cdp(web: &ICoreWebView2, method: &str, params: Value, done: impl FnOnce(Option<Value>) + 'static) {
    let handler = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(move |result, json| {
        done(result.ok().and_then(|_| serde_json::from_str(&json).ok()));
        Ok(())
    }));
    let _ = unsafe { web.CallDevToolsProtocolMethod(&HSTRING::from(method), &HSTRING::from(params.to_string()), &handler) };
}

fn ignore(_: Option<Value>) {}

impl App {
    pub fn recording(&self) -> Option<Rc<Rec>> {
        match &*self.auto.borrow() { Some(Auto::Rec(r)) => Some(r.clone()), _ => None }
    }

    pub fn playing(&self) -> Option<Rc<Play>> {
        match &*self.auto.borrow() { Some(Auto::Play(p)) => Some(p.clone()), _ => None }
    }

    // ---- record ----

    pub fn start_recording(&'static self) {
        if self.private || self.auto.borrow().is_some() {
            return;
        }
        let Some((tab, (_, web))) = self.active_tab().and_then(|t| t.view().map(|v| (t, v))) else { return };
        let rec = Rc::new(Rec {
            tab: tab.clone(),
            steps: RefCell::default(),
            last: Cell::new(Instant::now()),
            script: RefCell::default(),
            events: RefCell::default(),
        });
        let r = rec.clone();
        let handler = DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
            if let Some(args) = args {
                self.recorded(&r, &text(|p| unsafe { args.ParameterObjectAsJson(p) }));
            }
            Ok(())
        }));
        let mut token = 0;
        let listening = unsafe {
            web.GetDevToolsProtocolEventReceiver(w!("Runtime.bindingCalled"))
                .and_then(|e| e.add_DevToolsProtocolEventReceived(&handler, &mut token).map(|_| e))
        };
        let Ok(events) = listening else {
            self.ask("Recording could not start in this tab.", MB_OK | MB_ICONERROR);
            return;
        };
        *rec.events.borrow_mut() = Some((events, token));
        *self.auto.borrow_mut() = Some(Auto::Rec(rec.clone()));
        tab.automated.set(true);
        let url = tab.url.borrow().clone();
        if url != BLANK {
            self.record_step(Step::new(Action::Go(url)));
        }
        cdp(&web, "Runtime.enable", json!({}), ignore);
        cdp(&web, "Page.enable", json!({}), ignore);
        cdp(&web, "Runtime.addBinding", json!({ "name": "skiffRec", "executionContextName": "skiff" }), ignore);
        let source = format!("(() => {{ {PAGE_JS}\n{RECORDER_JS} }})()");
        let add = json!({ "source": source, "worldName": "skiff", "runImmediately": true });
        cdp(&web, "Page.addScriptToEvaluateOnNewDocument", add, move |answer| {
            match answer.and_then(|a| Some(a["identifier"].as_str()?.to_string())) {
                Some(id) => *rec.script.borrow_mut() = Some(id),
                None => {
                    self.end_recording();
                    self.show_panel(View::List);
                    self.ask("Recording could not start in this tab.", MB_OK | MB_ICONERROR);
                }
            }
        });
        self.show_panel(View::Live);
        self.focus_content();
    }

    fn recorded(&'static self, rec: &Rc<Rec>, event: &str) {
        let Ok(event) = serde_json::from_str::<Value>(event) else { return };
        let Some(payload) = event["payload"].as_str().filter(|p| event["name"] == "skiffRec" && p.len() < 200_000) else { return };
        if self.recording().is_some_and(|r| Rc::ptr_eq(&r, rec))
            && let Ok(mut step) = serde_json::from_str::<Step>(payload)
        {
            step.name = step.describe();
            self.record_step(step);
        }
    }

    pub fn record_step(&'static self, mut step: Step) {
        let Some(rec) = self.recording() else { return };
        step.pause_ms = rec.last.replace(Instant::now()).elapsed().as_millis() as u64;
        push_step(&mut rec.steps.borrow_mut(), step);
        self.refresh_panel();
    }

    /// Back, reload or a typed address: the page cannot see these.
    pub fn record_command(&'static self, tab: &Rc<Tab>, action: Action) {
        if self.recording().is_some_and(|r| r.tab.id == tab.id) {
            self.record_step(Step::new(action));
        }
    }

    /// Takes the recorder out of the page and returns what was recorded.
    pub fn end_recording(&'static self) -> Vec<Step> {
        let Some(rec) = self.recording() else { return vec![] };
        self.auto.take();
        rec.tab.automated.set(false);
        if let Some((events, token)) = rec.events.take() {
            let _ = unsafe { events.remove_DevToolsProtocolEventReceived(token) };
        }
        if let Some((_, web)) = rec.tab.view() {
            if let Some(id) = rec.script.take() {
                cdp(&web, "Page.removeScriptToEvaluateOnNewDocument", json!({ "identifier": id }), ignore);
            }
            cdp(&web, "Runtime.removeBinding", json!({ "name": "skiffRec" }), ignore);
            cdp(&web, "Page.disable", json!({}), ignore);
            cdp(&web, "Runtime.disable", json!({}), ignore);
        }
        rec.steps.take()
    }

    pub fn stop_recording(&'static self) {
        let steps = self.end_recording();
        if steps.iter().all(|s| matches!(s.action, Action::Go(_))) {
            self.show_panel(View::List);
            self.ask("Nothing was recorded. Click or type something on a website while recording.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        self.edit_macro(Macro { id: store::new_id(), name: String::new(), steps, schedule: None, exe: String::new() }, true);
    }

    // ---- play ----

    pub fn play(&'static self, mac: Macro) {
        if self.auto.borrow().is_some() || self.private {
            return;
        }
        if self.panel.view.get() == View::Edit {
            self.ask("Save or cancel the macro in the side panel first.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        let tab = if self.unattended { self.active_tab() } else { None };
        let tab = tab.unwrap_or_else(|| {
            let tab = self.add_tab(BLANK, true);
            self.ensure_view(&tab, None);
            tab
        });
        tab.automated.set(true);
        *self.auto.borrow_mut() = Some(Auto::Play(Rc::new(Play {
            tab,
            mac,
            at: Cell::new(0),
            acted: Cell::new(false),
            asked: Cell::new(None),
            count: Cell::new(0),
            since: Cell::new(Instant::now()),
            spot: Cell::new(None),
            why: RefCell::default(),
        })));
        self.show_panel(View::Live);
        unsafe { SetTimer(Some(self.hwnd), TIMER_PLAY, 200, None) };
    }

    pub fn play_tick(&'static self) {
        let Some(play) = self.playing() else { return };
        let tab = &play.tab;
        if tab.closed.get() {
            return self.end_play("The tab was closed.");
        }
        if !self.start_error.borrow().is_empty() {
            return self.end_play(&self.start_error.take());
        }
        let now = Instant::now();
        if now < play.since.get() {
            return; // the same pause the user made while recording
        }
        let waited = now - play.since.get();
        let Some((_, web)) = tab.view() else {
            if waited > STEP_TIMEOUT { self.end_play("The browser engine did not start.") }
            return;
        };
        if tab.failed.get() {
            return self.end_play("The page could not be loaded.");
        }
        if tab.download_failed() {
            return self.end_play("A download did not finish.");
        }
        // Some pages never finish loading, so this only waits a while. But until the new page has begun,
        // the old one is still there, and its buttons must not be used again.
        let loading = tab.leaving.get() || (tab.loading.get() && waited < Duration::from_secs(10));
        let Some(step) = play.mac.steps.get(play.at.get()) else {
            if tab.downloading() {
                if waited > DOWNLOAD_TIMEOUT { self.end_play("A download took longer than 10 minutes.") }
            } else if !loading {
                self.end_play("");
            } else if waited > STEP_TIMEOUT {
                self.end_play("The last page did not load.");
            }
            return;
        };
        if waited > STEP_TIMEOUT {
            let why = play.why.borrow().clone();
            let why = if why.is_empty() { "The page did not respond." } else { &why };
            return self.end_play(&format!("Stopped at step {}, \"{}\". {why}", play.at.get() + 1, step.name));
        }
        if loading || play.asked.get().is_some_and(|(_, t)| t.elapsed() < Duration::from_secs(5)) {
            return;
        }
        match &step.action {
            Action::Go(url) => {
                self.navigate(tab, url);
                self.next_step(&play);
            }
            Action::Back | Action::Forward | Action::Reload => {
                let _ = unsafe {
                    match step.action {
                        Action::Back => web.GoBack(),
                        Action::Forward => web.GoForward(),
                        _ => web.Reload(),
                    }
                };
                self.next_step(&play);
            }
            Action::Unsupported(_) => self.end_play("This macro has a step that cannot be replayed."),
            _ => self.ask_page(play.clone(), web, step),
        }
    }

    fn next_step(&'static self, play: &Play) {
        play.at.set(play.at.get() + 1);
        play.acted.set(false);
        play.asked.set(None);
        play.spot.set(None);
        play.why.take();
        // The end waits longer, for whatever the last step starts.
        // Pressing the same thing twice is where being too quick does harm.
        let (steps, at) = (&play.mac.steps, play.at.get());
        let pause = steps.get(at).map_or(2_000, |s| {
            let again = at > 0 && s.target.is_some() && steps[at - 1].target == s.target;
            s.pause_ms.clamp(400, if again { 15_000 } else { 3_000 })
        });
        play.since.set(Instant::now() + Duration::from_millis(pause));
        self.refresh_panel();
    }

    /// Asks the page where the step's element is, then acts on the answer.
    fn ask_page(&'static self, play: Rc<Play>, web: ICoreWebView2, step: &Step) {
        let number = play.count.get() + 1;
        play.count.set(number);
        play.asked.set(Some((number, Instant::now())));
        let code = format!("(() => {{ {PAGE_JS}\nreturn ({REPLAY_JS})({}, {}) }})()", json!(step), play.acted.get());
        let w = web.clone();
        cdp(&web, "Page.getFrameTree", json!({}), move |tree| {
            let frame = tree.map(|t| t["frameTree"]["frame"]["id"].clone()).unwrap_or_default();
            let w2 = w.clone();
            cdp(&w, "Page.createIsolatedWorld", json!({ "frameId": frame, "worldName": "skiff" }), move |world| {
                let id = world.map(|v| v["executionContextId"].clone()).unwrap_or_default();
                let w3 = w2.clone();
                cdp(&w2, "Runtime.evaluate", json!({ "expression": code, "contextId": id, "returnByValue": true }), move |answer| {
                    // Late answers belong to an earlier page or step.
                    if play.asked.get().is_none_or(|(n, _)| n != number) || !self.playing().is_some_and(|p| Rc::ptr_eq(&p, &play)) {
                        return;
                    }
                    play.asked.set(None);
                    if let Some(a) = answer {
                        self.act(&play, &w3, &a["result"]["value"]);
                    }
                });
            });
        });
    }

    fn act(&'static self, play: &Rc<Play>, web: &ICoreWebView2, answer: &Value) {
        let Some(step) = play.mac.steps.get(play.at.get()) else { return };
        match answer["s"].as_str() {
            Some("done") => self.next_step(play),
            Some("type") => {
                let Action::Type(text) = &step.action else { return };
                play.acted.set(true);
                cdp(web, "Input.insertText", json!({ "text": text }), ignore);
            }
            Some("enter") => {
                let key = |kind| json!({ "type": kind, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": if kind == "keyDown" { "\r" } else { "" } });
                cdp(web, "Input.dispatchKeyEvent", key("keyDown"), ignore);
                cdp(web, "Input.dispatchKeyEvent", key("keyUp"), ignore);
                self.next_step(play);
            }
            Some("click") => {
                let (Some(x), Some(y)) = (answer["x"].as_f64(), answer["y"].as_f64()) else { return };
                let spot = Some((x.round() as i64, y.round() as i64));
                if play.spot.replace(spot) != spot {
                    return; // still moving, look again
                }
                for (kind, button) in [("mouseMoved", "none"), ("mousePressed", "left"), ("mouseReleased", "left")] {
                    cdp(web, "Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": 1 }), ignore);
                }
                if matches!(step.action, Action::Check(_)) { play.acted.set(true) } else { self.next_step(play) }
            }
            _ => {
                let name = step.target.as_ref().map(|t| t.text.as_str()).filter(|t| !t.is_empty()).unwrap_or("the element");
                let mut why = match answer["why"].as_str() {
                    Some("origin") => format!("The site went to {} instead of {}.", answer["at"].as_str().unwrap_or("another page"), policy::host_of(&step.origin)),
                    Some("renamed") => format!("\"{name}\" now says \"{}\".", answer["now"].as_str().unwrap_or("")),
                    Some("several") => format!("More than one \"{name}\" matches, and it is not clear which one was meant."),
                    Some("row") => format!("\"{name}\" is there, but not next to the same content as when it was recorded."),
                    Some("disabled") => format!("\"{name}\" cannot be used right now."),
                    Some("covered") => format!("Something is covering \"{name}\"."),
                    Some("option") => format!("That choice is no longer in \"{name}\"."),
                    Some("typing") => format!("The site did not accept what was entered in \"{name}\"."),
                    Some("missing") => format!("\"{name}\" is not on the page."),
                    _ => return,
                };
                if answer["login"] == true {
                    why.push_str(" You may need to sign in to the site again.");
                }
                *play.why.borrow_mut() = why;
            }
        }
    }

    /// Ends the run. `error` is empty when it worked.
    pub fn end_play(&'static self, error: &str) {
        let Some(play) = self.playing() else { return };
        self.auto.take();
        play.tab.automated.set(false);
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_PLAY) };
        store::set_last(&play.mac.id, error);
        if self.unattended {
            if error.is_empty() || error == STOPPED {
                let _ = unsafe { DestroyWindow(self.hwnd) };
            } else {
                self.exit_code.set(1);
                self.report_failure(&play.mac.name, error);
            }
            return;
        }
        // The user may be typing elsewhere by now, so take the focus only from the panel itself.
        let in_panel = unsafe { GetDlgCtrlID(GetFocus()) } as usize >= panel::TITLE;
        if in_panel { self.show_panel(View::List) } else { self.set_view(View::List) }
        if !error.is_empty() && error != STOPPED {
            self.ask(&format!("\"{}\" did not finish.\n\n{error}", play.mac.name), MB_OK | MB_ICONWARNING);
        }
    }

    /// Closes the page and leaves only the notification.
    fn report_failure(&'static self, name: &str, error: &str) {
        for tab in self.tabs.borrow().iter() {
            drop_view(tab);
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
            if store::notify(self.hwnd, MSG_NOTICE, self.icon, &format!("{name} did not finish"), error) {
                SetTimer(Some(self.hwnd), TIMER_NOTICE, 60_000, None);
            } else {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}
