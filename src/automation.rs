//! Records what the user does in one tab, and plays it back. Both go through the engine's debugging
//! protocol: recording stays out of the page's sight, and replayed input is real input.

use crate::engine::{self, Chooser, Engine, Event, Place, Want};
use crate::lab::Fault;
use crate::macros::*;
use crate::tools::Trial;
use crate::*;
use serde_json::{Value, json};
use std::time::Duration;

pub const PAGE_JS: &str = include_str!("page.js");
const RECORDER_JS: &str = include_str!("recorder.js");
const REPLAY_JS: &str = include_str!("replay.js");

const STEP_TIMEOUT: Duration = Duration::from_secs(30);
/// Time for a CAPTCHA to appear, or to pass by itself, before a person is called.
const CAPTCHA_PATIENCE: Duration = Duration::from_secs(4);
const PERSON_TIMEOUT: Duration = Duration::from_secs(30 * 60);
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
    engine: RefCell<Option<Rc<Engine>>>,
    chooser: RefCell<Option<Chooser>>,
}

pub struct Play {
    pub tab: Rc<Tab>,
    pub mac: Macro,
    engine: RefCell<Option<Rc<Engine>>>,
    pub at: Cell<usize>,
    /// The step's input was sent, its effect is not confirmed yet.
    acted: Cell<bool>,
    /// Number of the question the page is answering, and when it was asked.
    asked: Cell<Option<(u32, Instant)>>,
    count: Cell<u32>,
    since: Cell<Instant>,
    spot: Cell<Option<(i64, i64)>>,
    why: RefCell<String>,
    /// The page asked for a file since the last step.
    chooser: RefCell<Option<Chooser>>,
    /// Menus tried in this step, and until when the last one gets time to open.
    hovered: Cell<u64>,
    hold: Cell<Instant>,
    /// Since when the run waits for a person to solve a CAPTCHA.
    pub person: Cell<Option<Instant>>,
    /// The page was loading or showed a CAPTCHA until then. One can take a moment to appear.
    busy: Cell<Instant>,
    /// The person said to go on, so do not ask again in this step.
    told: Cell<bool>,
    /// Set when a tool of the Lab runs the macro.
    trial: Option<Trial>,
}

impl App {
    pub fn recording(&self) -> Option<Rc<Rec>> {
        match &*self.auto.borrow() { Some(Auto::Rec(r)) => Some(r.clone()), _ => None }
    }

    pub fn playing(&self) -> Option<Rc<Play>> {
        match &*self.auto.borrow() { Some(Auto::Play(p)) => Some(p.clone()), _ => None }
    }

    // ---- record ----

    pub fn start_recording(&'static self) {
        if self.ai.on {
            self.ask("Macros and the Lab are not available in the window of an AI app.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        if self.auto.borrow().is_some() {
            return;
        }
        self.unhook();
        let Some((tab, (_, web))) = self.active_tab().and_then(|t| t.view().map(|v| (t, v))) else { return };
        let rec = Rc::new(Rec {
            tab: tab.clone(),
            steps: RefCell::default(),
            last: Cell::new(Instant::now()),
            engine: RefCell::default(),
            chooser: RefCell::default(),
        });
        let r = Rc::downgrade(&rec);
        let source = format!("(() => {{ {PAGE_JS}\n{RECORDER_JS} }})()");
        let opened = Engine::open(&web, Want { recorder: Some(source), files: true, ..Default::default() }, move |event| if let Some(r) = r.upgrade() {
            match event {
                Event::Recorded(step) => self.recorded(&r, &step),
                Event::Chooser(c) => {
                    r.chooser.replace(Some(c));
                    self.post(MSG_CHOOSER, 0, 0);
                }
                Event::Seen(..) => {}
            }
        });
        let Ok(engine) = opened else {
            self.ask("Recording could not start in this tab.", MB_OK | MB_ICONERROR);
            return;
        };
        rec.engine.replace(Some(engine.clone()));
        *self.auto.borrow_mut() = Some(Auto::Rec(rec.clone()));
        tab.automated.set(true);
        let url = tab.url.borrow().clone();
        if url != BLANK {
            self.record_step(Step::new(Action::Go(url)));
        }
        engine::spawn(async move {
            if !engine.prepare("").await && self.recording().is_some_and(|r| Rc::ptr_eq(&r, &rec)) {
                self.end_recording();
                self.post(MSG_NO_RECORDING, 0, 0);
            }
        });
        self.show_panel(View::Live);
        self.focus_content();
    }

    fn recorded(&'static self, rec: &Rc<Rec>, step: &str) {
        if step.len() < 200_000
            && self.recording().is_some_and(|r| Rc::ptr_eq(&r, rec))
            && let Ok(mut step) = serde_json::from_str::<Step>(step)
        {
            step.name = step.describe();
            self.record_step(step);
        }
    }

    /// The recorded page asked for a file. Only Skiff's own dialog tells which one the user takes.
    pub fn choose_files(&'static self) {
        let Some(rec) = self.recording() else { return };
        let Some((c, engine)) = rec.chooser.take().zip(rec.engine.borrow().clone()) else { return };
        if !c.node.is_number() {
            self.record_step(Step::new(Action::Unsupported("Choosing a file in this way".into())));
            self.ask("This site opens files in a way that macros cannot repeat.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        let files = store::choose_files(self.hwnd, c.many);
        if files.is_empty() {
            return;
        }
        engine::spawn(async move {
            let origin = engine.places(&c.session).await.into_iter().find(|p| p.id == c.frame).map(|p| p.origin).unwrap_or_default();
            let given = engine.call(&c.session, "DOM.setFileInputFiles", json!({ "files": files, "backendNodeId": c.node })).await.is_some();
            let action = if given { Action::Upload(files) } else { Action::Unsupported("Choosing a file or folder in this way".into()) };
            self.record_step(Step { origin, risky: given, ..Step::new(action) });
        });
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
        if let Some(engine) = rec.engine.take() {
            engine.close();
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
        self.edit_macro(Macro { id: store::new_id(), name: String::new(), steps, schedule: None, exe: String::new(), private: self.private }, true);
    }

    // ---- play ----

    pub fn play(&'static self, mac: Macro) {
        if self.ai.on {
            self.ask("Macros and the Lab are not available in the window of an AI app.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        if self.auto.borrow().is_some() {
            return;
        }
        if mac.private && !self.apart {
            return self.open_window(&["--private", "--run", &mac.id]);
        }
        if self.panel.view.get() == View::Edit {
            self.ask("Save or cancel the macro in the side panel first.", MB_OK | MB_ICONINFORMATION);
            return;
        }
        let tab = self.active_tab().filter(|t| self.unattended || t.home.get()).unwrap_or_else(|| self.add_tab(BLANK, true));
        self.unhook();
        self.start_play(mac, tab, None);
        self.show_panel(View::Live);
    }

    pub fn start_play(&'static self, mac: Macro, tab: Rc<Tab>, trial: Option<Trial>) {
        self.ensure_view(&tab, None);
        tab.automated.set(true);
        *self.auto.borrow_mut() = Some(Auto::Play(Rc::new(Play {
            tab,
            mac,
            engine: RefCell::default(),
            at: Cell::new(0),
            acted: Cell::new(false),
            asked: Cell::new(None),
            count: Cell::new(0),
            since: Cell::new(Instant::now()),
            spot: Cell::new(None),
            why: RefCell::default(),
            chooser: RefCell::default(),
            hovered: Cell::new(0),
            hold: Cell::new(Instant::now()),
            person: Cell::new(None),
            busy: Cell::new(Instant::now()),
            told: Cell::new(false),
            trial,
        })));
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
        if let (Some(trial), Some(engine)) = (&play.trial, &*play.engine.borrow()) {
            // Until the first step, and right after one that opens a page, the page before is still there.
            let step = play.at.get().checked_sub(1).map(|i| &play.mac.steps[i].action);
            let leaves = matches!(step, None | Some(Action::Go(_) | Action::Back | Action::Forward | Action::Reload));
            trial.watch.tick(engine, step.is_some() && !tab.leaving.get() && !(leaves && now < play.since.get()));
        }
        if now < play.since.get() || now < play.hold.get() {
            return; // the same pause the user made while recording
        }
        let waited = now - play.since.get();
        let Some((_, web)) = tab.view() else {
            if waited > STEP_TIMEOUT { self.end_play("The browser engine did not start.") }
            return;
        };
        let Some(engine) = play.engine.borrow().clone() else {
            let p = Rc::downgrade(&play);
            let want = Want { recorder: None, files: true, watch: play.trial.is_some(), hold: play.trial.as_ref().is_some_and(|t| t.watch.holds()) };
            let opened = Engine::open(&web, want, move |event| if let Some(p) = p.upgrade() {
                match event {
                    Event::Chooser(c) => { p.chooser.replace(Some(c)); }
                    Event::Seen(session, name, details) => if let (Some(t), Some(engine)) = (&p.trial, &*p.engine.borrow()) {
                        t.watch.hear(engine, &session, name, &details);
                    },
                    Event::Recorded(_) => {}
                }
            });
            match opened {
                Ok(engine) => {
                    play.engine.replace(Some(engine.clone()));
                    play.asked.set(Some((0, now)));
                    engine::spawn(async move {
                        engine.prepare("").await;
                        if let Some(trial) = &play.trial {
                            trial.watch.begin();
                        }
                        play.asked.set(None);
                    });
                }
                Err(e) => self.end_play(&format!("The page could not be controlled. {}", e.message())),
            }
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
        if loading {
            play.busy.set(now);
        }
        let Some(step) = play.mac.steps.get(play.at.get()) else {
            if tab.downloading() {
                if waited > DOWNLOAD_TIMEOUT { self.end_play("A download took longer than 10 minutes.") }
            } else if play.trial.as_ref().is_some_and(|t| t.watch.busy(play.since.get())) && waited < Duration::from_secs(10) {
                // The answers still to come, and what the page then says, belong to the result.
            } else if !loading {
                self.end_play("");
            } else if waited > STEP_TIMEOUT {
                self.end_play("The last page did not load.");
            }
            return;
        };
        if let Some(since) = play.person.get() {
            if since.elapsed() > PERSON_TIMEOUT {
                return self.end_play("Nobody solved the CAPTCHA within 30 minutes.");
            }
        } else if waited > if play.trial.is_some() { STEP_TIMEOUT / 2 } else { STEP_TIMEOUT } {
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
            Action::Upload(files) => self.upload(play.clone(), engine, step, files),
            _ => self.ask_page(play.clone(), engine, step, waited),
        }
    }

    fn next_step(&'static self, play: &Play) {
        play.at.set(play.at.get() + 1);
        play.acted.set(false);
        play.asked.set(None);
        play.spot.set(None);
        play.why.take();
        play.chooser.take();
        play.hovered.set(0);
        play.told.set(false);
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
    fn ask_page(&'static self, play: Rc<Play>, engine: Rc<Engine>, step: &Step, waited: Duration) {
        let number = play.count.get() + 1;
        play.count.set(number);
        play.asked.set(Some((number, Instant::now())));
        let code = format!("(() => {{ {PAGE_JS}\nreturn ({REPLAY_JS})({}, {}, {}) }})()", json!(step), play.acted.get(), play.hovered.get());
        let step = step.clone();
        engine::spawn(async move {
            let mut places = engine.places("").await;
            if step.frame.is_some() {
                places.extend(engine.far_places().await);
            }
            // While a person is at it, the page must not move.
            let person = step.action == Action::Human || play.person.get().is_some();
            let mut answer = if person { json!({ "s": "wait" }) } else { look(&engine, &places, &step, &code).await };
            if answer["s"] == "wait" || answer["s"] == "hover" {
                let mut state = captcha(&engine, &places).await;
                if state == Some("") && person && step.frame.is_none() {
                    state = captcha(&engine, &engine.far_places().await).await.or(state);
                }
                answer["captcha"] = json!(state);
            }
            // Late answers belong to an earlier page or step.
            if play.asked.get().is_some_and(|(n, _)| n == number) && self.playing().is_some_and(|p| Rc::ptr_eq(&p, &play)) {
                play.asked.set(None);
                if !places.is_empty() && !self.with_person(&play, &step, &answer, waited) {
                    self.act(&play, &engine, &answer);
                }
            }
        });
    }

    /// Leaves CAPTCHAs to a person. True while the step has to wait for that.
    fn with_person(&'static self, play: &Rc<Play>, step: &Step, answer: &Value, waited: Duration) -> bool {
        let open = answer["captcha"] == "open";
        if open || answer["captcha"].is_null() {
            play.busy.set(Instant::now());
        }
        let over = answer["captcha"] == "solved" || play.busy.get().elapsed() > CAPTCHA_PATIENCE;
        if play.person.get().is_some() {
            if over {
                self.go_on_after_person(false);
            }
            return true;
        }
        if open && waited > CAPTCHA_PATIENCE && !play.told.get() {
            play.person.set(Some(Instant::now()));
            self.refresh_panel();
            self.layout();
            if unsafe { GetForegroundWindow() } != self.hwnd {
                store::notify(self.hwnd, MSG_NOTICE, self.icon, &format!("{} needs you", play.mac.name),
                    "Click here and solve the CAPTCHA. The macro then goes on by itself.");
            }
            return true;
        }
        if step.action == Action::Human && over {
            self.next_step(play);
        }
        step.action == Action::Human
    }

    /// The CAPTCHA is solved, or the person says it is.
    pub fn go_on_after_person(&'static self, told: bool) {
        let Some(play) = self.playing().filter(|p| p.person.take().is_some()) else { return };
        store::remove_notice(self.hwnd);
        play.told.set(told);
        play.asked.set(None);
        play.since.set(Instant::now());
        if play.mac.steps.get(play.at.get()).is_some_and(|s| s.action == Action::Human) {
            self.next_step(&play);
        }
        self.refresh_panel();
        self.layout();
    }

    fn upload(&'static self, play: Rc<Play>, engine: Rc<Engine>, step: &Step, files: &[String]) {
        if let Some(gone) = files.iter().find(|f| !std::path::Path::new(f).is_file()) {
            *play.why.borrow_mut() = format!("The file {gone} is not there.");
            return;
        }
        let Some(c) = play.chooser.take() else {
            if play.why.borrow().is_empty() {
                *play.why.borrow_mut() = "The site did not ask for a file.".into();
            }
            return;
        };
        let (origin, files) = (step.origin.clone(), files.to_vec());
        play.asked.set(Some((play.count.get(), Instant::now())));
        engine::spawn(async move {
            let asker = engine.places(&c.session).await.into_iter().find(|p| p.id == c.frame).map(|p| p.origin).unwrap_or_default();
            let why = if !self.playing().is_some_and(|p| Rc::ptr_eq(&p, &play)) { return }
                else if asker != origin { format!("{} asked for the file instead of {}.", policy::host_of(&asker), policy::host_of(&origin)) }
                else if files.len() > 1 && !c.many { "The site now takes only one file.".into() }
                else if engine.call(&c.session, "DOM.setFileInputFiles", json!({ "files": files, "backendNodeId": c.node })).await.is_none() {
                    "The site did not take the file.".into()
                } else { return self.next_step(&play) };
            play.asked.set(None);
            *play.why.borrow_mut() = why;
        });
    }

    fn act(&'static self, play: &Rc<Play>, engine: &Engine, answer: &Value) {
        let Some(step) = play.mac.steps.get(play.at.get()) else { return };
        match answer["s"].as_str() {
            Some("done") => self.next_step(play),
            Some("type") => {
                let Action::Type(text) = &step.action else { return };
                play.acted.set(true);
                engine.input("Input.insertText", json!({ "text": text }));
            }
            Some("enter") => {
                let key = |kind| json!({ "type": kind, "key": "Enter", "code": "Enter", "windowsVirtualKeyCode": 13, "text": if kind == "keyDown" { "\r" } else { "" } });
                engine.input("Input.dispatchKeyEvent", key("keyDown"));
                engine.input("Input.dispatchKeyEvent", key("keyUp"));
                self.next_step(play);
            }
            Some("click") => {
                let (Some(x), Some(y)) = (answer["x"].as_f64(), answer["y"].as_f64()) else { return };
                let spot = Some((x.round() as i64, y.round() as i64));
                if play.spot.replace(spot) != spot {
                    return; // still moving, look again
                }
                for (kind, button) in [("mouseMoved", "none"), ("mousePressed", "left"), ("mouseReleased", "left")] {
                    engine.input("Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": button, "clickCount": 1 }));
                }
                if play.trial.as_ref().is_some_and(|t| t.watch.fault == Fault::Twice(play.at.get())) {
                    for kind in ["mousePressed", "mouseReleased"] {
                        engine.input("Input.dispatchMouseEvent", json!({ "type": kind, "x": x, "y": y, "button": "left", "clickCount": 2 }));
                    }
                }
                if matches!(step.action, Action::Check(_)) { play.acted.set(true) } else { self.next_step(play) }
            }
            state => {
                if let (Some("hover"), Some(x), Some(y)) = (state, answer["x"].as_f64(), answer["y"].as_f64()) {
                    engine.input("Input.dispatchMouseEvent", json!({ "type": "mouseMoved", "x": x, "y": y }));
                    play.hovered.set(answer["next"].as_u64().unwrap_or(0));
                    play.spot.set(None);
                    play.hold.set(Instant::now() + Duration::from_millis(500));
                }
                let name = step.target.as_ref().map(|t| t.text.as_str()).filter(|t| !t.is_empty()).unwrap_or("the element");
                let mut why = match answer["why"].as_str() {
                    Some("origin") => format!("The site went to {} instead of {}.", answer["at"].as_str().unwrap_or("another page"), answer["wanted"].as_str().unwrap_or(&policy::host_of(&step.origin))),
                    Some("frame") => "The embedded content for this step is not on the page.".into(),
                    Some("frames") => "Several embedded pages look the same, and it is not clear which one was meant.".into(),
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
        if let Some(engine) = play.engine.take() {
            engine.close();
        }
        if play.person.get().is_some() {
            store::remove_notice(self.hwnd);
        }
        let _ = unsafe { KillTimer(Some(self.hwnd), TIMER_PLAY) };
        if let Some(trial) = &play.trial {
            return trial.end(error);
        }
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

/// Looks for the step's element, in the embedded page it was recorded in. Points in the answer are points of the tab.
async fn look(engine: &Engine, places: &[Place], step: &Step, code: &str) -> Value {
    let Some(page) = places.first() else { return Value::Null };
    let place = match &step.frame {
        None => page,
        Some(frame) => {
            let top = frame.parents.last().unwrap_or(&step.origin);
            if page.origin != *top {
                return json!({ "s": "wait", "why": "origin", "at": policy::host_of(&page.origin), "wanted": policy::host_of(top) });
            }
            match engine::pick(places, frame, &step.origin) {
                Ok(place) => place,
                Err(why) => return json!({ "s": "wait", "why": why }),
            }
        }
    };
    let mut answer = engine.evaluate(place, code).await.unwrap_or_default();
    if step.frame.is_some() && let (Some(x), Some(y)) = (answer["x"].as_f64(), answer["y"].as_f64()) {
        match engine.in_tab(place, x, y).await {
            Some((x, y)) => (answer["x"], answer["y"]) = (json!(x), json!(y)),
            None => return json!({ "s": "wait", "why": "covered" }),
        }
    }
    answer
}

/// State of the CAPTCHAs in these pages: "open", "solved" or "". None if the first one did not say.
pub async fn captcha(engine: &Engine, places: &[Place]) -> Option<&'static str> {
    let code = format!("(() => {{ {PAGE_JS}\nreturn captcha() }})()");
    let mut state = "";
    // Pages can embed dozens of advertisements. A CAPTCHA is never deep among them.
    for (i, place) in places.iter().take(20).enumerate() {
        match engine.evaluate(place, &code).await.unwrap_or_default().as_str() {
            Some("open") => return Some("open"),
            Some("solved") => state = "solved",
            None if i == 0 => return None,
            _ => {}
        }
    }
    (!places.is_empty()).then_some(state)
}
